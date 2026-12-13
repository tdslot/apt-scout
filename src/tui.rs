//! The read-only TUI: one frame of the ranked table, a footer of keys, and `q` or `Esc` to leave.
//!
//! Nothing here decides anything and nothing here writes: the entries are what the pipeline already
//! ranked, and this module only shows them. The confirmation and the write are TUI-10's, and they
//! reach the writer through the same plan the default run builds.

use std::collections::BTreeSet;
use std::io::{self, Stdout};

use ratatui::TerminalOptions;
use ratatui::Viewport;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::crossterm::terminal::{WindowSize, window_size};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};
use ratatui::{Frame, Terminal};

use crate::DetailFacts;
use crate::escape;
use crate::fresh;

/// One mirror as the TUI shows it: a copy of what ranking produced, not a second source of truth.
pub struct Entry {
    pub host: String,
    pub country: String,
    pub latency_ms: u64,
    pub throughput_bps: u64,
    pub lag_secs: i64,
    pub verified: bool,
    pub recommended: bool,
}

/// The columns, in the order the Afterglow table prints them: the cursor and the checkbox, the rank, the
/// host, the country, the link, the latency, the speed with its bar, the lag, the AS, the signature, and
/// the verdict in words (DESIGN.md, the table).
const HEADERS: [&str; 11] = [
    "", "#", "HOST", "CC", "LINK", "LATENCY", "MB/s", "BEHIND", "AS", "VERIFIED", "REC",
];
/// The same columns without the country, the scheme and the AS: what a terminal under a hundred columns
/// can hold and still show the host, the numbers and the verdict (DESIGN.md, the table).
const COMPACT_HEADERS: [&str; 8] = [
    "", "#", "HOST", "LATENCY", "MB/s", "BEHIND", "VERIFIED", "REC",
];
/// The keys the table has. It no longer claims the run changes nothing: since the confirmation landed, a
/// root run writes the plan the dialog shows (docs/spec/tui.md, TUI-7 and TUI-10).
const FOOTER: &str = "q/Esc quit · ↑↓ move · ←/→ pocket · Space check · Enter review the plan";

fn lag_cell(secs: i64) -> String {
    if secs < 0 {
        return "ahead".to_string();
    }
    let hours = secs / 3600;
    let span = if hours < 48 {
        format!("{hours}h")
    } else {
        format!("{}d", hours / 24)
    };
    // The word that keeps a yellow row readable without colour: a fifth of the limit is the
    // margin the confirmation warns about, and this is the same fact on the table (TUI-12).
    if secs > NEAR_LAG_SECS {
        format!("{span} near")
    } else {
        span
    }
}

fn throughput_cell(bps: u64) -> String {
    if bps == 0 {
        return String::from("?");
    }
    format!("{:.1} MB/s", bps as f64 / 1_000_000.0)
}

/// A mirror the probe refused: no rank, no measurements, and the reason it is missing.
pub struct RejectedRow {
    /// The mirror's host, escaped.
    pub host: String,
    /// The short group its failure fell into.
    pub kind: String,
    /// The full reason, escaped.
    pub why: String,
}

/// Everything one frame draws, borrowed from the run that produced it.
pub struct Model<'a> {
    pub entries: &'a [Entry],
    pub facts: &'a [DetailFacts],
    pub rejected: &'a [RejectedRow],
    /// Whether this run may write. The frame says so on every screen, because the answer decides
    /// what `Enter` can do and the user must not have to remember it (docs/spec/tui.md, TUI-10).
    pub root: bool,
}

impl Model<'_> {
    /// Accepted mirrors first, in rank order, then the refused ones.
    fn len(&self) -> usize {
        self.entries.len() + self.rejected.len()
    }
}

/// What a keystroke asks the run to do.
///
/// `commit` takes no arguments, so a key cannot carry data: it selects between two options a key is
/// allowed to select, and the plan it confirms was built and shown before it was pressed
/// (docs/threat-model.md, A10). Only `src/main.rs` implements this, so `tui.rs` never names the
/// writer and the seam is structural rather than a rule someone has to remember.
pub trait Driver {
    /// Build the plan a confirmation would write, for the chosen rows in rank order.
    fn prepare(&mut self, chosen: &[usize]) -> Prepared;
    /// Write the plan `prepare` built. No arguments: there is nothing for a key to pass.
    fn commit(&mut self) -> Committed;
    /// Whether this uid may write at all.
    fn root(&self) -> bool;
    /// The line a refused non-root run prints, so the copy runs the same mode.
    fn sudo_line(&self) -> String;
}

/// The plan a confirmation would write, as the lines that describe it, or why there is none.
pub enum Prepared {
    /// A plan to confirm, and whatever the user must read before confirming it (TUI-8).
    Plan {
        lines: Vec<String>,
        warnings: Vec<String>,
    },
    /// A refusal carries the exit code the plain run would have used for the same answer.
    Refused { lines: Vec<String>, exit: u8 },
}

/// What a confirmation did.
pub enum Committed {
    Written {
        lines: Vec<String>,
    },
    Refused {
        lines: Vec<String>,
        exit: u8,
    },
    /// Non-root: the run prints the line that repeats it under `sudo` and exits 3, as the plain run does.
    NotRoot {
        line: String,
    },
}

/// The screen the keys act on. The confirmation accepts no toggle, so nothing the plan describes can
/// change while it is open and the plan cannot go stale.
#[derive(Clone)]
pub enum Screen {
    Table,
    /// Extra steps appear only when one is needed (docs/spec/tui.md, TUI-8).
    Warnings {
        lines: Vec<String>,
        warnings: Vec<String>,
    },
    Confirm {
        lines: Vec<String>,
    },
    Result {
        lines: Vec<String>,
        exit: u8,
        /// Whether a write landed. A terminal that breaks afterwards must not turn that into a
        /// failed run (security audit of PR #162).
        landed: bool,
    },
}
/// What the keys have changed so far: where the cursor is, and which mirrors are checked.
/// Which pocket of the highlighted mirror the inspector is showing: the `-updates` suite that decided
/// the ranking, or the `-security` suite that is reported but does not decide it (TUI-3).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Pocket {
    #[default]
    Updates,
    Security,
}

pub struct State {
    pub cursor: Option<usize>,
    /// The pocket the inspector shows; `Left` and `Right` switch it and nothing else moves.
    pub pocket: Pocket,
    /// The checked rows by **index**, never by a display string: `control_free` is not injective,
    /// so a lookup by escaped URL could tick one row and prepare another (security audit of
    /// PR #162). The entries are fixed when the model is built, so an index is stable for the run.
    pub checked: BTreeSet<usize>,
}

impl State {
    /// The first row, with the recommended mirror checked: TUI-4's default.
    fn new(model: &Model<'_>) -> Self {
        let cursor = if model.len() == 0 { None } else { Some(0) };
        let mut checked = BTreeSet::new();
        if let Some(first) = model.entries.first()
            && first.recommended
        {
            checked.insert(0);
        }
        Self {
            cursor,
            pocket: Pocket::Updates,
            checked,
        }
    }

    /// The row under the cursor when it is an accepted mirror, `None` on a refused one.
    fn accepted(&self, model: &Model<'_>) -> Option<usize> {
        self.cursor.filter(|row| *row < model.entries.len())
    }

    fn is_checked(&self, _model: &Model<'_>, row: usize) -> bool {
        self.checked.contains(&row)
    }

    /// `Space` on a refused row changes nothing: TUI-4 says such a row is not checkable.
    fn toggle(&mut self, model: &Model<'_>) {
        let Some(row) = self.accepted(model) else {
            return;
        };
        if !self.checked.remove(&row) {
            self.checked.insert(row);
        }
    }

    fn move_by(&mut self, model: &Model<'_>, delta: isize) {
        let last = model.len().saturating_sub(1) as isize;
        let Some(current) = self.cursor else {
            return;
        };
        self.cursor = Some((current as isize + delta).clamp(0, last) as usize);
    }
}

/// The primary mirror and its alternatives in rank order: the first checked accepted row is the
/// primary URI, every other checked row becomes an `alternative` line when a plan is built
/// (docs/spec/tui.md, TUI-5). Indices, never bytes: the writer owns the bytes.
fn primary_and_alternatives(model: &Model<'_>, state: &State) -> (Option<usize>, Vec<usize>) {
    let mut checked: Vec<usize> = (0..model.entries.len())
        .filter(|row| state.is_checked(model, *row))
        .collect();
    let primary = if checked.is_empty() {
        None
    } else {
        Some(checked.remove(0))
    };
    (primary, checked)
}

/// The host cell, with the badge TUI-4 puts on the best-ranked mirror.
fn host_cell(entry: &Entry) -> String {
    let question = if entry.verified { "" } else { " ?" };
    let badge = if entry.recommended {
        "  Recommended"
    } else {
        ""
    };
    format!("{}{question}{badge}", entry.host)
}

/// One table row per mirror: accepted rows numbered from one, refused rows after them with no
/// number, no measurements and the reason they are missing.
/// A bar of ten cells for a mirror's measured speed against the fastest ranked one: `round(10 × speed /
/// fastest)`, and empty when either is unknown. It is a picture of the number beside it, never a ranking
/// score: the rank is the rank (DESIGN.md, the table).
fn speed_bar(bps: u64, fastest: u64) -> String {
    if bps == 0 || fastest == 0 {
        return String::new();
    }
    let filled =
        ((bps as u128 * 10 + u128::from(fastest) / 2) / u128::from(fastest)).min(10) as usize;
    let mut bar = String::new();
    for i in 0..10 {
        bar.push(if i < filled { '\u{2588}' } else { '\u{2591}' });
    }
    bar
}

/// The scheme a mirror is served over, from its URL: the run already rejected anything else.
fn scheme_cell(url: &str) -> &'static str {
    // The scheme the URL actually carries: a value with neither is unknown, not http.
    if url.starts_with("https://") {
        "HTTPS"
    } else if url.starts_with("http://") {
        "HTTP"
    } else {
        "?"
    }
}

/// The AS a mirror sits in, when the run was told it: `same` when it is the server's own.
fn as_cell(facts: Option<&DetailFacts>) -> String {
    // `unknown` is the run's word for an answer it did not get, and an AS is not
    // invented here: the cell repeats the run's own answer, shortened to the number.
    let label = facts.map_or("unknown", |facts| facts.as_label.as_str());
    match label.split_whitespace().next() {
        Some(word) if word != "unknown" => word.to_string(),
        _ => String::from("?"),
    }
}

/// Whether the mirror's own `InRelease` verified. The probe has two outcomes here; an unknown is
/// reported as `?` by the panel, never as a yes.
fn verified_cell(entry: &Entry) -> &'static str {
    if entry.verified { "yes" } else { "no" }
}

fn table_rows(model: &Model<'_>, state: &State, palette: Palette, bars: bool) -> Vec<Row<'static>> {
    let fastest = model
        .entries
        .iter()
        .map(|entry| entry.throughput_bps)
        .max()
        .unwrap_or(0);
    let mut out: Vec<Row<'static>> = model
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let checked = state.is_checked(model, index);
            let focused = state.cursor == Some(index);
            // The colour repeats what the row already says in words.
            let tone = if entry.recommended {
                palette.good()
            } else if entry.needs_attention() {
                palette.warn()
            } else {
                Style::new()
            };
            let mark = if checked { "[x]" } else { "[ ]" };
            // The cursor is a solid marker and a filled row, not reverse video: reverse is reserved for
            // the key bar, and a marker survives a terminal that renders reverse badly (DESIGN.md).
            let cursor = if focused { "\u{258c}" } else { " " };
            let facts = model.facts.get(index);
            let mut cells = vec![
                Cell::from(format!("{cursor}{mark}")).style(if checked {
                    palette.good().patch(palette.bold())
                } else {
                    Style::new()
                }),
                Cell::from(format!("{:02}", index + 1)),
                Cell::from(host_cell(entry)),
            ];
            if bars {
                // Only a terminal this wide can hold the Afterglow table: the country, the scheme and the
                // AS move into the inspector before the host or the numbers give up a cell.
                cells.push(Cell::from(entry.country.clone()));
                cells.push(Cell::from(scheme_cell(
                    facts.map_or("", |facts| facts.url.as_str()),
                )));
            }
            cells.push(Cell::from(format!("{} ms", entry.latency_ms)));
            cells.push(Cell::from(format!(
                "{} {}",
                throughput_cell(entry.throughput_bps),
                if bars {
                    speed_bar(entry.throughput_bps, fastest)
                } else {
                    String::new()
                }
            )));
            cells.push(Cell::from(lag_cell(entry.lag_secs)));
            if bars {
                cells.push(Cell::from(as_cell(facts)));
            }
            cells.push(Cell::from(verified_cell(entry)));
            cells.push(Cell::from(if entry.recommended {
                "Recommended"
            } else {
                ""
            }));
            Row::new(cells).style(if focused {
                // The fill marks the cursor; the tone still says what the row is, so a warned mirror
                // under the cursor keeps its caution colour.
                tone.patch(
                    Style::new().bg(Token::CursorFill
                        .colour(palette.depth)
                        .unwrap_or(Color::Reset)),
                )
            } else if tone == Style::new() {
                palette.body()
            } else {
                tone
            })
        })
        .collect();
    // The refused rows join after the ranked ones: no checkbox, no rank, the host dimmed and the reason
    // in the error token, because a refusal is a fact and not a decoration (TUI-4). The row has the same
    // number of cells as the table it joins, or its reason lands under the wrong header.
    for rejected in model.rejected {
        let mut cells = vec![
            Cell::from("  -"),
            Cell::from("--"),
            Cell::from(rejected.host.clone()).style(palette.bad().patch(palette.dim())),
        ];
        if bars {
            cells.push(Cell::from(""));
            cells.push(Cell::from(""));
        }
        cells.push(Cell::from(""));
        cells.push(Cell::from(""));
        cells.push(Cell::from(""));
        if bars {
            cells.push(Cell::from(""));
        }
        cells.push(Cell::from(rejected.kind.clone()).style(palette.bad()));
        cells.push(Cell::from(rejected.why.clone()).style(palette.bad()));
        out.push(Row::new(cells).style(palette.dim()));
    }
    out
}

/// The live screen a `--tui` run draws **while it works**, before the ranking exists.
///
/// It is a `Sink`, so it is driven by the same phases the plain run rewrites one line with:
/// every frame that would overwrite a line on standard error becomes a redrawn screen. Nothing here
/// decides what the run does — the phases and counts come from the run (docs/spec/tui.md, TUI-13).
pub struct Live {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    palette: Palette,
    line: String,
    notes: Vec<String>,
    started: std::time::Instant,
}

impl Live {
    /// Draw the run in place on the terminal the user is already looking at: no alternate screen, and
    /// the cursor stays visible, because this phase has no input loop and a Ctrl-C kills the process
    /// without a `Drop`. The table opens its own session later, after this one is gone.
    pub fn start(palette: Palette) -> io::Result<Self> {
        let mut stdout = io::stdout();
        // The normal screen, not the alternate one, and a cursor that stays visible: this phase has
        // no input loop, so Ctrl-C kills the process and a Drop never runs. A screen the user cannot
        // leave would be worse than a stale frame on the screen they are already on (review of #171).
        execute!(
            stdout,
            ratatui::crossterm::cursor::MoveTo(0, 0),
            Clear(ClearType::FromCursorDown)
        )?;
        let terminal = Terminal::new(CrosstermBackend::new(stdout))?;
        Ok(Self {
            terminal,
            palette,
            line: String::from("starting…"),
            notes: Vec::new(),
            started: std::time::Instant::now(),
        })
    }

    fn draw(&mut self) -> io::Result<()> {
        let (stage, done, total) = split_stage(&self.line);
        let elapsed = self.started.elapsed().as_secs();
        let palette = self.palette;
        // The frame borrows the notes: a clone per frame would copy the whole list the user is
        // whole list the user is already looking at.
        let notes = &self.notes;
        self.terminal.draw(|f| {
            live_frame(
                f,
                &LiveView {
                    palette,
                    spin: spin_of(&self.line),
                    stage: &stage,
                    done,
                    total,
                    notes: notes.as_slice(),
                    elapsed,
                },
            );
        })?;
        // `Terminal::draw` hides the cursor on every frame, and this phase has no input loop that
        // would ever show it again: it is shown here, after each frame, and again on drop.
        self.terminal.show_cursor()?;
        Ok(())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // The last frame hid the cursor before this ran, so it is shown here. The screen is not
        // swapped back because it was never swapped away, and no raw mode was set.
        let _ = self.terminal.show_cursor();
    }
}

impl super::Sink for Live {
    /// The escaping boundary for this screen: every line it holds was composed somewhere else
    /// (a mirror host, a refusal reason), and the screen only draws it, so it is escaped here
    /// rather than trusting the caller (decision 0008; security pass on #170).
    fn rewrite(&mut self, line: &str) {
        self.line = escape::control_free(line);
        let _ = self.draw();
    }

    fn clear(&mut self) {
        let _ = self.draw();
    }

    fn settle(&mut self, line: &str) {
        self.notes.push(escape::control_free(line));
        if self.notes.len() > 8 {
            self.notes.remove(0);
        }
        let _ = self.draw();
    }
}

/// Whether a character is one frame of the run spinner: the Braille block, which is the only
/// spinner the run writes. A phase text that begins with a letter is left alone.
fn is_spinner(c: char) -> bool {
    let code = c as u32;
    (0x2800..=0x28ff).contains(&code)
}
/// A phase line as its parts: the text with the spinner and the trailing count removed, and the
/// count when the line carries one. `probing 40 mirrors… 12/40` becomes (`probing 40 mirrors…`, 12,
/// 40). A line with no count is a phase with no end in sight, and the bar is an empty track:
/// nothing on this screen moves on its own (docs/spec/tui.md, TUI-13).
/// The spinner frame at the front of the run's line, when it wrote one: the ticker
/// hands the screen a fresh frame about ten times a second while the run works, and keeps quiet
/// once it stops, so the screen animates exactly as long as the run does (TUI-13).
fn spin_of(line: &str) -> Option<char> {
    line.trim().chars().next().filter(|c| is_spinner(*c))
}

fn split_stage(line: &str) -> (String, usize, usize) {
    let mut text = line.trim();
    // A spinner glyph, when the run still writes one, is one character from the Braille block
    // followed by a space. It is recognised by its code point, not by "the first word": a phase
    // whose first word is `probing` must keep it (review of #172).
    if let Some(rest) = text.strip_prefix(is_spinner) {
        text = rest.trim();
    }
    let mut done = 0;
    let mut total = 0;
    if let Some((head, tail)) = text.rsplit_once(' ')
        && let Some((left, right)) = tail.split_once('/')
        && let (Ok(d), Ok(t)) = (left.parse::<usize>(), right.parse::<usize>())
    {
        done = d;
        total = t;
        text = head.trim();
    }
    (text.to_string(), done, total)
}

/// What one frame of the live screen draws: the phase, the count, the settled lines, and how far
/// What one frame of the live screen draws: the phase, the count, the settled lines, and how long
/// the run has been working.
pub struct LiveView<'a> {
    palette: Palette,
    stage: &'a str,
    done: usize,
    total: usize,
    notes: &'a [String],
    elapsed: u64,
    /// The spinner frame the run wrote into its own line, when it wrote one: the screen turns it,
    /// so the animation is the run's and stops when the run stops (TUI-13).
    spin: Option<char>,
}

/// One frame of the live screen: a title, the phase, a bar, the lines that have already settled,
/// and a footer that says what the keys will be once the table is there.
fn live_frame(f: &mut Frame, view: &LiveView<'_>) {
    let LiveView {
        palette,
        stage,
        done,
        total,
        notes,
        elapsed,
        spin,
    } = *view;
    let area = f.area();
    let bar = progress_bar(area.width.saturating_sub(4) as usize, done, total);
    let areas = ratatui::layout::Layout::vertical([
        ratatui::layout::Constraint::Length(3),
        ratatui::layout::Constraint::Length(2),
        ratatui::layout::Constraint::Min(3),
        ratatui::layout::Constraint::Length(1),
    ])
    .split(area);
    let title = Line::from(vec![
        Span::styled(" apt-scout ", palette.accent().add_modifier(Modifier::BOLD)),
        Span::styled("· working ", palette.quiet()),
        Span::styled(format!("{elapsed}s "), palette.quiet()),
    ]);
    f.render_widget(
        ratatui::widgets::Paragraph::new(title).block(ratatui::widgets::Block::bordered()),
        areas[0],
    );
    let phase = Line::from(vec![
        // A static mark, not a turning spinner: the screen moves when a line arrives, never on a
        // timer (DESIGN.md, motion rule; docs/spec/tui.md, TUI-13).
        Span::styled(
            spin.map_or(String::from("▸"), |frame| frame.to_string()),
            palette.accent(),
        ),
        Span::raw(" "),
        Span::styled(stage.to_string(), Style::new().add_modifier(Modifier::BOLD)),
    ]);
    f.render_widget(ratatui::widgets::Paragraph::new(phase), areas[1]);
    let mut body: Vec<Line> = vec![Line::from(Span::styled(bar, palette.good()))];
    for note in notes {
        // A neutral mark for every settled line: the line's own words say what happened, and a mark
        // guessed from prose (`contains("stale")`) would be a claim about a fact this screen does not
        // have (review of #171, P2).
        let (mark, colour) = ("·", palette.quiet());
        body.push(Line::from(vec![
            Span::styled(format!("{mark} "), colour),
            Span::styled(
                clip(note, area.width.saturating_sub(6) as usize),
                Style::new(),
            ),
        ]));
    }
    f.render_widget(
        ratatui::widgets::Paragraph::new(body).block(ratatui::widgets::Block::bordered()),
        areas[2],
    );
    let footer = if total > 0 {
        format!(
            "{done}/{total}  ·  Ctrl-C stops the run  ·  nothing is written until the plan is confirmed"
        )
    } else {
        String::from("Ctrl-C stops the run  ·  nothing is written until the plan is confirmed")
    };
    f.render_widget(
        ratatui::widgets::Paragraph::new(Span::styled(footer, palette.quiet())),
        areas[3],
    );
}

/// A bar of `width` cells: filled in proportion when the total is known, and an empty track when it
/// is not. Nothing here moves on its own (docs/spec/tui.md, TUI-13; DESIGN.md, motion rule).
fn progress_bar(width: usize, done: usize, total: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if total == 0 {
        // No count is no bar: an empty track, not a block travelling along it. Nothing on this
        // screen animates (docs/spec/tui.md, TUI-13).
        return "░".repeat(width);
    }
    // u64 arithmetic: `done * width` in usize is the one product on this screen that can
    // overflow for an input the run should never have, and a panic here would be the crash
    // the run cannot afford.
    let filled = ((done.min(total) as u64 * width as u64) / total.max(1) as u64) as usize;
    let mut bar = String::new();
    for i in 0..width {
        bar.push(if i < filled { '█' } else { '░' });
    }
    bar
}

/// How many colours the terminal can show, which is the only thing that decides which
/// Afterglow value a token becomes (DESIGN.md, colour).
///
/// Detection is a capability report, never an input: it reaches no decision, no path and no
/// written byte, so two runs that differ only in the terminal print the same words (TUI-12).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Depth {
    True,
    Ansi256,
    Ansi16,
    Mono,
}

impl Depth {
    /// The rule, pure so both branches are asserted without a terminal: `COLORTERM` reading
    /// `truecolor` or `24bit` in any case means the exact colour; a `TERM` that says `256color`
    /// means the 256-colour cube; anything else means the sixteen; and no colour at all is what
    /// `--no-color` or `NO_COLOR` selects.
    pub fn for_term(colourterm: Option<&str>, term: Option<&str>, colour: bool) -> Self {
        if !colour {
            return Depth::Mono;
        }
        if let Some(value) = colourterm
            && (value.eq_ignore_ascii_case("truecolor") || value.eq_ignore_ascii_case("24bit"))
        {
            return Depth::True;
        }
        match term {
            Some(value) if value.contains("256color") => Depth::Ansi256,
            _ => Depth::Ansi16,
        }
    }
}

/// The Afterglow palette by role: one token per meaning, and each token carries the exact colour,
/// the 256-colour cube value and the sixteen-colour fallback it degrades to.
///
/// A role is never chosen by taste and never reused for a second meaning; `the_palette_has_all_four_
/// `paths_for_every_token` is the check (DESIGN.md, colour; docs/spec/tui.md, TUI-12).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Token {
    Canvas,
    /// The single-cell dividers of the frame, which the next screen brings.
    #[allow(dead_code)]
    Rule,
    Body,
    Secondary,
    Orange,
    Mint,
    Ice,
    /// The fill behind the cursor row, which the table brings next.
    #[allow(dead_code)]
    CursorFill,
    Caution,
    Error,
}

impl Token {
    /// Every token, so a test can walk the palette instead of the screens and still cover it.
    #[cfg(test)]
    pub const ALL: [Token; 10] = [
        Token::Canvas,
        Token::Rule,
        Token::Body,
        Token::Secondary,
        Token::Orange,
        Token::Mint,
        Token::Ice,
        Token::CursorFill,
        Token::Caution,
        Token::Error,
    ];

    /// The exact colour, the cube value and the fallback, in that order.
    const fn values(self) -> ((u8, u8, u8), u8, Color) {
        match self {
            Token::Canvas => ((0x07, 0x0E, 0x14), 232, Color::Black),
            Token::Rule => ((0x24, 0x40, 0x50), 238, Color::DarkGray),
            Token::Body => ((0xDF, 0xED, 0xF2), 255, Color::White),
            Token::Secondary => ((0x93, 0xAE, 0xBD), 109, Color::Gray),
            Token::Orange => ((0xFF, 0x85, 0x48), 209, Color::Red),
            Token::Mint => ((0x54, 0xFF, 0xBF), 86, Color::Green),
            Token::Ice => ((0x61, 0xDA, 0xFA), 81, Color::Cyan),
            Token::CursorFill => ((0x12, 0x3B, 0x38), 23, Color::Blue),
            Token::Caution => ((0xFF, 0xD0, 0x70), 222, Color::Yellow),
            Token::Error => ((0xFF, 0x72, 0x7E), 210, Color::LightRed),
        }
    }

    /// The colour this token is drawn in at a depth, and `None` where nothing may be painted.
    pub fn colour(self, depth: Depth) -> Option<Color> {
        let (rgb, cube, sixteen) = self.values();
        match depth {
            Depth::True => Some(Color::Rgb(rgb.0, rgb.1, rgb.2)),
            Depth::Ansi256 => Some(Color::Indexed(cube)),
            Depth::Ansi16 => Some(sixteen),
            Depth::Mono => None,
        }
    }
}

/// The palette: the depth the terminal reported, and the only place a token becomes a style.
///
/// Colour is never the only signal: every row it tints also says the same thing in a word (a
/// refusal kind, `http`, `near`, `ahead`), so a terminal without colour loses nothing (TUI-12).
#[derive(Clone, Copy)]
pub struct Palette {
    depth: Depth,
}

impl Palette {
    pub const fn new(depth: Depth) -> Self {
        Self { depth }
    }

    /// The no-colour palette, for the tests that pin the frame in both modes: a run reaches it
    /// through `new(Depth::for_term(.., .., false))` after `--no-color` or `NO_COLOR`.
    #[cfg(test)]
    pub const fn off() -> Self {
        Self { depth: Depth::Mono }
    }

    /// Nothing is painted without a colour depth, modifiers included: `--no-color` means every
    /// style is the terminal default, not every colour only (security pass on #170).
    fn paint(&self, token: Token) -> Style {
        match token.colour(self.depth) {
            Some(colour) => Style::new().fg(colour),
            None => Style::new(),
        }
    }

    /// The canvas behind everything: the near-black blue the Afterglow frame sits on.
    fn canvas(&self) -> Style {
        match Token::Canvas.colour(self.depth) {
            Some(colour) => Style::new().bg(colour),
            None => Style::new(),
        }
    }

    fn bold(&self) -> Style {
        if matches!(self.depth, Depth::Mono) {
            Style::new()
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        }
    }

    fn good(&self) -> Style {
        self.paint(Token::Mint)
    }

    fn warn(&self) -> Style {
        self.paint(Token::Caution)
    }

    fn bad(&self) -> Style {
        self.paint(Token::Error)
    }

    fn accent(&self) -> Style {
        self.paint(Token::Orange)
    }

    fn body(&self) -> Style {
        self.paint(Token::Body)
    }

    fn ice(&self) -> Style {
        self.paint(Token::Ice)
    }

    fn quiet(&self) -> Style {
        self.paint(Token::Secondary)
    }

    /// De-emphasis, gated like a colour: a refused row is red and dimmed, and neither survives
    /// `--no-color` (docs/spec/tui.md, TUI-12).
    fn dim(&self) -> Style {
        match self.depth {
            Depth::Mono => Style::new(),
            _ => Style::new().add_modifier(Modifier::DIM),
        }
    }
}

/// The wordmark's letters, five rows by five columns, `#` for a lit cell.
///
/// They are masks, not a font: the frame draws these eight letters and nothing else, and a letter the
/// table does not carry is five spaces rather than a box (DESIGN.md, the wordmark).
const WORDMARK: [(char, [&str; 5]); 7] = [
    ('A', [" ### ", "#   #", "#####", "#   #", "#   #"]),
    ('P', ["#### ", "#   #", "#### ", "#    ", "#    "]),
    ('T', ["#####", "  #  ", "  #  ", "  #  ", "  #  "]),
    ('S', [" ####", "#    ", " ### ", "    #", "#### "]),
    ('C', [" ####", "#    ", "#    ", "#    ", " ####"]),
    ('O', [" ### ", "#   #", "#   #", "#   #", " ### "]),
    ('U', ["#   #", "#   #", "#   #", "#   #", " ### "]),
];

/// One letter's five rows, `None` for a letter the mask table does not carry.
fn letter(c: char) -> Option<[&'static str; 5]> {
    WORDMARK
        .iter()
        .find(|(glyph, _)| *glyph == c)
        .map(|(_, rows)| *rows)
}

/// The five rows of `APT SCOUT`: `APT` in the orange token, a gap, `SCOUT` in mint, one column between
/// letters. A letter with no mask is a space of the same width, so the frame never shifts.
fn wordmark_lines(palette: Palette) -> Vec<Line<'static>> {
    let mut rows: Vec<Line<'static>> = Vec::with_capacity(5);
    for y in 0..5 {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut in_orange = true;
        for (index, c) in "APTSCOUT".chars().enumerate() {
            if index == 3 {
                spans.push(Span::raw("  "));
                in_orange = false;
            }
            let style = if in_orange {
                palette.paint(Token::Orange)
            } else {
                palette.paint(Token::Mint)
            };
            let cells =
                letter(c).map_or("     ".to_string(), |rows| rows[y].replace('#', "\u{2588}"));
            spans.push(Span::styled(cells, style));
            spans.push(Span::raw(" "));
        }
        rows.push(Line::from(spans));
    }
    rows
}

/// The lag that earns the yellow tint: the same fifth of the limit the confirmation warns about,
/// so a row cannot be yellow and unwarned.
const NEAR_LAG_SECS: i64 = fresh::MAX_LAG_SECS - fresh::MAX_LAG_SECS / 5;

impl Entry {
    /// A row within a fifth of the limit: yellow, and the lag cell says `near` in the same frame,
    /// so the tint is never the only signal (docs/spec/tui.md, TUI-12).
    fn needs_attention(&self) -> bool {
        self.lag_secs > NEAR_LAG_SECS
    }
}

/// One frame: the screen the keys act on.
pub fn draw(
    frame: &mut Frame,
    model: &Model<'_>,
    state: &State,
    screen: &Screen,
    list_source: &str,
    palette: Palette,
) {
    match screen {
        Screen::Table => draw_frame(frame, model, state, list_source, palette),
        Screen::Warnings { warnings, .. } => draw_dialog(
            frame,
            " Before you confirm ",
            warnings,
            WARNINGS_KEYS,
            Tone::Warn,
            palette,
        ),
        Screen::Confirm { lines } => draw_dialog(
            frame,
            " Apply changes? ",
            lines,
            CONFIRM_KEYS,
            Tone::Plan,
            palette,
        ),
        Screen::Result { lines, .. } => {
            draw_dialog(frame, " Result ", lines, RESULT_KEYS, Tone::Plan, palette)
        }
    }
}

/// What a dialog's lines mean, which is what decides their colour: a warning is yellow, a plan's
/// added and removed lines are green and red, and anything else is plain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Warn,
    Plan,
}

/// The dialog footer: every key a dialog has, and nothing else (docs/spec/tui.md, TUI-9).
const CONFIRM_KEYS: &str = "Enter write  ·  Esc back";
const RESULT_KEYS: &str = "Enter quit";
const WARNINGS_KEYS: &str = "Enter continue  ·  Esc back";

/// A dialog: a bordered box of already-composed lines, cut with an ellipsis rather than clipped, and
/// a footer naming the keys that work on this screen.
fn draw_dialog(
    frame: &mut Frame,
    title: &str,
    lines: &[String],
    keys: &str,
    tone: Tone,
    palette: Palette,
) {
    let area = frame.area();
    let inner = usize::from(area.width.saturating_sub(2));
    let body: Vec<Line> = lines
        .iter()
        .map(|line| Line::styled(clip(line, inner), dialog_style(line, tone, palette)))
        .collect();
    let areas = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).split(area);
    frame.render_widget(
        Paragraph::new(body).block(
            // A dialog is the one place the ice token appears before the inspector does: it is the
            // frame of a decision, not of a section.
            Block::bordered().title(Span::styled(title, palette.ice().patch(palette.bold()))),
        ),
        areas[0],
    );
    frame.render_widget(
        Paragraph::new(Span::styled(keys.to_string(), palette.quiet())),
        areas[1],
    );
}

/// A line's colour: a warning is yellow whatever it says, a plan's added and removed lines are green
/// and red, and every other line keeps the terminal's own colour.
fn dialog_style(line: &str, tone: Tone, palette: Palette) -> Style {
    match tone {
        Tone::Warn => palette.warn(),
        Tone::Plan => {
            if line.starts_with('+') {
                palette.good()
            } else if line.starts_with('-') {
                palette.bad()
            } else if line.contains("nothing was written") {
                palette.warn()
            } else {
                Style::new()
            }
        }
    }
}

/// The frame around the table: a wordmark, what this run is, which section you are looking at, and at
/// the bottom what is selected, what the privilege is and which keys work (DESIGN.md, hierarchy).
///
/// Nothing here decides anything: every value is already in the model or the state.
fn draw_frame(
    frame: &mut Frame,
    model: &Model<'_>,
    state: &State,
    list_source: &str,
    palette: Palette,
) {
    let area = frame.area();
    // A short or narrow terminal collapses the branding to one identity line and drops the caution
    // line rather than the rows the table needs: the wordmark is furniture and the mirrors are the
    // reason the screen exists (DESIGN.md, geometry).
    let roomy = area.height >= 30 && area.width >= 100;
    let brand = if roomy { 5u16 } else { 1 };
    let extra = if roomy { 1u16 } else { 0 };
    let areas = Layout::vertical([
        Constraint::Length(brand),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(extra),
        Constraint::Length(1),
    ])
    .split(area);
    let top = Layout::horizontal([
        Constraint::Length(if roomy { 52 } else { 0 }),
        Constraint::Fill(1),
    ])
    .split(areas[0]);
    if roomy {
        frame.render_widget(
            ratatui::widgets::Paragraph::new(wordmark_lines(palette)),
            top[0],
        );
    }
    frame.render_widget(
        ratatui::widgets::Paragraph::new(identity_lines(model, palette, roomy))
            .alignment(ratatui::layout::Alignment::Right),
        top[1],
    );
    frame.render_widget(
        Paragraph::new(Span::styled(rule(area.width), palette.paint(Token::Rule))),
        areas[1],
    );
    frame.render_widget(Paragraph::new(section_line(model, palette)), areas[2]);
    draw_table(frame, model, state, list_source, palette, areas[3]);
    frame.render_widget(
        Paragraph::new(Span::styled(rule(area.width), palette.paint(Token::Rule))),
        areas[4],
    );
    frame.render_widget(
        Paragraph::new(summary_line(model, state, palette)),
        areas[5],
    );
    if roomy {
        frame.render_widget(Paragraph::new(caution_line(model, palette)), areas[6]);
    }
    frame.render_widget(Paragraph::new(key_bar(palette)), areas[7]);
}

/// A full-width rule of one cell, in the rule token.
fn rule(width: u16) -> String {
    "\u{2500}".repeat(usize::from(width))
}

/// What this run is, on the right of the wordmark: the distribution and the privilege, in the words the
/// rest of the run uses.
fn identity_lines(model: &Model<'_>, palette: Palette, roomy: bool) -> Vec<Line<'static>> {
    let privilege = if model.root {
        "ROOT / CAN WRITE"
    } else {
        "NON-ROOT / READ ONLY"
    };
    let badge = if model.root {
        palette.paint(Token::Caution)
    } else {
        palette.paint(Token::Ice)
    };
    let mut lines = Vec::new();
    if roomy {
        lines.push(Line::from(Span::styled("APT SCOUT", palette.quiet())));
    }
    lines.push(Line::from(Span::styled(format!(" {} ", privilege), badge)));
    lines.push(Line::from(Span::styled(
        format!("{} HOSTS", model.len()),
        palette.quiet(),
    )));
    lines
}

/// The section the screen is in, and how many mirrors each group holds.
/// The section the screen is in, and how many mirrors each group holds: the counts come from the
/// model, so the header cannot claim a number the table does not hold.
fn section_line(model: &Model<'_>, palette: Palette) -> Line<'static> {
    Line::from(vec![
        Span::styled("01", palette.paint(Token::Orange)),
        Span::styled(" / ", palette.quiet()),
        Span::styled(
            "MIRROR INDEX".to_string(),
            palette.paint(Token::Body).patch(palette.bold()),
        ),
        Span::styled(
            format!(
                "   {:02} RANKED   /   {:02} REJECTED",
                model.entries.len(),
                model.rejected.len()
            ),
            palette.quiet(),
        ),
    ])
}

/// What is selected: the primary mirror, and how many alternatives are checked with it.
fn summary_line(model: &Model<'_>, state: &State, palette: Palette) -> Line<'static> {
    let checked: Vec<usize> = state.checked.iter().copied().collect();
    let primary = checked
        .first()
        .and_then(|index| model.entries.get(*index))
        .map(|entry| entry.host.clone());
    let alternatives = checked.len().saturating_sub(1);
    match primary {
        Some(host) => Line::from(vec![
            Span::styled("PRIMARY  ", palette.quiet()),
            Span::styled(host, palette.paint(Token::Mint)),
            Span::styled(format!("   /   {alternatives} ALT"), palette.quiet()),
        ]),
        None => Line::from(Span::styled(
            "PRIMARY  none checked: Space marks a mirror",
            palette.paint(Token::Caution),
        )),
    }
}

/// The line that says what this screen cannot do, in the words of the requirement it serves.
fn caution_line(model: &Model<'_>, palette: Palette) -> Line<'static> {
    let text = if model.root {
        "Enter reviews the plan; nothing is written until you confirm it"
    } else {
        "read only: a non-root run prints the sudo command and writes nothing"
    };
    Line::from(Span::styled(text.to_string(), palette.quiet()))
}

/// The key bar: mint on the canvas, the one inverted band on the screen, so the keys are the last thing
/// the eye lands on and never in the way (DESIGN.md, hierarchy).
fn key_bar(palette: Palette) -> Line<'static> {
    let style = Style::new()
        .bg(Token::Mint.colour(Depth::Ansi16).unwrap_or(Color::Green))
        .fg(Color::Black);
    let style = if matches!(palette.depth, Depth::Mono) {
        Style::new()
    } else {
        style
    };
    Line::from(Span::styled(format!(" {} ", FOOTER), style))
}

fn draw_table(
    frame: &mut Frame,
    model: &Model<'_>,
    state: &State,
    list_source: &str,
    palette: Palette,
    area: Rect,
) {
    // Where the inspector goes decides its width, and its width decides how a fact is clipped: a side
    // panel is `INSPECTOR_WIDTH` wide whatever the screen is, so a clip calibrated to the screen would
    // cut every fact mid-word (review of #180).
    let inspector_beside = area.width >= 120;
    let panel_width = if inspector_beside {
        INSPECTOR_WIDTH
    } else {
        area.width
    };
    let panel_inner = usize::from(panel_width.saturating_sub(2));
    let lines = panel_lines(model, state, list_source, panel_inner);
    // The panel takes the rows its facts need, and never more than leaves three rows of table: TUI-1
    // makes "a narrow terminal hides nothing" a MUST, so a truncation at a small size is the
    // terminal's and not the panel's (docs/spec/tui.md, TUI-1; DESIGN.md, density).
    let panel_height = (lines.len() as u16 + 2).min(area.height.saturating_sub(3));
    // A wide terminal puts the inspector beside the table, where the demo puts it; a narrow one keeps
    // the panel underneath (DESIGN.md, geometry).
    let areas = if inspector_beside {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(INSPECTOR_WIDTH)]).split(area)
    } else {
        Layout::vertical([Constraint::Min(3), Constraint::Length(panel_height)]).split(area)
    };
    // Below a hundred columns the bar goes before the number does (DESIGN.md, the table).
    // The column set is what fits the *table*, not the screen: beside a 47-column inspector a
    // 120-column terminal leaves 73 for the table, and eleven columns need a hundred (review of #180).
    let bars = areas[0].width >= 100;
    let widths: Vec<Constraint> = if bars {
        vec![
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Fill(1),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Length(8),
            Constraint::Length(20),
            Constraint::Length(8),
            Constraint::Length(6),
            Constraint::Length(9),
            Constraint::Length(12),
        ]
    } else {
        vec![
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(9),
            Constraint::Length(9),
            Constraint::Length(9),
            Constraint::Length(12),
        ]
    };
    let headers: Vec<&str> = if bars {
        HEADERS.to_vec()
    } else {
        COMPACT_HEADERS.to_vec()
    };
    let table = Table::new(table_rows(model, state, palette, bars), widths)
        .header(Row::new(headers).style(palette.accent().patch(palette.bold())))
        .block(Block::bordered().style(palette.canvas()));
    let mut table_state = TableState::default();
    table_state.select(state.cursor);
    frame.render_stateful_widget(table, areas[0], &mut table_state);
    let body: Vec<Line> = lines.into_iter().map(Line::from).collect();
    frame.render_widget(
        Paragraph::new(body).block(Block::bordered().title(panel_title(state.pocket, palette))),
        areas[1],
    );
}

/// The inspector's width when it sits beside the table; under it the panel takes the screen's width.
/// The clip and the side rect read this one number, so a fact is never cut for a box it does not sit in
/// (review of #180).
const INSPECTOR_WIDTH: u16 = 47;

/// The panel's title: `Detail` and the pocket being shown, the active one in brackets. The marker lives
/// here because a title costs no content row, and drawn as a fact it pushed `redirects to`, `status` and
/// `selected:` off the bottom at 80x24 (review of #180, TUI-1). `Ice` is the active pocket's role
/// (DESIGN.md, geometry).
fn panel_title(pocket: Pocket, palette: Palette) -> Line<'static> {
    let (middle, active) = match pocket {
        Pocket::Updates => (" ", "[ -updates ]"),
        Pocket::Security => ("   -updates   ", "[ -security ]"),
    };
    let tail = match pocket {
        Pocket::Updates => "   -security ",
        Pocket::Security => " ",
    };
    Line::from(vec![
        Span::styled(" Detail ", palette.accent()),
        Span::styled(middle, palette.quiet()),
        Span::styled(active, palette.ice()),
        Span::styled(tail, palette.quiet()),
    ])
}

/// Cut `text` to `width` characters, marking the cut with an ellipsis. A panel that clipped
/// silently would drop exactly the information the panel exists to show (docs/spec/tui.md, TUI-3).
fn clip(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep = text.chars().take(width - 1).collect::<String>();
    format!("{keep}…")
}

/// The scheme a URL was written with, or `?` when it has none.
fn scheme_of(url: &str) -> &str {
    url.split_once("://").map_or("?", |(scheme, _)| scheme)
}

/// The panel's lines, one fact per line so nothing hides behind a column width. The list source is
/// stated once because it is a fact about the list, not about the mirror (docs/spec/tui.md, TUI-3),
/// and the selection is stated once because it is what the write would use (TUI-5).
fn panel_lines(model: &Model<'_>, state: &State, list_source: &str, width: usize) -> Vec<String> {
    let mut out = vec![clip(&format!("mirrors: {list_source}"), width)];
    let Some(row) = state.cursor else {
        out.push(clip("no mirror to show", width));
        return out;
    };
    if let Some(rejected) = model.rejected.get(row.wrapping_sub(model.entries.len()))
        && row >= model.entries.len()
    {
        // A refused row has no measurements, so the panel shows the reason instead of them.
        out.push(clip(&rejected.host, width));
        out.push(clip(
            &format!("status: rejected ({})", rejected.kind),
            width,
        ));
        out.push(clip(&format!("reason: {}", rejected.why), width));
        out.push(clip("not checkable: the probe refused this mirror", width));
        return out;
    }
    let (Some(entry), Some(facts)) = (model.entries.get(row), model.facts.get(row)) else {
        out.push(clip("no mirror to show", width));
        return out;
    };
    out.push(clip(&facts.url, width));
    // The pocket being shown is marked in the border's title, not here: a title costs no content row,
    // and a marker drawn as a fact cost three of them at 80x24 (review of #180, TUI-1).
    let same = if facts.same_as {
        " (same as server)"
    } else {
        ""
    };
    out.push(clip(
        &format!(
            "country: {}  ip: {}  as: {}{same}",
            facts.place, facts.ip, facts.as_label
        ),
        width,
    ));
    // The column and the panel use one word for one value: the table's `latency` is the time to
    // first byte (docs/spec/pipeline.md step 7), and the panel does not rename it.
    out.push(clip(
        &format!(
            "scheme: {}  latency: {} ms  throughput: {}",
            scheme_of(&facts.url),
            entry.latency_ms,
            throughput_cell(entry.throughput_bps)
        ),
        width,
    ));
    out.push(clip(&format!("-updates: {}", facts.updates_text), width));
    out.push(clip(&format!("-security: {}", facts.security_text), width));
    // The signature line is scoped to the pocket above it: the panel holds one proof, the `-updates`
    // one the ranking used, so in the `-security` pocket it says what that pocket has rather than
    // lending the updates proof to a suite it never described (security pass on #180).
    match state.pocket {
        Pocket::Updates => out.push(clip(
            &format!("signature: {}  (InRelease -updates)", facts.signature_text),
            width,
        )),
        // The subject, not the value: the `-security` line above already carried the value, and a
        // second copy of it named nothing (review of #180).
        Pocket::Security => out.push(clip("signature: not measured for -security", width)),
    }
    if let Some(host) = &facts.redirect {
        out.push(clip(&format!("redirects to {host}"), width));
    }
    out.push(clip("status: accepted", width));
    let (primary, alternatives) = primary_and_alternatives(model, state);
    let summary = match primary {
        Some(index) => format!(
            "selected: primary {} · {} alternative{}",
            host_cell(&model.entries[index]),
            alternatives.len(),
            if alternatives.len() == 1 { "" } else { "s" }
        ),
        None => String::from("selected: none; Space checks the mirror under the cursor"),
    };
    out.push(clip(&summary, width));
    out
}

fn restore(terminal: &mut Terminal<CrosstermBackend<Stdout>>) {
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        DisableBracketedPaste,
        LeaveAlternateScreen
    );
    let _ = terminal.show_cursor();
}

/// What a terminal that gives no size is assumed to be: 80 columns by 24 rows.
const FALLBACK_AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 80,
    height: 24,
};

/// The drawable area, in cells. `WindowSize` carries both cells and pixels, and the pixels are the
/// trap: `width` and `height` there are `ws_xpixel`/`ws_ypixel`, so a viewport built from them is a
/// 1920x1080 "cell" area that no terminal can draw.
fn area_of(size: WindowSize) -> Rect {
    Rect::new(0, 0, size.columns, size.rows)
}

/// Raw mode and the alternate screen, undone on drop — so an early `?` or a panic cannot leave the
/// terminal unusable.
struct Session {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    /// Restoring twice is harmless, but doing it once is the contract: an explicit call
    /// and drop must not both talk to the terminal.
    restored: bool,
}

impl Session {
    fn start() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen, EnableBracketedPaste) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        // The area comes from an ioctl and never from tput: crossterm's own size query falls
        // back to running tput through PATH when the ioctl fails, and a root TUI must not resolve a
        // command through the user's PATH (docs/threat-model.md, B7).
        let area = window_size().map_or(FALLBACK_AREA, area_of);
        let options = TerminalOptions {
            viewport: Viewport::Fixed(area),
        };
        match Terminal::with_options(CrosstermBackend::new(stdout), options) {
            Ok(terminal) => Ok(Self {
                terminal,
                restored: false,
            }),
            Err(error) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
                Err(error)
            }
        }
    }

    fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        restore(&mut self.terminal);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.restore();
    }
}

/// What a key did to the screen.
enum Route {
    Stay(Screen),
    Quit,
}

/// One key on one screen, as a pure state transition. Separate from [`run`] so the flow is testable
/// without a terminal: the keys, the driver's answers and the screen that follows are a unit that
/// needs no TTY (docs/spec/tui.md, TUI-7).
fn route(
    screen: &Screen,
    key: KeyCode,
    ctrl: bool,
    model: &Model<'_>,
    state: &mut State,
    driver: &mut dyn Driver,
) -> Route {
    match screen {
        Screen::Table => match key {
            KeyCode::Char('q') | KeyCode::Esc => Route::Quit,
            KeyCode::Char('c') if ctrl => Route::Quit,
            KeyCode::Down | KeyCode::Char('j') => {
                state.move_by(model, 1);
                Route::Stay(Screen::Table)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.move_by(model, -1);
                Route::Stay(Screen::Table)
            }
            KeyCode::Char(' ') => {
                state.toggle(model);
                Route::Stay(Screen::Table)
            }
            // The arrows switch the inspector's pocket: they inspect, they never check, and
            // they never reach the plan (TUI-3, TUI-4).
            KeyCode::Left | KeyCode::Right => {
                state.pocket = match state.pocket {
                    Pocket::Updates => Pocket::Security,
                    Pocket::Security => Pocket::Updates,
                };
                Route::Stay(Screen::Table)
            }
            KeyCode::Enter => {
                let (primary, alternatives) = primary_and_alternatives(model, state);
                let mut chosen: Vec<usize> = Vec::new();
                if let Some(primary) = primary {
                    chosen.push(primary);
                    chosen.extend(alternatives);
                }
                Route::Stay(match driver.prepare(&chosen) {
                    Prepared::Plan { lines, warnings } if warnings.is_empty() => {
                        Screen::Confirm { lines }
                    }
                    // A warning is read before the plan is confirmed, never after (TUI-8).
                    Prepared::Plan { lines, warnings } => Screen::Warnings { lines, warnings },
                    Prepared::Refused { lines, exit } => Screen::Result {
                        lines,
                        exit,
                        landed: false,
                    },
                })
            }
            _ => Route::Stay(Screen::Table),
        },
        // The dialog accepts no toggle: nothing the plan describes can change under it, so the plan
        // cannot go stale between the screen and the write (docs/spec/tui.md, TUI-7).
        Screen::Warnings { lines, .. } => match key {
            KeyCode::Enter => Route::Stay(Screen::Confirm {
                lines: lines.clone(),
            }),
            KeyCode::Esc => Route::Stay(Screen::Table),
            KeyCode::Char('c') if ctrl => Route::Quit,
            _ => Route::Stay(screen.clone()),
        },
        Screen::Confirm { .. } => match key {
            KeyCode::Enter => {
                let committed = if driver.root() {
                    driver.commit()
                } else {
                    Committed::NotRoot {
                        line: driver.sudo_line(),
                    }
                };
                let (lines, exit, landed) = match committed {
                    Committed::Written { lines } => (lines, 0, true),
                    Committed::Refused { lines, exit } => (lines, exit, false),
                    // The plain run prints this line and exits 3, so the TUI's last screen repeats it and
                    // the process leaves with the same code (docs/spec/tui.md, TUI-7 step 2).
                    Committed::NotRoot { line } => (vec![line], 3, false),
                };
                Route::Stay(Screen::Result {
                    lines,
                    exit,
                    landed,
                })
            }
            KeyCode::Esc => Route::Stay(Screen::Table),
            KeyCode::Char('c') if ctrl => Route::Quit,
            _ => Route::Stay(screen.clone()),
        },
        Screen::Result { .. } => match key {
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => Route::Quit,
            KeyCode::Char('c') if ctrl => Route::Quit,
            _ => Route::Stay(screen.clone()),
        },
    }
}

/// How a TUI session ended.
///
/// A write that has already landed outranks a terminal that broke afterwards: the exit code is the
/// write's outcome, and the terminal error is reported beside it rather than in place of it
/// (security audit of PR #162).
pub struct Ended {
    pub exit: u8,
    pub error: Option<io::Error>,
    /// A write landed before the terminal failed, if it failed at all.
    pub landed: bool,
}

/// Run until the user leaves. The terminal is restored on every exit path: `q`, `Esc`, Ctrl-C, a
/// read or draw error, and a panic (the hook restores before it chains to the previous one).
pub fn run(
    model: &Model<'_>,
    list_source: &str,
    driver: &mut dyn Driver,
    palette: Palette,
) -> Ended {
    let mut session = match Session::start() {
        Ok(session) => session,
        Err(error) => {
            return Ended {
                exit: 1,
                error: Some(error),
                landed: false,
            };
        }
    };
    let hooks = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
        let _ = execute!(io::stdout(), ratatui::crossterm::cursor::Show);
        hooks(info);
    }));
    let mut state = State::new(model);
    let mut screen = Screen::Table;
    let mut exit = 0;
    let mut landed = false;
    let mut error: Option<io::Error> = None;
    loop {
        if let Err(draw_error) = session
            .terminal
            .draw(|frame| draw(frame, model, &state, &screen, list_source, palette))
        {
            error = Some(draw_error);
            break;
        }
        let quit = match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                match route(&screen, key.code, ctrl, model, &mut state, driver) {
                    Route::Stay(next) => {
                        if let Screen::Result {
                            exit: code,
                            landed: wrote,
                            ..
                        } = &next
                        {
                            exit = *code;
                            landed = *wrote;
                        }
                        screen = next;
                        false
                    }
                    Route::Quit => true,
                }
            }
            Ok(Event::Resize(width, height)) => {
                session.terminal.resize(Rect::new(0, 0, width, height)).ok();
                false
            }
            Ok(_) => false,
            Err(read_error) => {
                error = Some(read_error);
                break;
            }
        };
        if quit {
            break;
        }
    }
    session.restore();
    Ended {
        exit,
        error,
        landed,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONFIRM_KEYS, Committed, Depth, Driver, Entry, FALLBACK_AREA, LiveView, Model,
        NEAR_LAG_SECS, Palette, Pocket, Prepared, RejectedRow, Route, Screen, State, Token, Tone,
        WORDMARK, area_of, clip, draw, draw_dialog, lag_cell, letter, live_frame,
        primary_and_alternatives, progress_bar, route, scheme_of, speed_bar, spin_of, split_stage,
        wordmark_lines,
    };
    use crate::DetailFacts;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode;
    use ratatui::crossterm::terminal::WindowSize;

    fn entries() -> Vec<Entry> {
        vec![
            Entry {
                host: String::from("mirror.example"),
                country: String::from("LT"),
                latency_ms: 21,
                throughput_bps: 12_400_000,
                lag_secs: 3 * 3600,
                verified: true,
                recommended: true,
            },
            Entry {
                host: String::from("slow.example"),
                country: String::from("DE"),
                latency_ms: 88,
                throughput_bps: 0,
                lag_secs: -60,
                verified: false,
                recommended: false,
            },
        ]
    }

    /// One detail fact set per entry, so the panel and the table describe the same mirror.
    fn facts() -> Vec<DetailFacts> {
        vec![
            DetailFacts {
                url: String::from("http://mirror.example/ubuntu/"),
                place: String::from("Lithuania"),
                ip: String::from("192.0.2.7"),
                as_label: String::from("12929 (Telia)"),
                updates_text: String::from("2026-11-12 08:29 UTC, 5m lag"),
                security_text: String::from("no InRelease"),
                signature_text: String::from("verified"),
                redirect: Some(String::from("mirror.example.net")),
                same_as: true,
            },
            DetailFacts {
                url: String::from("https://slow.example/ubuntu/"),
                place: String::from("Germany"),
                ip: String::from("198.51.100.9"),
                as_label: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:34 UTC, -1m lag"),
                security_text: String::from("2026-11-12 08:30 UTC, 1m lag"),
                signature_text: String::from("unverified (no signature)"),
                redirect: None,
                same_as: false,
            },
        ]
    }

    fn rejected() -> Vec<RejectedRow> {
        vec![RejectedRow {
            host: String::from("gone.example"),
            kind: String::from("404"),
            why: String::from("HTTP 404 not found"),
        }]
    }

    const LIST: &str = "https://launchpad.net/ubuntu/+archivemirrors";

    fn render(model: &Model<'_>, state: &State) -> String {
        render_at(model, state, 92, 26)
    }

    fn render_at(model: &Model<'_>, state: &State, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, model, state, &Screen::Table, LIST, Palette::off()))
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    /// A model over the three fixtures, with a fresh state: cursor on the first row and the
    /// recommended mirror checked.
    fn fixture() -> (Vec<Entry>, Vec<DetailFacts>, Vec<RejectedRow>) {
        (entries(), facts(), rejected())
    }

    #[test]
    fn the_area_is_cells_not_pixels() {
        // A 1920x1080 terminal of 8x16 pixel cells: the cell counts are 240 and 67, and a
        // viewport built from `width`/`height` would ask for 1920 columns.
        let size = WindowSize {
            rows: 67,
            columns: 240,
            width: 1920,
            height: 1080,
        };
        let area = area_of(size);
        assert_eq!((area.width, area.height), (240, 67));
        assert_eq!((FALLBACK_AREA.width, FALLBACK_AREA.height), (80, 24));
    }

    #[test]
    fn the_table_shows_each_mirror_with_its_measurements() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render(&model, &state);
        assert!(text.contains("mirror.example"), "{text}");
        assert!(text.contains("slow.example"), "{text}");
        assert!(text.contains("21 ms"), "{text}");
        assert!(text.contains("12.4 MB/s"), "{text}");
        assert!(text.contains("3h"), "{text}");
        assert!(
            text.contains("ahead"),
            "lag of a mirror that is newer than the reference: {text}"
        );
    }

    #[test]
    fn the_recommended_mirror_is_checked_and_badged() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render(&model, &state);
        assert!(text.contains("[x]"), "{text}");
        assert!(text.contains("[ ]"), "{text}");
        assert!(text.contains("Recommended"), "{text}");
        assert!(text.contains("slow.example ?"), "{text}");
    }

    #[test]
    fn the_footer_advertises_the_keys_that_work() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render(&model, &state);
        assert!(text.contains("q/Esc quit"), "{text}");
        assert!(text.contains("Space check"), "{text}");
        assert!(
            !text.contains("read only"),
            "a footer must not claim the run changes nothing: {text}"
        );
    }

    #[test]
    fn an_empty_ranking_still_draws_its_header_and_footer() {
        let model = Model {
            entries: &[],
            facts: &[],
            rejected: &[],
            root: false,
        };
        let state = State::new(&model);
        let text = render(&model, &state);
        assert!(text.contains("HOST"), "{text}");
        assert!(text.contains("q/Esc quit"), "{text}");
        assert!(text.contains("no mirror to show"), "{text}");
    }

    #[test]
    fn clip_marks_what_it_cut() {
        assert_eq!(clip("abcdef", 6), "abcdef");
        assert_eq!(clip("abcdef", 3), "ab…");
        assert_eq!(clip("abcdef", 0), "");
    }

    #[test]
    fn the_scheme_comes_from_the_url() {
        assert_eq!(scheme_of("https://a.example/ubuntu/"), "https");
        assert_eq!(scheme_of("nonsense"), "?");
    }

    #[test]
    fn the_panel_shows_the_facts_of_the_highlighted_mirror() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        // Taller than the minimum, so the panel is not truncating: this asserts the facts, not the
        // eight-row promise, which the truncation test covers.
        let text = render_at(&model, &state, 100, 44);
        assert!(
            text.contains("mirrors: https://launchpad.net/ubuntu/+archivemirrors"),
            "{text}"
        );
        assert!(
            text.contains("country: Lithuania  ip: 192.0.2.7  as: 12929 (Telia) (same as server)"),
            "{text}"
        );
        assert!(text.contains("scheme: http  latency: 21 ms"), "{text}");
        assert!(
            text.contains("-updates: 2026-11-12 08:29 UTC, 5m lag"),
            "{text}"
        );
        assert!(text.contains("-security: no InRelease"), "{text}");
        assert!(text.contains("signature: verified"), "{text}");
        assert!(text.contains("redirects to mirror.example.net"), "{text}");
        assert!(text.contains("status: accepted"), "{text}");
    }

    #[test]
    fn the_panel_follows_the_highlight() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 1);
        let text = render(&model, &state);
        assert!(text.contains("country: Germany"), "{text}");
        assert!(text.contains("signature: unverified"), "{text}");
        assert!(!text.contains("redirects to"), "{text}");
    }

    #[test]
    fn a_narrow_terminal_ellipsizes_the_panel_instead_of_clipping_it() {
        // 60 columns, and a country name that cannot fit: the panel must show where it cut,
        // because a silently clipped fact is the one thing TUI-3 exists to prevent.
        let (entries, mut facts, rejected) = fixture();
        facts[0].place = "X".repeat(80);
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render_at(&model, &state, 60, 26);
        assert!(text.contains("country: XXX"), "{text}");
        assert!(
            text.lines()
                .any(|line| line.contains("country:") && line.contains("…│")),
            "the cut is not visible: {text}"
        );
    }

    #[test]
    fn a_refused_mirror_is_dimmed_numbered_after_the_ranked_ones_and_carries_its_reason() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 2);
        let text = render(&model, &state);
        assert!(text.contains("gone.example"), "{text}");
        assert!(text.contains("404"), "{text}");
        assert!(text.contains("status: rejected (404)"), "{text}");
        assert!(text.contains("reason: HTTP 404 not found"), "{text}");
        assert!(text.contains("not checkable"), "{text}");
        // Rank numbers belong to the ranked rows: the refused row has none.
        assert!(!text.contains(" 3 "), "a refused row was numbered: {text}");
    }

    #[test]
    fn space_on_a_refused_row_checks_nothing() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 2);
        state.toggle(&model);
        assert_eq!(
            state.checked.len(),
            1,
            "only the recommended mirror is checked"
        );
    }

    #[test]
    fn the_first_checked_mirror_in_rank_order_is_the_primary() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 1);
        state.toggle(&model);
        let (primary, alternatives) = primary_and_alternatives(&model, &state);
        assert_eq!(primary, Some(0));
        assert_eq!(alternatives, vec![1]);
        let text = render(&model, &state);
        // The label and the host must be on one line: three independent substrings would pass with the
        // primary named somewhere and the host named somewhere else.
        assert!(
            text.lines()
                .any(|line| line.contains("PRIMARY") && line.contains("mirror.example")),
            "{text}"
        );
        assert!(text.lines().any(|line| line.contains("1 ALT")), "{text}");
    }

    #[test]
    fn checking_the_same_mirror_twice_unchecks_it() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.toggle(&model);
        assert!(
            state.checked.is_empty(),
            "the recommended mirror was unchecked"
        );
        let (primary, alternatives) = primary_and_alternatives(&model, &state);
        assert_eq!(primary, None);
        assert!(alternatives.is_empty());
    }

    /// A driver that records what the flow asked of it and never writes.
    struct FakeDriver {
        root: bool,
        prepared_with: Vec<usize>,
        commits: usize,
        plan: Vec<String>,
        warnings: Vec<String>,
    }

    impl Driver for FakeDriver {
        fn prepare(&mut self, chosen: &[usize]) -> Prepared {
            self.prepared_with = chosen.to_vec();
            Prepared::Plan {
                lines: self.plan.clone(),
                warnings: self.warnings.clone(),
            }
        }

        fn commit(&mut self) -> Committed {
            self.commits += 1;
            Committed::Written {
                lines: vec![String::from("wrote nothing in this test")],
            }
        }

        fn root(&self) -> bool {
            self.root
        }

        fn sudo_line(&self) -> String {
            String::from("sudo apt-scout --tui")
        }
    }

    fn fake(root: bool) -> FakeDriver {
        FakeDriver {
            root,
            prepared_with: Vec::new(),
            commits: 0,
            plan: vec![String::from(
                "  sources.list  http://a.example  ->  http://b.example",
            )],
            warnings: Vec::new(),
        }
    }

    /// `Enter` on the table asks the driver to build a plan for exactly the checked rows, in rank
    /// order, and the screen that follows is the confirmation (docs/spec/tui.md, TUI-7).
    #[test]
    fn enter_on_the_table_prepares_the_plan_for_the_checked_rows() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 1);
        state.toggle(&model);
        let mut driver = fake(true);
        let route = route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
        );
        assert_eq!(
            driver.prepared_with,
            vec![0, 1],
            "primary first, then alternatives"
        );
        match route {
            Route::Stay(Screen::Confirm { lines }) => assert_eq!(lines, driver.plan),
            _ => panic!("Enter on the table must open the confirmation"),
        }
    }

    /// A non-root uid confirms the same plan and writes nothing: the writer is never called, and the
    /// screen prints the line that runs the same mode under `sudo` (docs/spec/tui.md, TUI-10).
    #[test]
    fn a_non_root_confirmation_never_calls_the_writer() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(false);
        let confirm = Screen::Confirm {
            lines: vec![String::from("a plan")],
        };
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
        ) {
            Route::Stay(Screen::Result { lines, .. }) => {
                assert_eq!(lines, vec![String::from("sudo apt-scout --tui")]);
            }
            _ => panic!("a confirmation must land on the result screen"),
        }
        assert_eq!(
            driver.commits, 0,
            "a non-root run must never reach the writer"
        );
    }

    /// The dialog takes no toggle: the plan on screen cannot go stale while it is open.
    #[test]
    fn the_confirmation_accepts_no_toggle() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let checked_before = state.checked.clone();
        let mut driver = fake(true);
        let confirm = Screen::Confirm {
            lines: vec![String::from("a plan")],
        };
        match route(
            &confirm,
            KeyCode::Char(' '),
            false,
            &model,
            &mut state,
            &mut driver,
        ) {
            Route::Stay(Screen::Confirm { lines }) => {
                assert_eq!(lines, vec![String::from("a plan")])
            }
            _ => panic!("Space on the confirmation must change nothing"),
        }
        assert_eq!(state.checked, checked_before);
    }

    /// Every dialog names the keys it has, and only those (docs/spec/tui.md, TUI-9).
    #[test]
    fn a_dialog_footer_names_its_keys() {
        let backend = TestBackend::new(80, 12);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| {
                draw_dialog(
                    frame,
                    " Apply changes? ",
                    &[String::from("a plan")],
                    CONFIRM_KEYS,
                    Tone::Plan,
                    Palette::off(),
                )
            })
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
        }
        assert!(text.contains("Apply changes?"), "{text}");
        assert!(text.contains("Enter write"), "{text}");
        assert!(text.contains("Esc back"), "{text}");
    }

    /// Two mirrors whose escaped display URLs collide must stay two rows: checking one prepares its
    /// own index, not the other's (security audit of PR #162 — `control_free` is not injective).
    #[test]
    fn a_colliding_display_url_does_not_check_the_other_row() {
        let entries = vec![
            Entry {
                host: String::from("a.example"),
                country: String::from("LT"),
                latency_ms: 10,
                throughput_bps: 1_000_000,
                lag_secs: 0,
                verified: true,
                recommended: false,
            },
            Entry {
                host: String::from("b.example"),
                country: String::from("LT"),
                latency_ms: 10,
                throughput_bps: 1_000_000,
                lag_secs: 0,
                verified: true,
                recommended: false,
            },
        ];
        let facts = vec![
            DetailFacts {
                url: String::from("http://collide.example/ubuntu/"),
                place: String::from("Lithuania"),
                ip: String::from("192.0.2.1"),
                as_label: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:29 UTC, 0m lag"),
                security_text: String::from("no InRelease"),
                signature_text: String::from("verified"),
                redirect: None,
                same_as: false,
            },
            // The same escaped URL for a different row: the collision the string key could not see.
            DetailFacts {
                url: String::from("http://collide.example/ubuntu/"),
                place: String::from("Lithuania"),
                ip: String::from("192.0.2.2"),
                as_label: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:29 UTC, 0m lag"),
                security_text: String::from("no InRelease"),
                signature_text: String::from("verified"),
                redirect: None,
                same_as: false,
            },
        ];
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &[],
            root: false,
        };
        let mut state = State::new(&model);
        assert!(state.checked.is_empty(), "neither row is recommended");
        state.move_by(&model, 1);
        state.toggle(&model);
        let (primary, alternatives) = primary_and_alternatives(&model, &state);
        assert_eq!(
            primary,
            Some(1),
            "the row under the cursor is the one prepared"
        );
        assert!(alternatives.is_empty(), "the colliding row is not checked");
    }

    /// The wire the exit contract rests on: a confirmation whose writer succeeded lands with exit 0
    /// and `landed: true`, and nothing else does (security audit of PR #162 — the wiring was untested).
    #[test]
    fn a_written_plan_lands_with_exit_zero() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let confirm = Screen::Confirm {
            lines: vec![String::from("a plan")],
        };
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
        ) {
            Route::Stay(Screen::Result { exit, landed, .. }) => {
                assert_eq!(exit, 0, "a write that returned Ok is a successful run");
                assert!(landed, "the writer ran, so the run landed");
            }
            _ => panic!("a confirmation must land on the result screen"),
        }
        assert_eq!(driver.commits, 1);
    }

    /// A warning is an extra step, and an extra step appears only when there is one (TUI-8).
    #[test]
    fn a_warning_gets_its_own_step_before_the_confirmation() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        driver.warnings = vec![String::from("mirror.example is served over http")];
        let mut screen = Screen::Table;
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
        ) {
            Route::Stay(Screen::Warnings { warnings, lines }) => {
                assert_eq!(warnings.len(), 1);
                assert_eq!(lines, driver.plan);
                screen = Screen::Warnings { lines, warnings };
            }
            _ => panic!("a plan with a warning must show it first"),
        }
        // Enter on the warning continues to the confirmation, with the same plan.
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
        ) {
            Route::Stay(Screen::Confirm { lines }) => assert_eq!(lines, driver.plan),
            _ => panic!("Enter on a warning must continue to the confirmation"),
        }
    }

    /// No warning, no step: the table goes straight to the confirmation.
    #[test]
    fn a_plan_without_a_warning_skips_the_extra_step() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("a plan with no warning must go straight to the confirmation"),
        }
    }

    /// A render helper that returns the frame as text, so a snapshot can compare it whole.
    fn frame_text(
        width: u16,
        height: u16,
        screen: &Screen,
        model: &Model<'_>,
        state: &State,
    ) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, model, state, screen, LIST, Palette::off()))
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    /// The foreground a cell is drawn in, by the row that contains `needle`: the tint is pinned at
    /// the cell the row actually paints, not merely present somewhere in the frame (TUI-12).
    fn cell_of_row(
        width: u16,
        height: u16,
        palette: Palette,
        needle: &str,
    ) -> ratatui::buffer::Cell {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        terminal
            .draw(|frame| draw(frame, &model, &state, &Screen::Table, LIST, palette))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        for y in 0..buffer.area.height {
            let mut text = String::new();
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            if text.contains(needle) {
                // The cell the needle starts in, not a column picked by hand: the table
                // has eleven columns now and their widths depend on the terminal (review of #179).
                let offset = text.find(needle).unwrap_or(0) as u16;
                return buffer[(offset.min(buffer.area.width.saturating_sub(1)), y)].clone();
            }
        }
        panic!("no row contains {needle:?}");
    }

    fn fg_of_row(width: u16, height: u16, palette: Palette, needle: &str) -> ratatui::style::Color {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        terminal
            .draw(|frame| draw(frame, &model, &state, &Screen::Table, LIST, palette))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        for y in 0..buffer.area.height {
            let mut text = String::new();
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            if text.contains(needle) {
                let offset = text.find(needle).unwrap_or(0) as u16;
                return buffer[(offset.min(buffer.area.width.saturating_sub(1)), y)].fg;
            }
        }
        panic!("no row contains {needle:?}");
    }

    /// Green is the recommended row's own tint, not the checked mark's: the cell this reads is the
    /// host's, and the mark sits in column 1 (review of #170, P1-1).
    #[test]
    fn the_recommended_row_is_green_at_its_own_cells() {
        assert_eq!(
            fg_of_row(80, 24, Palette::new(Depth::True), "mirror.example"),
            Token::Mint.colour(Depth::True).expect("mint"),
        );
    }

    /// Yellow is required by TUI-12 and the row says `near` in the same frame, so a terminal without
    /// colour loses nothing (review of #170, P1-2 and P2-3).
    #[test]
    fn a_row_near_the_limit_is_yellow_and_says_near() {
        let mut rows = entries();
        rows[0].recommended = false;
        rows[0].lag_secs = NEAR_LAG_SECS + 1;
        let facts = facts();
        let rejected = rejected();
        let model = Model {
            entries: &rows,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let text = frame_of(&model, &Screen::Table, Palette::new(Depth::True));
        assert!(text.contains("near"), "the lag cell must say near: {text}");
        assert_eq!(
            fg_at(
                &model,
                &Screen::Table,
                Palette::new(Depth::True),
                "mirror.example"
            ),
            Token::Caution.colour(Depth::True).expect("caution"),
        );
        assert_eq!(lag_cell(NEAR_LAG_SECS + 1), "19h near");
        assert_eq!(lag_cell(NEAR_LAG_SECS), "19h");
    }

    /// Render a model and return the frame as text, one line per screen row.
    fn frame_of(model: &Model<'_>, screen: &Screen, palette: Palette) -> String {
        let state = State::new(model);
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, model, &state, screen, LIST, palette))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    /// The foreground of the cell at column 12 on the row that contains `needle`.
    fn fg_at(
        model: &Model<'_>,
        screen: &Screen,
        palette: Palette,
        needle: &str,
    ) -> ratatui::style::Color {
        let state = State::new(model);
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, model, &state, screen, LIST, palette))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        for y in 0..buffer.area.height {
            let mut text = String::new();
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            if text.contains(needle) {
                let offset = text.find(needle).unwrap_or(0) as u16;
                return buffer[(offset.min(buffer.area.width.saturating_sub(1)), y)].fg;
            }
        }
        panic!("no row contains {needle:?}");
    }

    /// A refused row is red, and red is the whole signal it carries besides its kind.
    #[test]
    fn the_refused_row_is_red_and_dimmed() {
        let cell = cell_of_row(80, 24, Palette::new(Depth::True), "gone.example");
        assert_eq!(cell.fg, Token::Error.colour(Depth::True).expect("error"));
        assert!(
            cell.modifier.contains(ratatui::style::Modifier::DIM),
            "a refused row is de-emphasised, and AGENTS.md promises it: {cell:?}"
        );
    }
    /// `--no-color` paints nothing: no foreground, and no bold or dim either — the first version of
    /// this test checked only the foreground, which is how a `DIM` survived the palette off
    /// (security pass on #170). The one exception is the cursor's highlight, which is how the user
    /// sees where the cursor is.
    #[test]
    fn no_color_paints_every_cell_the_same() {
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        terminal
            .draw(|frame| draw(frame, &model, &state, &Screen::Table, LIST, Palette::off()))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let cell = &buffer[(x, y)];
                assert_eq!(
                    cell.fg,
                    ratatui::style::Color::Reset,
                    "a cell was painted with the palette off at {x},{y}"
                );
                let allowed = ratatui::style::Modifier::REVERSED;
                let extra = cell.modifier.difference(allowed);
                assert!(
                    extra.is_empty(),
                    "a modifier survived the palette off at {x},{y}: {extra:?}"
                );
            }
        }
    }

    /// A line the live screen is handed is escaped where the screen takes it, so a hostile host
    /// cannot reach the terminal even if a caller forgot (security pass on #170).
    #[test]
    fn the_live_screen_escapes_the_lines_it_is_handed() {
        // The transformation the sink applies, without the terminal: `Live::rewrite` and
        // `Live::settle` both pass through the same function.
        let hostile = "evil\u{7}.example is served over http";
        let clean = crate::escape::control_free(hostile);
        assert!(
            !clean.contains('\u{7}'),
            "a control character survived: {clean:?}"
        );
        assert!(
            clean.contains("evil"),
            "the host must still be read: {clean:?}"
        );
    }
    /// The screen turns the run's own spinner: a frame the ticker wrote is drawn, and a line with no
    /// frame keeps the static mark, so a finished run does not spin (docs/spec/tui.md, TUI-13).
    #[test]
    fn the_screen_turns_the_run_spinner_and_stops_with_it() {
        let braille = '⠋';
        assert_eq!(
            spin_of(&format!("{braille} probing 40 mirrors… 12/40")),
            Some(braille)
        );
        assert_eq!(spin_of("probing 40 mirrors… 12/40"), None);
        // A phase whose first character is a letter is never mistaken for a frame.
        assert_eq!(spin_of("verifying the reference"), None);
    }
    /// A phase line with no spinner glyph keeps its first word: `probing 40 mirrors… 12/40` is a
    /// phase whose text starts with `probing`, and stripping the first word would lose it
    /// (review of #172).
    #[test]
    fn a_phase_without_a_spinner_keeps_its_first_word() {
        let (stage, done, total) = split_stage("probing 40 mirrors… 12/40");
        assert_eq!(stage, "probing 40 mirrors…");
        assert_eq!((done, total), (12, 40));
        let (stage, _, _) = split_stage("verifying the reference");
        assert_eq!(stage, "verifying the reference");
    }
    /// The live screen reads a phase line apart: the count is what the bar fills to, and the rest
    /// is the phase's own text (docs/spec/tui.md, TUI-13).
    #[test]
    fn a_phase_line_is_read_apart_from_its_count() {
        let (stage, done, total) = split_stage("⠋ probing 40 mirrors… 12/40");
        assert_eq!(stage, "probing 40 mirrors…");
        assert_eq!((done, total), (12, 40));
        let (stage, done, total) = split_stage("⠙ verifying the reference");
        assert_eq!(stage, "verifying the reference");
        assert_eq!((done, total), (0, 0));
        let (stage, done, total) = split_stage("⠹ reading 3 sources");
        assert_eq!(stage, "reading 3 sources");
        assert_eq!((done, total), (0, 0));
    }

    /// The bar is filled in proportion, and a phase with no count is an empty track: an unknown
    /// total is not a bar that moves.
    #[test]
    fn the_bar_fills_and_an_unknown_total_is_an_empty_track() {
        assert_eq!(progress_bar(4, 0, 4), "░░░░");
        assert_eq!(progress_bar(4, 2, 4), "██░░");
        assert_eq!(progress_bar(4, 4, 4), "████");
        // No count is an empty track, never a travelling block: nothing animates (TUI-13).
        assert_eq!(progress_bar(4, 0, 0), "░░░░");
        assert_eq!(progress_bar(4, 4, 4), "████");
        assert_eq!(progress_bar(4, 9, 4), "████");
        assert_eq!(progress_bar(0, 1, 2), "");
    }

    /// `Terminal::draw` hides the cursor on every frame, and a unit test cannot observe a real
    /// terminal, so this reads the source: the live screen must show the cursor after a frame and
    /// again on drop. It exists because that fix was once lost in a rewrite and only a security
    /// pass noticed (PR #171).
    #[test]
    fn the_live_screen_shows_the_cursor_after_a_frame_and_on_drop() {
        let source = include_str!("tui.rs");
        let live = source.split("impl Live {").nth(1).expect("the live impl");
        let live = &live[..live.find("impl Drop for Live").expect("the drop")];
        assert!(
            live.contains("self.terminal.show_cursor()"),
            "the live screen must show the cursor after a frame"
        );
        let drop_impl = source.split("impl Drop for Live").nth(1).expect("the drop");
        let drop_impl = &drop_impl[..drop_impl.find('}').expect("a body")];
        assert!(
            drop_impl.contains("show_cursor"),
            "the drop must show the cursor the last frame hid"
        );
    }
    /// The live frame holds the phase, the bar, the count and the newest settled lines.
    #[test]
    fn the_live_frame_shows_the_phase_the_bar_and_the_newest_lines() {
        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let notes: Vec<String> = (4..12)
            .map(|i| format!("mirror{i}.example verified"))
            .collect();
        terminal
            .draw(|f| {
                live_frame(
                    f,
                    &LiveView {
                        palette: Palette::off(),
                        spin: None,
                        stage: "probing mirrors",
                        done: 3,
                        total: 9,
                        notes: &notes,
                        elapsed: 4,
                    },
                )
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(
            text.contains("probing mirrors"),
            "the phase is named: {text}"
        );
        assert!(text.contains("3/9"), "the count is on the footer: {text}");
        assert!(
            text.contains("mirror11.example"),
            "the newest lines are kept: {text}"
        );
        assert!(text.contains('█'), "the bar is filled: {text}");
    }
    /// The palette has all four paths for every token, and a run with no colour paints nothing:
    /// the Afterglow table is the contract, and a token that lost one path would render differently
    /// on a terminal nobody tested (DESIGN.md, colour; docs/spec/tui.md, TUI-12).
    #[test]
    fn the_palette_has_all_four_paths_for_every_token() {
        for token in Token::ALL {
            let exact = token.colour(Depth::True).expect("truecolor");
            let cube = token.colour(Depth::Ansi256).expect("256");
            let sixteen = token.colour(Depth::Ansi16).expect("16");
            assert!(
                matches!(exact, ratatui::style::Color::Rgb(..)),
                "{token:?} exact"
            );
            assert!(
                matches!(cube, ratatui::style::Color::Indexed(_)),
                "{token:?} cube"
            );
            assert!(
                !matches!(
                    sixteen,
                    ratatui::style::Color::Rgb(..) | ratatui::style::Color::Indexed(_)
                ),
                "{token:?} must fall back to a named ANSI colour"
            );
            assert!(
                token.colour(Depth::Mono).is_none(),
                "{token:?} paints nothing in mono"
            );
        }
        // Two roles must stay apart on every path, not only the one where they cannot collide: a
        // divider and a cursor fill that read the same in sixteen colours is one role too many.
        for depth in [Depth::True, Depth::Ansi256, Depth::Ansi16] {
            let mut seen: Vec<ratatui::style::Color> = Vec::new();
            for token in Token::ALL {
                let colour = token.colour(depth).expect("a colour");
                assert!(
                    !seen.contains(&colour),
                    "{token:?} repeats another token colour at {depth:?}: {colour:?}"
                );
                seen.push(colour);
            }
        }
    }

    /// The detection is a pure rule, so both branches are asserted without a terminal.
    #[test]
    fn the_depth_follows_the_terminal_and_the_flag() {
        assert_eq!(
            Depth::for_term(Some("truecolor"), Some("xterm-256color"), true),
            Depth::True
        );
        assert_eq!(Depth::for_term(Some("24bit"), None, true), Depth::True);
        assert_eq!(
            Depth::for_term(None, Some("xterm-256color"), true),
            Depth::Ansi256
        );
        assert_eq!(Depth::for_term(None, Some("xterm"), true), Depth::Ansi16);
        assert_eq!(
            Depth::for_term(Some("truecolor"), Some("xterm"), false),
            Depth::Mono
        );
    }

    /// The wordmark is five rows, and every row is the same width: a mask table that lost a letter
    /// would shift the rest of the row, so the width is the check.
    #[test]
    fn the_wordmark_is_five_rows_of_equal_width() {
        let rows = wordmark_lines(Palette::off());
        assert_eq!(rows.len(), 5);
        let width: usize = rows[0]
            .spans
            .iter()
            .map(|span| span.content.chars().count())
            .sum();
        assert!(
            width > 40,
            "the wordmark is wider than the identity: {width}"
        );
        for row in &rows {
            let cells: usize = row
                .spans
                .iter()
                .map(|span| span.content.chars().count())
                .sum();
            assert_eq!(cells, width, "a wordmark row is a different width");
        }
        // Five by five, every letter: a mask row of four or six cells would shift the wordmark.
        for (glyph, rows) in WORDMARK {
            for row in rows {
                assert_eq!(
                    row.chars().count(),
                    5,
                    "{glyph} has a mask row that is not five cells"
                );
            }
        }
        assert!(
            letter('Z').is_none(),
            "a letter with no mask is not invented"
        );
    }

    /// The frame says on every screen whether this run may write, because that is what `Enter` can do
    /// (docs/spec/tui.md, TUI-10).
    #[test]
    fn the_frame_says_whether_this_run_can_write() {
        let (entries, facts, rejected) = fixture();
        for (root, expected) in [(true, "ROOT / CAN WRITE"), (false, "NON-ROOT / READ ONLY")] {
            let model = Model {
                entries: &entries,
                facts: &facts,
                rejected: &rejected,
                root,
            };
            let state = State::new(&model);
            let text = render_at(&model, &state, 120, 40);
            assert!(text.contains(expected), "root={root}: {text}");
        }
    }

    /// A terminal too short for the wordmark keeps the mirrors: the branding collapses to one identity
    /// line rather than the table losing rows (DESIGN.md, geometry).
    #[test]
    fn a_short_terminal_collapses_the_branding() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let short = render_at(&model, &state, 80, 24);
        let tall = render_at(&model, &state, 120, 40);
        assert!(
            tall.contains('\u{2588}'),
            "the wordmark is drawn where there is room"
        );
        assert!(
            !short.contains('\u{2588}'),
            "a short terminal drops the wordmark"
        );
        assert!(
            short.contains("mirror.example"),
            "and keeps the table: {short}"
        );
    }
    /// The speed bar is a picture of the number beside it, ten cells against the fastest ranked mirror, and
    /// empty when either speed is unknown: it is never a ranking score (DESIGN.md, the table).
    #[test]
    fn the_speed_bar_is_proportional_and_never_a_score() {
        assert_eq!(speed_bar(112_700_000, 112_700_000), "██████████");
        assert_eq!(speed_bar(0, 100), "");
        assert_eq!(speed_bar(50, 0), "");
        let half = speed_bar(50, 100);
        assert_eq!(half.chars().filter(|cell| *cell == '█').count(), 5);
        assert_eq!(speed_bar(200, 100), "██████████");
    }
    /// At a hundred columns the table shows every column, and the bar is ten cells beside its number:
    /// the first version gave the column nineteen cells for a twenty-cell cell and clipped the bar.
    #[test]
    fn the_wide_table_shows_every_column_and_a_ten_cell_bar() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        // 154 leaves the table 107 columns beside the 47-column inspector: the wide columns fit.
        let text = render_at(&model, &state, 154, 40);
        for header in ["CC", "LINK", "AS", "VERIFIED", "HOST", "LATENCY"] {
            assert!(text.contains(header), "{header} is missing at 154: {text}");
        }
        let bar = "██████████";
        assert!(text.contains(bar), "the bar is not ten cells: {text}");
        // 120 leaves the table 73, below the hundred the wide set needs: the compact set must be drawn,
        // and it must fit (review of #180).
        let narrow = render_at(&model, &state, 120, 40);
        assert!(narrow.contains("HOST"), "{narrow}");
        assert!(
            !narrow.contains("LINK"),
            "the wide set does not fit 73 columns: {narrow}"
        );
        assert!(narrow.contains("12.4 MB/s"), "the speed survives: {narrow}");
    }
    /// The whole frame at 80x24, pinned: a layout change that no assertion names still shows up
    /// here as a diff (docs/spec/testing.md, D14).
    #[test]
    fn the_table_frame_is_pinned() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = frame_text(80, 24, &Screen::Table, &model, &state);
        assert_eq!(
            text,
            include_str!("../tests/fixtures/tui/table-80x24.txt"),
            "the frame at 80x24 changed; if that is intended, update the fixture"
        );
    }

    /// At 80x24 the panel has room for every fact TUI-3 mandates, and the selection is the last of
    /// them: a marker drawn as a content row used to push the last three off the bottom here, and the
    /// fixture above was edited to accept it (review of #180, TUI-1).
    #[test]
    fn the_narrow_panel_hides_no_mandated_fact() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render_at(&model, &state, 80, 24);
        let lines: Vec<&str> = text.lines().collect();
        let close = lines
            .iter()
            .rposition(|line| line.starts_with('└'))
            .expect("the panel has a bottom border");
        let last = lines[close - 1];
        assert!(
            last.starts_with("│selected:"),
            "the panel's last line is not the selection, so a fact was cut: {last}"
        );
        for fact in [
            "redirects to mirror.example.net",
            "status: accepted",
            "selected: primary mirror.example",
        ] {
            assert!(text.contains(fact), "{fact} is not on the screen: {text}");
        }
    }

    /// The panel is given the rows its facts need, and the table keeps every row it had: at 80x24 that
    /// is three mirrors, the refused one among them, because the failure mode this rule can cause is a
    /// mirror that disappears instead of a fact (review of #180, TUI-1 and TUI-4).
    #[test]
    fn the_table_keeps_its_three_rows_at_80x24() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render_at(&model, &state, 80, 24);
        for row in ["mirror.example", "slow.example ?", "gone.example"] {
            assert!(text.contains(row), "{row} fell out of the table: {text}");
        }
    }

    /// The pocket marker is the panel's title, not one of its facts: a title costs no content row, and
    /// the marker has to say which pocket is shown without displacing what the panel is for
    /// (review of #180, TUI-1).
    #[test]
    fn the_pocket_marker_is_the_panel_title_and_not_a_fact() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let updates = render_at(&model, &state, 92, 26);
        let title = updates
            .lines()
            .find(|line| line.contains("Detail"))
            .expect("the panel has a title");
        assert!(
            title.contains("[ -updates ]") && title.contains("-security"),
            "the marker is not in the title: {title}"
        );
        assert!(
            !updates
                .lines()
                .any(|line| line.starts_with('│') && line.contains("[ -updates ]")),
            "the marker is still a content row: {updates}"
        );
        state.pocket = Pocket::Security;
        let security = render_at(&model, &state, 92, 26);
        let title = security
            .lines()
            .find(|line| line.contains("Detail"))
            .expect("the panel has a title");
        assert!(
            title.contains("[ -security ]"),
            "the title does not follow the pocket: {title}"
        );
    }

    /// The signature line is scoped to the pocket above it: the panel holds the `-updates` proof that
    /// decided the ranking, and the `-security` pocket must not borrow it (security pass on #180).
    /// It also names the subject rather than repeating the `-security` value above it (review of #180).
    #[test]
    fn the_signature_line_is_scoped_to_the_pocket() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let updates = render(&model, &state);
        assert!(
            updates.contains("signature: verified  (InRelease -updates)"),
            "{updates}"
        );
        state.pocket = Pocket::Security;
        let security = render(&model, &state);
        assert!(
            security.contains("signature: not measured for -security"),
            "{security}"
        );
        assert!(
            !security.contains("signature: verified"),
            "the updates proof must not appear in the security pocket: {security}"
        );
    }
    /// The pocket is what the inspector shows, and the arrows switch it without touching the selection:
    /// `-updates` decides the ranking and `-security` is reported beside it (TUI-3).
    #[test]
    fn the_arrows_switch_the_pocket_and_nothing_else() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let checked_before = state.checked.clone();
        let cursor_before = state.cursor;
        assert_eq!(state.pocket, Pocket::Updates);
        let text = render(&model, &state);
        assert!(text.contains("[ -updates ]"), "{text}");
        let mut driver = fake(false);
        let moved = route(
            &Screen::Table,
            KeyCode::Right,
            false,
            &model,
            &mut state,
            &mut driver,
        );
        assert!(matches!(moved, Route::Stay(Screen::Table)));
        assert_eq!(state.pocket, Pocket::Security);
        assert_eq!(state.checked, checked_before, "the arrows never check");
        assert_eq!(
            state.cursor, cursor_before,
            "the arrows never move the cursor"
        );
        let text = render(&model, &state);
        assert!(text.contains("[ -security ]"), "{text}");
        route(
            &Screen::Table,
            KeyCode::Left,
            false,
            &model,
            &mut state,
            &mut driver,
        );
        assert_eq!(state.pocket, Pocket::Updates);
    }
}
