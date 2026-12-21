//! The TUI: one frame of the ranked table, a footer of keys, and `q` or `Esc` to leave.
//!
//! Nothing here writes, and nothing here decides what the bytes are: the entries are what the pipeline
//! already ranked, and the write is reached only through `Driver::commit()`, which takes no arguments.
//! The plan is built and validated before the dialog prints it, and it is the plan the default run
//! builds (docs/spec/tui.md, TUI-10; ADR-0014).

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
use ratatui::widgets::{Block, Cell, Padding, Paragraph, Row, Table, TableState};
use ratatui::{Frame, Terminal};

use crate::DetailFacts;
use crate::PhaseLine;
use crate::Role;
use crate::escape;
use crate::fresh;

/// One mirror as the TUI shows it: a copy of what ranking produced, not a second source of truth.
pub struct Entry {
    /// The mirror's own URL: what a check names, and what the row a plan passes to the writer is
    /// resolved from. It survives a re-probe that reorders the table; a display string does not,
    /// because `control_free` is not injective (docs/spec/tui.md, TUI-15; ADR-0016).
    pub url: String,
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
    "", "#", "HOST", "CC", "LINK", "LATENCY", "MB/s", "BEHIND", "AS", "VERIFIED", "",
];
/// The same columns without the country, the scheme and the AS: what a terminal under a hundred columns
/// can hold and still show the host, the numbers and the verdict (DESIGN.md, the table).
const COMPACT_HEADERS: [&str; 8] = ["", "#", "HOST", "LATENCY", "MB/s", "BEHIND", "VERIFIED", ""];
/// The keys the frame offers, per focused section: [`key_bar_text`] builds them and the footer names
/// nothing else (docs/spec/tui.md, TUI-1 and TUI-6).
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

/// A re-probe's answer, owned by the run because it outlives the call that produced it: the table,
/// the ranking and the panel are rebuilt from it before any key acts on them (TUI-15).
pub struct Reprobed {
    pub entries: Vec<Entry>,
    pub facts: Vec<DetailFacts>,
    pub rejected: Vec<RejectedRow>,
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
    /// what the confirmation's `y` can do and the user must not have to remember it
    /// (docs/spec/tui.md, TUI-9 and TUI-10).
    pub root: bool,
}

/// What the frame's chrome says about the run beside the ranking: the identity header's fields and
/// the footer's file count. Every string is escaped where the run composed it, so the renderer only
/// draws it (DESIGN.md, geometry).
pub struct RunInfo {
    pub list_source: String,
    pub distro: String,
    pub release: String,
    pub lts: bool,
    pub codename: String,
    pub arch: String,
    pub country: Option<String>,
    pub files: Option<usize>,
}

impl Model<'_> {
    /// Accepted mirrors first, in rank order, then the refused ones.
    fn len(&self) -> usize {
        self.entries.len() + self.rejected.len()
    }

    /// The identity of the mirror at `row`, or `None` when that row is not a ranked mirror.
    fn id_of(&self, row: usize) -> Option<MirrorId> {
        let entry = self.entries.get(row)?;
        let nth = self.entries[..row]
            .iter()
            .filter(|other| other.url == entry.url)
            .count();
        Some(MirrorId {
            url: entry.url.clone(),
            nth,
        })
    }

    /// The row this model gives that identity, or `None` when it no longer ranks that mirror.
    fn row_of(&self, id: &MirrorId) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.url == id.url)
            .nth(id.nth)
            .map(|(row, _)| row)
    }
}

/// What one check names: the mirror's own identity, never its row in the table.
///
/// The URL is the identity TUI-15 and ADR-0016 name — the host and the archive path — so a check
/// follows its mirror through a re-probe instead of staying on an index another mirror can inherit.
/// `nth` is the tiebreak for the degenerate case of two ranked rows carrying the same URL: the run
/// dedupes candidates by URL and never produces it, but a screen that assumed it away could tick one
/// row and prepare another, so neither can move onto the other's check.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct MirrorId {
    url: String,
    nth: usize,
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
    /// Probe the run's own candidate set again with the same probe, drawing the work on `work`, and
    /// hand back what the screen rebuilds from. `None` when the run has nothing left to probe, which
    /// leaves the table as it was (docs/spec/tui.md, TUI-15).
    fn reprobe(&mut self, work: &mut dyn Reporter) -> Option<Reprobed>;
}

/// The progress of a re-probe, drawn by the screen that owns the terminal: the same phases and the
/// same counts the first probe reported, because it is the same run doing the same work
/// (docs/spec/tui.md, TUI-13 and TUI-15).
pub trait Reporter {
    /// Rewrite the live line in place.
    fn rewrite(&mut self, line: &PhaseLine);
    /// Erase the live line before a line that needs one of its own.
    fn clear(&mut self);
    /// Write the line that ends the progress and stays.
    fn settle(&mut self, line: &PhaseLine);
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
    /// The key map TUI-6 states, and nothing the map does not name (TUI-6).
    Help,
    /// Extra steps appear only when one is needed (docs/spec/tui.md, TUI-8).
    Warnings {
        lines: Vec<String>,
        warnings: Vec<String>,
    },
    Confirm {
        lines: Vec<String>,
    },
    /// A quit that would drop a changed selection asks first (docs/spec/tui.md, TUI-6).
    Quit {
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
/// The dialog's focused button: the one `Enter` activates, marked with `▸` (docs/spec/tui.md,
/// TUI-9 and TUI-16). A two-button dialog draws `[ OK ]` and `[ Cancel ]`; a single-button one draws
/// `[ Close ]` for [`DialogButton::Ok`], because its action button is the one focused when it opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DialogButton {
    #[default]
    Ok,
    Cancel,
}

/// The button row a dialog draws: a decision with `[ OK ]` and `[ Cancel ]`, one of them focused, or
/// the single `[ Close ]` of a dialog with one way to leave (docs/spec/tui.md, TUI-9).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Buttons {
    Decision(DialogButton),
    Close,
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

/// Which section the keys act on. `Tab` and `Shift+Tab` cycle it, the focused section's title carries
/// the mark, and the footer names its keys (docs/spec/tui.md, TUI-6 and TUI-12).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Focus {
    #[default]
    Table,
    Detail,
    /// The action strip: the two things a key can still do here, `Enter review` and `Esc quit`.
    Buttons,
}

impl Focus {
    /// The next section, or the previous one for `Shift+Tab`.
    fn cycle(self, back: bool) -> Self {
        const ORDER: [Focus; 3] = [Focus::Table, Focus::Detail, Focus::Buttons];
        let at = ORDER.iter().position(|focus| *focus == self).unwrap_or(0);
        let step = if back {
            (at + ORDER.len() - 1) % ORDER.len()
        } else {
            (at + 1) % ORDER.len()
        };
        ORDER[step]
    }
}

/// A plan the terminal could not draw whole: the rows it needs. The rows the terminal has are read
/// where the frame is drawn, so growing the terminal re-lays the notice out with no state to keep in
/// step (docs/spec/tui.md, TUI-14).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TooSmall {
    pub needs: u16,
}

pub struct State {
    pub cursor: Option<usize>,
    /// The pocket the inspector shows; `Left` and `Right` switch it and nothing else moves.
    pub pocket: Pocket,
    /// The section the keys act on (docs/spec/tui.md, TUI-6).
    pub focus: Focus,
    /// The checked mirrors by **identity**, never by row: a re-probe rebuilds the table, and an index
    /// from before it would tick one mirror and prepare another (docs/spec/tui.md, TUI-15;
    /// ADR-0016). The identity is the mirror's URL, so a check follows its mirror.
    pub checked: BTreeSet<MirrorId>,
    /// The plan that was too tall to open, while it is still too tall (TUI-14).
    pub too_small: Option<TooSmall>,
    /// The button a dialog has focused: its action button whenever a dialog opens, reset on every
    /// entry into a dialog and on every close (docs/spec/tui.md, TUI-9).
    pub dialog_button: DialogButton,
}

impl State {
    /// The first row, with the recommended mirror checked: TUI-4's default.
    fn new(model: &Model<'_>) -> Self {
        let cursor = if model.len() == 0 { None } else { Some(0) };
        let mut checked = BTreeSet::new();
        if let Some(first) = model.entries.first()
            && first.recommended
            && let Some(id) = model.id_of(0)
        {
            checked.insert(id);
        }
        Self {
            cursor,
            pocket: Pocket::Updates,
            focus: Focus::Table,
            checked,
            too_small: None,
            dialog_button: DialogButton::Ok,
        }
    }

    /// The row under the cursor when it is an accepted mirror, `None` on a refused one.
    fn accepted(&self, model: &Model<'_>) -> Option<usize> {
        self.cursor.filter(|row| *row < model.entries.len())
    }

    fn is_checked(&self, model: &Model<'_>, row: usize) -> bool {
        model
            .id_of(row)
            .is_some_and(|id| self.checked.contains(&id))
    }

    /// `Space` on a refused row changes nothing: TUI-4 says such a row is not checkable.
    fn toggle(&mut self, model: &Model<'_>) {
        let Some(row) = self.accepted(model) else {
            return;
        };
        let Some(id) = model.id_of(row) else {
            return;
        };
        if !self.checked.remove(&id) {
            self.checked.insert(id);
        }
    }

    /// Whether the checked set differs from the one this model starts with: TUI-6 asks before a quit
    /// that would drop a selection the user made, and an untouched table leaves at once.
    fn selection_changed(&self, model: &Model<'_>) -> bool {
        self.checked != State::new(model).checked
    }

    /// Take the model a re-probe built. The cursor goes back to the first row, because the ranking it
    /// pointed into is gone; a check survives only where the new result still ranks that mirror, and
    /// nothing else inherits it (docs/spec/tui.md, TUI-15; ADR-0016).
    fn rebuild(&mut self, next: &Model<'_>) {
        self.cursor = if next.len() == 0 { None } else { Some(0) };
        self.checked.retain(|id| next.row_of(id).is_some());
        self.too_small = None;
        self.dialog_button = DialogButton::Ok;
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
    format!("{}{question}{badge}", visible(&entry.host))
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
                    palette.body().patch(palette.bold())
                } else {
                    Style::new()
                }),
                Cell::from(format!("{:02}", index + 1)),
                Cell::from(host_cell(entry)),
            ];
            if bars {
                // Only a terminal this wide can hold the Afterglow table: the country, the scheme and the
                // AS move into the inspector before the host or the numbers give up a cell.
                cells.push(Cell::from(visible(&entry.country)));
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
            Cell::from(visible(&rejected.host)).style(palette.bad().patch(palette.dim())),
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
        cells.push(Cell::from(visible(&rejected.kind)).style(palette.bad()));
        cells.push(Cell::from(visible(&rejected.why)).style(palette.bad()));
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
    /// The phase line the run handed over last: its role and frame as handed, the text escaped
    /// where this screen took it (`docs/spec/tui.md`, TUI-13).
    line: PhaseLine,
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
            line: PhaseLine::named("starting…"),
            notes: Vec::new(),
            started: std::time::Instant::now(),
        })
    }

    fn draw(&mut self) -> io::Result<()> {
        let (stage, done, total) = split_stage(&self.line.text);
        let elapsed = self.started.elapsed().as_secs();
        let palette = self.palette;
        // The frame is the run's own cell, painted from this screen's palette: no glyph and no
        // escape of the run's is read back out of the text (docs/spec/tui.md, TUI-13).
        let spin = self.line.frame;
        let role = self.line.role;
        // The frame borrows the notes: a clone per frame would copy the whole list the user is
        // whole list the user is already looking at.
        let notes = &self.notes;
        self.terminal.draw(|f| {
            live_frame(
                f,
                &LiveView {
                    palette,
                    spin,
                    role,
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

/// The screen a re-probe draws its work on: the same frame the first probe drew, handed the same
/// phase lines, so `r` reports exactly the work the run reports when it starts
/// (docs/spec/tui.md, TUI-13 and TUI-15). It draws on the terminal the input loop owns, on the
/// calling thread, because a second thread must never touch that terminal.
pub struct Working<'a> {
    terminal: &'a mut Terminal<CrosstermBackend<Stdout>>,
    palette: Palette,
    /// The phase line the run handed over last, in the same shape the first probe's screen holds.
    line: PhaseLine,
    notes: Vec<String>,
    started: std::time::Instant,
}

impl<'a> Working<'a> {
    /// Take the terminal for the length of one re-probe, and put the working frame up before the
    /// first candidate is asked for anything.
    fn start(terminal: &'a mut Terminal<CrosstermBackend<Stdout>>, palette: Palette) -> Self {
        let mut work = Self {
            terminal,
            palette,
            line: PhaseLine::named("re-probing\u{2026}"),
            notes: Vec::new(),
            started: std::time::Instant::now(),
        };
        let _ = work.draw();
        work
    }

    fn draw(&mut self) -> io::Result<()> {
        let (stage, done, total) = split_stage(&self.line.text);
        let elapsed = self.started.elapsed().as_secs();
        let palette = self.palette;
        let spin = self.line.frame;
        let role = self.line.role;
        let notes = &self.notes;
        self.terminal.draw(|f| {
            live_frame(
                f,
                &LiveView {
                    palette,
                    spin,
                    role,
                    stage: &stage,
                    done,
                    total,
                    notes: notes.as_slice(),
                    elapsed,
                },
            );
        })?;
        self.terminal.show_cursor()?;
        Ok(())
    }
}

impl Reporter for Working<'_> {
    /// The same escaping boundary the live screen holds: every line was composed from a mirror's own
    /// answer, and this screen only draws it (decision 0008).
    fn rewrite(&mut self, line: &PhaseLine) {
        self.line = escaped(line);
        let _ = self.draw();
    }

    fn clear(&mut self) {
        let _ = self.draw();
    }

    fn settle(&mut self, line: &PhaseLine) {
        self.notes.push(escape::control_free(&line.text));
        if self.notes.len() > 8 {
            self.notes.remove(0);
        }
        let _ = self.draw();
    }
}

impl super::Sink for Live {
    /// The escaping boundary for this screen: every line it holds was composed somewhere else
    /// (a mirror host, a refusal reason), and the screen only draws it, so it is escaped here
    /// rather than trusting the caller (decision 0008; security pass on #170).
    fn rewrite(&mut self, line: &PhaseLine) {
        self.line = escaped(line);
        let _ = self.draw();
    }

    fn clear(&mut self) {
        let _ = self.draw();
    }

    fn settle(&mut self, line: &PhaseLine) {
        self.notes.push(escape::control_free(&line.text));
        if self.notes.len() > 8 {
            self.notes.remove(0);
        }
        let _ = self.draw();
    }
}

/// The escaping boundary for the two drawn screens, as one function so both hold it: only the phase
/// text was composed from a mirror's own answer, so only the text is escaped. The role and the frame
/// are the run's own and are kept exactly as handed, and neither is ever spelled into the text
/// (decision 0008; docs/spec/tui.md, TUI-13).
fn escaped(line: &PhaseLine) -> PhaseLine {
    PhaseLine {
        role: line.role,
        frame: line.frame,
        text: escape::control_free(&line.text),
    }
}

/// A phase line as its parts: the text with the trailing count removed, and the count when the text
/// carries one. `probing 40 mirrors… 12/40` becomes (`probing 40 mirrors…`, 12, 40). A line with no
/// count is a phase with no end in sight, and the bar is an empty track: nothing on this screen moves
/// on its own (docs/spec/tui.md, TUI-13). The frame is not read here: the run hands it over in its
/// own field, so no glyph at the front of a line has to be recognised as one.
fn split_stage(line: &str) -> (String, usize, usize) {
    let mut text = line.trim();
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
    /// The spinner frame the run handed over, when the line carried one: the screen turns it, so
    /// the animation is the run's and stops when the run stops (TUI-13).
    spin: Option<char>,
    /// Which of this screen's palette roles the frame cell is painted from: the run hands over a
    /// role, never bytes it painted, so the accent is this screen's own (TUI-13).
    role: Role,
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
        role,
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
    // The frame cell is painted from this screen's own palette for the role the run handed over,
    // and the phase text beside it is plain: no byte of the run's own colour reaches the cells
    // (docs/spec/tui.md, TUI-13; DESIGN.md, colour roles).
    let cell = match role {
        Role::Accent => palette.accent(),
        Role::Plain => Style::new(),
    };
    let phase = Line::from(vec![
        // The run's own frame while a phase is in motion, and a static mark when the line carries
        // none: the screen turns it only as long as the run hands new frames over, so nothing here
        // moves on a timer (DESIGN.md, motion rule; docs/spec/tui.md, TUI-13).
        Span::styled(
            spin.map_or(String::from("▸"), |frame| frame.to_string()),
            cell,
        ),
        Span::raw(" "),
        Span::styled(stage.to_string(), Style::new().add_modifier(Modifier::BOLD)),
    ]);
    f.render_widget(ratatui::widgets::Paragraph::new(phase), areas[1]);
    let mut body: Vec<Line> = vec![Line::from(Span::styled(bar, palette.purple()))];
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
    Purple,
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
        Token::Purple,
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
            Token::Orange => ((0xE9, 0x54, 0x20), 166, Color::Red),
            Token::Mint => ((0x54, 0xFF, 0xBF), 86, Color::Green),
            Token::Purple => ((0xC8, 0x8A, 0xF0), 177, Color::Magenta),
            Token::CursorFill => ((0x77, 0x21, 0x6F), 89, Color::Blue),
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

    fn purple(&self) -> Style {
        self.paint(Token::Purple)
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
                palette.paint(Token::Purple)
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
    info: &RunInfo,
    palette: Palette,
) {
    if matches!(screen, Screen::Table) {
        draw_frame(frame, model, state, info, palette);
        return;
    }
    // Every dialog is a centred box over the table frame, never a screen of its own, and the frame
    // behind it is dimmed with the modifier alone, so the dim adds no token and no colour and a
    // terminal with no colour gets none at all (docs/spec/tui.md, TUI-16).
    draw_frame(frame, model, state, info, palette);
    let area = frame.area();
    frame.buffer_mut().set_style(area, palette.dim());
    match screen {
        Screen::Table => {}
        Screen::Help => draw_dialog(
            frame,
            " Help ",
            &help_lines(),
            HELP_KEYS,
            Tone::Plain,
            Buttons::Close,
            Wrap::KeyMap,
            palette,
        ),
        // The warning screen's `Enter` is gated by the same fit rule the table's is, so its footer
        // names the two numbers rather than a key that does nothing there (docs/spec/tui.md, TUI-14).
        // The too-small footer replaces its bar whichever button is focused (TUI-9).
        Screen::Warnings { lines, warnings } => {
            let area = frame.area();
            let footer = if plan_fits(lines, area) {
                warnings_keys(state.dialog_button).to_string()
            } else {
                too_small_footer(plan_rows(lines, area.width), area.height)
            };
            draw_dialog(
                frame,
                " Before you confirm ",
                warnings,
                &footer,
                Tone::Warn,
                Buttons::Decision(state.dialog_button),
                Wrap::Flush,
                palette,
            )
        }
        Screen::Confirm { lines } => {
            // A confirmation is a decision screen, so it opens only where it can be read whole; the
            // key footer says the two numbers instead of offering a key that does nothing
            // (docs/spec/tui.md, TUI-14; ADR-0016). The too-small footer wins whichever button is
            // focused (TUI-9).
            let area = frame.area();
            let footer = if plan_fits(lines, area) {
                confirm_keys(model.root, state.dialog_button).to_string()
            } else {
                too_small_footer(plan_rows(lines, area.width), area.height)
            };
            draw_dialog(
                frame,
                " Apply changes? ",
                lines,
                &footer,
                Tone::Plan,
                Buttons::Decision(state.dialog_button),
                Wrap::Flush,
                palette,
            )
        }
        Screen::Quit { lines } => draw_dialog(
            frame,
            " Quit? ",
            lines,
            quit_keys(state.dialog_button),
            Tone::Plain,
            Buttons::Decision(state.dialog_button),
            Wrap::Flush,
            palette,
        ),
        Screen::Result { lines, .. } => draw_dialog(
            frame,
            " Result ",
            lines,
            RESULT_KEYS,
            Tone::Plan,
            Buttons::Close,
            Wrap::Flush,
            palette,
        ),
    }
}

/// What a dialog's lines mean, which is what decides their colour: a warning is yellow, a plan's
/// added and removed lines are green and red, and anything else is plain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Warn,
    Plan,
    /// A screen that states facts and decides nothing, such as the key map and the quit question.
    Plain,
}

/// The confirmation's footer: the focused button's action, and `Esc`. With `[ OK ]` focused as root
/// it names `Enter write`, as a non-root run the one key that prints the `sudo` line; with
/// `[ Cancel ]` focused it names `Enter cancel`. It names no write in a non-root run, and no `y`
/// anywhere: `y` does nothing on any screen (docs/spec/tui.md, TUI-6, TUI-9 and TUI-10).
fn confirm_keys(root: bool, button: DialogButton) -> &'static str {
    match button {
        DialogButton::Cancel => CANCEL_KEYS,
        DialogButton::Ok if root => "←→/Tab focus · Enter write · Esc back",
        DialogButton::Ok => "←→/Tab focus · Enter print sudo line · Esc back",
    }
}

/// The one footer of a two-button dialog whose `[ Cancel ]` is focused: `Enter` closes it without
/// doing its action, whichever dialog it is (docs/spec/tui.md, TUI-9).
const CANCEL_KEYS: &str = "←→/Tab focus · Enter cancel · Esc back";

/// The warnings dialog's footer: `Enter continue` with `[ OK ]` focused (docs/spec/tui.md, TUI-9).
fn warnings_keys(button: DialogButton) -> &'static str {
    match button {
        DialogButton::Cancel => CANCEL_KEYS,
        DialogButton::Ok => "←→/Tab focus · Enter continue · Esc back",
    }
}

/// The quit question's footer: `Enter quit` with `[ OK ]` focused (docs/spec/tui.md, TUI-9).
fn quit_keys(button: DialogButton) -> &'static str {
    match button {
        DialogButton::Cancel => CANCEL_KEYS,
        DialogButton::Ok => "←→/Tab focus · Enter quit · Esc back",
    }
}

/// The dialog footers of the dialogs with one button: every key it has, and nothing else
/// (docs/spec/tui.md, TUI-9).
const RESULT_KEYS: &str = "Enter close · Esc/q quit · Ctrl-C quit";
const HELP_KEYS: &str = "Enter close · Esc/? close · Ctrl-C quit";

/// The key map TUI-6 states, and nothing the map does not name: the help changes nothing — no
/// cursor, no check, no plan — and Insert and Delete are shown where the map puts them, with the
/// milestone that brings them (docs/spec/tui.md, TUI-6).
fn help_lines() -> Vec<String> {
    [
        "Up / Down        move in the focused section",
        "Left / Right     switch pocket, or move between dialog buttons",
        "Tab / Shift+Tab  focus sections, or dialog buttons",
        "Space            check the mirror under the cursor",
        "Enter            activate the focused button; open the plan",
        "Esc              close a dialog, or quit (asks after a change)",
        "r                re-probe the same candidates",
        "?                this help",
        "Insert           add a mirror URL (last milestone)",
        "Delete           remove the highlighted entry (last milestone)",
        "Ctrl-C           restore the terminal and leave",
    ]
    .iter()
    .map(|line| (*line).to_string())
    .collect()
}

/// The quit question: what would be lost, and nothing else. A quit writes nothing whatever the
/// answer, so the question is about the selection and not about a file (docs/spec/tui.md, TUI-6).
fn quit_lines(model: &Model<'_>, state: &State) -> Vec<String> {
    let (primary, alternatives) = primary_and_alternatives(model, state);
    let checked = match primary.and_then(|row| model.entries.get(row)) {
        Some(entry) => format!(
            "checked: {} and {} alternative{}",
            host_cell(entry),
            alternatives.len(),
            if alternatives.len() == 1 { "" } else { "s" }
        ),
        None => String::from("checked: none"),
    };
    vec![
        String::from("the selection changed; nothing has been written"),
        checked,
        String::from("OK quits, Cancel keeps the selection"),
    ]
}

/// The footer a confirmation carries when the terminal cannot draw it whole: the two numbers and the
/// one key that still works (docs/spec/tui.md, TUI-14).
fn too_small_footer(needs: u16, has: u16) -> String {
    format!("too small: needs {needs} rows, has {has} · Esc back")
}

/// One dialog line as the rows it takes: broken at a space where there is one, and mid-word only
/// when a single word is wider than the row, so no decision screen ever ends a line in an ellipsis.
/// The measure and the drawing both go through this function, so the rows counted are the rows drawn
/// (docs/spec/tui.md, TUI-14).
fn wrapped(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut rest = text.to_string();
    while rest.chars().count() > width {
        let head: String = rest.chars().take(width).collect();
        // A byte offset in `head` is one in `rest`: `head` is a character prefix of it.
        let split = match head.rfind(' ') {
            Some(space) if space > 0 => space,
            _ => head.len(),
        };
        out.push(rest[..split].to_string());
        rest = rest[split..].trim_start_matches(' ').to_string();
    }
    out.push(rest);
    out
}

/// The key map's label column: every label field is seventeen cells wide.
const KEYMAP_LABEL_COL: usize = 17;

/// A key-map row as the rows it takes: continuation rows start under the row's body column, and a
/// content width too narrow to hold the label column plus one body cell wraps flush like prose
/// (docs/spec/tui.md, TUI-16).
fn wrapped_keymap(text: &str, width: usize) -> Vec<String> {
    if width <= KEYMAP_LABEL_COL {
        return wrapped(text, width);
    }
    let hanging = " ".repeat(KEYMAP_LABEL_COL);
    let mut out = Vec::new();
    let mut rest = text.to_string();
    let mut first = true;
    loop {
        let limit = if first {
            width
        } else {
            width - KEYMAP_LABEL_COL
        };
        if rest.chars().count() <= limit {
            if first {
                out.push(rest);
            } else {
                out.push(format!("{hanging}{rest}"));
            }
            break;
        }
        let head: String = rest.chars().take(limit).collect();
        let split = match head.rfind(' ') {
            Some(space) if space > 0 => space,
            _ => head.len(),
        };
        let row = &rest[..split];
        if first {
            out.push(row.to_string());
        } else {
            out.push(format!("{hanging}{row}"));
        }
        first = false;
        rest = rest[split..].trim_start_matches(' ').to_string();
    }
    out
}

/// How a dialog wraps its rows: flush at the content's left edge, or the key map's hanging column
/// (docs/spec/tui.md, TUI-16).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrap {
    Flush,
    KeyMap,
}

/// The width of a dialog box: seventy percent of the frame rounded down, at least sixty cells and at
/// most the frame's width less two, so the frame stays visible on either side of it
/// (docs/spec/tui.md, TUI-16).
fn box_width(width: u16) -> u16 {
    let seventy = (u32::from(width) * 70 / 100) as u16;
    60.max(seventy).min(width.saturating_sub(2))
}

/// The content column of a dialog box: the box's width less its two border cells and the two cells
/// of inner padding on each side, so every content row, the button row and the footer share it
/// (docs/spec/tui.md, TUI-16).
fn box_content(width: u16) -> u16 {
    box_width(width).saturating_sub(6)
}

/// How many rows a dialog needs for these lines at this width: every plan line wrapped to the box's
/// content column as the box draws it, the box's two border rows, the one blank spacer row, the one
/// button row and the one row of its key footer (docs/spec/tui.md, TUI-14 and TUI-16).
pub(crate) fn plan_rows(lines: &[String], width: u16) -> u16 {
    let content = usize::from(box_content(width)).max(1);
    let body: usize = lines
        .iter()
        .map(|line| wrapped(&visible(line), content).len())
        .sum();
    u16::try_from(body.saturating_add(5)).unwrap_or(u16::MAX)
}

/// Whether the terminal can draw every line of this plan, wrapped, with the dialog's frame, spacer,
/// button row and footer: the question TUI-14 makes the confirmation open on.
pub(crate) fn plan_fits(lines: &[String], area: Rect) -> bool {
    plan_rows(lines, area.width) <= area.height
}

/// The one gate between a built plan and the screen that can write it, which every route into the
/// confirmation passes through: the table's `Enter` and the warning screen's alike. Where the
/// terminal can draw every line of the plan, wrapped, with the dialog's frame, button row and
/// footer, the plan opens and the notice is cleared; below that line nothing opens, the caller stays
/// where it was, and the table says the two numbers (docs/spec/tui.md, TUI-14; ADR-0016).
fn plan_opens(lines: &[String], area: Rect, state: &mut State) -> bool {
    if plan_fits(lines, area) {
        state.too_small = None;
        return true;
    }
    state.too_small = Some(TooSmall {
        needs: plan_rows(lines, area.width),
    });
    false
}

/// One button as its mark slot and its label: `"▸ [ OK ]"` focused or `"  [ Cancel ]"` not, so the
/// two-cell mark slot precedes every label and focusing moves no label
/// (docs/spec/tui.md, TUI-12 and TUI-16).
fn button_token(label: &str, focused: bool) -> String {
    if focused {
        format!("\u{25b8} {label}")
    } else {
        format!("  {label}")
    }
}

/// The button row of a dialog: the focused button's `▸` mark and label in `Orange`, the unfocused
/// label in `Body`, and the unfocused mark slot in blank cells on `Canvas`; with no colour depth
/// every span resolves to no style and the glyphs alone say which button `Enter` activates
/// (docs/spec/tui.md, TUI-12 and TUI-16).
fn button_line(buttons: Buttons, palette: Palette) -> Line<'static> {
    let labels: Vec<&str> = match buttons {
        Buttons::Decision(_) => vec!["[ OK ]", "[ Cancel ]"],
        Buttons::Close => vec!["[ Close ]"],
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  ", palette.canvas()));
        }
        let is_focused = match buttons {
            Buttons::Decision(focused) => {
                (index == 0 && focused == DialogButton::Ok)
                    || (index == 1 && focused == DialogButton::Cancel)
            }
            Buttons::Close => true,
        };
        let token = button_token(label, is_focused);
        let mut chars = token.chars();
        let mark: String = chars.by_ref().take(2).collect();
        let rest: String = chars.collect();
        if is_focused {
            let accent = palette.accent().patch(palette.canvas());
            spans.push(Span::styled(mark, accent));
            spans.push(Span::styled(rest, accent));
        } else {
            spans.push(Span::styled(mark, palette.canvas()));
            spans.push(Span::styled(rest, palette.body().patch(palette.canvas())));
        }
    }
    Line::from(spans)
}

/// A dialog: a centred bordered box of already-composed lines over the dimmed table frame, with two
/// cells of inner padding on each side, whose content wraps rather than cuts, and whose rows inside
/// the border run content, one blank spacer, the button row and the key footer as the last row
/// (docs/spec/tui.md, TUI-16).
#[allow(clippy::too_many_arguments)]
fn draw_dialog(
    frame: &mut Frame,
    title: &str,
    lines: &[String],
    keys: &str,
    tone: Tone,
    buttons: Buttons,
    wrap: Wrap,
    palette: Palette,
) {
    let area = frame.area();
    let width = box_width(area.width);
    let content = usize::from(box_content(area.width)).max(1);
    let mut body: Vec<Line> = Vec::new();
    for line in lines {
        // The style is the source line's, so a wrapped continuation keeps the colour of the line it
        // continues: a `+` line stays green over both rows (TUI-12).
        let text = visible(line);
        let style = dialog_style(&text, tone, palette);
        let rows = match wrap {
            Wrap::KeyMap => wrapped_keymap(&text, content),
            Wrap::Flush => wrapped(&text, content),
        };
        for row in rows {
            body.push(Line::styled(row, style));
        }
    }
    let rows = u16::try_from(body.len()).unwrap_or(u16::MAX);
    // The box's height is the rows the layout needs — the wrapped content, the spacer, the button
    // row, the key footer and the two border rows — capped at the frame's height (docs/spec/tui.md,
    // TUI-16).
    let height = rows.saturating_add(5).min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let box_area = Rect::new(x, y, width.min(area.width), height);
    let block = Block::bordered()
        .border_style(palette.purple())
        .title(Span::styled(
            title.to_string(),
            palette.purple().patch(palette.bold()),
        ))
        .padding(Padding::horizontal(2));
    let inside = block.inner(box_area);
    // The box is opaque: what it covers is cleared to the canvas, so the frame behind it stays outside
    // its border, dimmed, and neither its glyphs nor the dim show through the decision
    // (docs/spec/tui.md, TUI-16).
    let buffer = frame.buffer_mut();
    for y in box_area.top()..box_area.bottom() {
        for x in box_area.left()..box_area.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.reset();
                cell.set_style(palette.canvas());
            }
        }
    }
    frame.render_widget(block, box_area);
    // Inside the border: content first, then one blank spacer row, then the button row, then the
    // key footer as the last row; a shorter frame drops content first, then the spacer, then the
    // buttons, and never the footer while any row inside the border is left (docs/spec/tui.md,
    // TUI-16).
    let inner_h = inside.height;
    let footer_h = inner_h.min(1);
    let buttons_h = inner_h.saturating_sub(footer_h).min(1);
    let spacer_h = inner_h.saturating_sub(footer_h + buttons_h).min(1);
    let content_h = inner_h.saturating_sub(footer_h + buttons_h + spacer_h);
    let rows = Layout::vertical([
        Constraint::Length(content_h),
        Constraint::Length(spacer_h),
        Constraint::Length(buttons_h),
        Constraint::Length(footer_h),
    ])
    .split(inside);
    if content_h > 0 {
        frame.render_widget(Paragraph::new(body).style(palette.canvas()), rows[0]);
    }
    if buttons_h > 0 {
        frame.render_widget(Paragraph::new(button_line(buttons, palette)), rows[2]);
    }
    if footer_h > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                visible(keys),
                palette.quiet().patch(palette.canvas()),
            )),
            rows[3],
        );
    }
}

/// A line's colour: a warning is yellow whatever it says, a plan's added line is `Body` and its
/// removed line red, and every other line is `Body`, never the terminal's own default colour
/// (docs/spec/tui.md, TUI-16).
fn dialog_style(line: &str, tone: Tone, palette: Palette) -> Style {
    match tone {
        Tone::Plain => palette.body(),
        Tone::Warn => palette.warn(),
        Tone::Plan => {
            if line.starts_with('+') {
                palette.body()
            } else if line.starts_with('-') {
                palette.bad()
            } else if line.contains("nothing was written") {
                palette.warn()
            } else {
                palette.body()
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
    info: &RunInfo,
    palette: Palette,
) {
    let area = frame.area();
    // A short or narrow terminal collapses the branding to the badge alone and drops the caution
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
    if roomy {
        let badge_width = badge_width(model, info, area.width);
        let top = Layout::horizontal([
            Constraint::Length(52),
            Constraint::Fill(1),
            Constraint::Length(badge_width),
        ])
        .split(areas[0]);
        frame.render_widget(
            ratatui::widgets::Paragraph::new(wordmark_lines(palette)),
            top[0],
        );
        let (identity, badge) = identity_lines(
            model,
            info,
            palette,
            true,
            usize::from(top[1].width).saturating_sub(1),
            usize::from(top[2].width),
        );
        frame.render_widget(ratatui::widgets::Paragraph::new(identity), top[1]);
        frame.render_widget(
            ratatui::widgets::Paragraph::new(badge).alignment(ratatui::layout::Alignment::Right),
            top[2],
        );
    } else {
        let (_, badge) = identity_lines(model, info, palette, false, 0, usize::from(area.width));
        frame.render_widget(
            ratatui::widgets::Paragraph::new(badge).alignment(ratatui::layout::Alignment::Right),
            areas[0],
        );
    }
    frame.render_widget(
        Paragraph::new(Span::styled(rule(area.width), palette.paint(Token::Rule))),
        areas[1],
    );
    frame.render_widget(
        Paragraph::new(section_line(model, palette, state.focus == Focus::Table)),
        areas[2],
    );
    draw_table(frame, model, state, info, palette, areas[3]);
    frame.render_widget(
        Paragraph::new(Span::styled(rule(area.width), palette.paint(Token::Rule))),
        areas[4],
    );
    // A plan that was too tall to open says so on the summary line, and the key bar stops naming the
    // key that would open it while it does — a bar names only the keys that act (docs/spec/tui.md,
    // TUI-9 and TUI-14). The two numbers are read from the frame, so a resize updates them without a
    // second keystroke.
    let too_small = state.too_small.filter(|plan| plan.needs > area.height);
    let summary = match too_small {
        Some(too_small) => too_small_line(too_small, area.height, palette),
        None => summary_line(model, state, info, palette),
    };
    frame.render_widget(Paragraph::new(summary), areas[5]);
    if roomy {
        frame.render_widget(Paragraph::new(caution_line(model, palette)), areas[6]);
    }
    frame.render_widget(
        Paragraph::new(key_bar(
            state.focus,
            too_small.is_none(),
            area.width < 100,
            palette,
        )),
        areas[7],
    );
}

/// The two cells in front of the focused section's title. It is always two cells, so focusing with
/// `Tab` moves no text, and it is a mark rather than a colour, so a terminal without colour still says
/// where the keys act (docs/spec/tui.md, TUI-12; DESIGN.md, the glyph alphabet).
fn focus_mark(focused: bool) -> &'static str {
    if focused { "\u{25b8} " } else { "  " }
}

/// A full-width rule of one cell, in the rule token.
fn rule(width: u16) -> String {
    "\u{2500}".repeat(usize::from(width))
}

/// The badge's two words: who this run is (`DEMO` only in the offline fixture build) and what it may
/// do (DESIGN.md, the badge). Pure, so both demo and non-demo words are asserted without the cfg.
fn badge_words(root: bool, demo: bool) -> String {
    let who = if demo {
        "DEMO"
    } else if root {
        "ROOT"
    } else {
        "NON-ROOT"
    };
    let privilege = if root { "CAN WRITE" } else { "READ ONLY" };
    format!("{who} / {privilege}")
}

/// The badge's one-cell band: `Purple` fill when the run may not write, `Caution` when it may, plain
/// text under `Depth::Mono` (DESIGN.md, the badge).
fn badge_style(palette: Palette, root: bool) -> Style {
    if matches!(palette.depth, Depth::Mono) {
        return Style::new();
    }
    let fill = if root { Token::Caution } else { Token::Purple };
    let background = fill.colour(palette.depth).unwrap_or(Color::Reset);
    let foreground = Token::Canvas.colour(palette.depth).unwrap_or(Color::Black);
    Style::new().bg(background).fg(foreground)
}

/// How much of the top row the badge block takes: its longer line, leaving the wordmark its 52 cells
/// and the identity at least one before the badge grows.
fn badge_width(model: &Model<'_>, info: &RunInfo, area_width: u16) -> u16 {
    let words = badge_words(model.root, cfg!(apt_scout_offline_demo));
    let source = format!(
        "{} / {} HOSTS",
        info.list_source.to_ascii_uppercase(),
        model.len()
    );
    let wanted = (words.chars().count() + 2).max(source.chars().count()) as u16;
    wanted.min(area_width.saturating_sub(53)).max(1)
}

/// What this run is: the identity block beside the wordmark and the badge block at the right edge
/// (DESIGN.md, geometry). Collapsed, only the badge line survives. A line too long for its area is
/// ellipsized in place, the same mark the panel uses.
fn identity_lines(
    model: &Model<'_>,
    info: &RunInfo,
    palette: Palette,
    roomy: bool,
    identity_width: usize,
    badge_width: usize,
) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    let band = format!(
        " {} ",
        badge_words(model.root, cfg!(apt_scout_offline_demo))
    );
    let badge_line = Line::from(Span::styled(band, badge_style(palette, model.root)));
    if !roomy {
        return (Vec::new(), vec![clip_line(badge_line, badge_width)]);
    }
    let badge = vec![
        badge_line,
        Line::from(Span::styled(
            format!(
                "{} / {} HOSTS",
                visible(&info.list_source.to_ascii_uppercase()),
                model.len()
            ),
            palette.quiet(),
        )),
    ];
    let badge = badge
        .into_iter()
        .map(|line| clip_line(line, badge_width))
        .collect();
    let distro = if info.distro.is_empty() {
        String::from("unknown")
    } else {
        visible(&info.distro)
    };
    let release = if info.release.is_empty() {
        String::from("unknown")
    } else if info.lts {
        format!("{} LTS", visible(&info.release))
    } else {
        visible(&info.release)
    };
    let country = visible(info.country.as_deref().unwrap_or("unknown"));
    let identity = vec![
        Line::from(vec![
            Span::styled(format!("{distro} / MIRROR "), palette.quiet()),
            Span::styled("SCOUT", palette.paint(Token::Purple)),
        ]),
        Line::from(Span::styled(
            format!(
                "{release} // {} // {} // {country}",
                visible(&info.codename),
                visible(&info.arch)
            ),
            palette.quiet(),
        )),
    ];
    let identity = identity
        .into_iter()
        .map(|line| clip_line(line, identity_width))
        .collect();
    (identity, badge)
}

/// The section the screen is in, and how many mirrors each group holds.
/// The section the screen is in, and how many mirrors each group holds: the counts come from the
/// model, so the header cannot claim a number the table does not hold.
fn section_line(model: &Model<'_>, palette: Palette, focused: bool) -> Line<'static> {
    Line::from(vec![
        Span::styled(focus_mark(focused), palette.paint(Token::Orange)),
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

/// What is selected: the primary mirror's full URL, how many alternatives are checked with it, and
/// how many apt source files carry a rewritable URI (docs/spec/tui.md, TUI-5).
fn summary_line(
    model: &Model<'_>,
    state: &State,
    info: &RunInfo,
    palette: Palette,
) -> Line<'static> {
    let (primary, alternatives) = primary_and_alternatives(model, state);
    let primary = primary
        .and_then(|row| model.facts.get(row))
        .map(|facts| visible(&facts.url));
    let alternatives = alternatives.len();
    let files = match info.files {
        Some(count) if count > 0 => count.to_string(),
        _ => String::from("\u{2014}"),
    };
    match primary {
        Some(url) => Line::from(vec![
            Span::styled("PRIMARY  ", palette.quiet()),
            Span::styled(url, palette.paint(Token::Purple)),
            Span::styled(
                format!("   /   {alternatives} ALT   /   {files} FILE"),
                palette.quiet(),
            ),
        ]),
        None => Line::from(Span::styled(
            "PRIMARY  none checked: Space marks a mirror",
            palette.paint(Token::Caution),
        )),
    }
}

/// The one line that says why the confirmation did not open, in the words TUI-14 gives it
/// (`the plan needs N rows and the terminal has M`).
fn too_small_line(too_small: TooSmall, has: u16, palette: Palette) -> Line<'static> {
    Line::from(Span::styled(
        format!(
            "the plan needs {} rows and the terminal has {has}",
            too_small.needs
        ),
        palette.warn(),
    ))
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

/// The key bar: orange on the canvas, the one inverted band on the screen, so the keys are the last
/// thing the eye lands on and never in the way (DESIGN.md, hierarchy). It names its keys in one fixed
/// order whatever section is focused, and under a hundred columns drops the two that would push the
/// rest off an eighty-column bar (docs/spec/tui.md, TUI-1, TUI-6 and TUI-12).
fn key_bar(focus: Focus, allow_enter: bool, narrow: bool, palette: Palette) -> Line<'static> {
    let style = Style::new()
        .bg(Token::Orange.colour(palette.depth).unwrap_or(Color::Red))
        .fg(Token::Canvas.colour(palette.depth).unwrap_or(Color::Black));
    let style = if matches!(palette.depth, Depth::Mono) {
        Style::new()
    } else {
        style
    };
    let text = format!(
        " {}{} ",
        focus_mark(focus == Focus::Buttons),
        key_bar_text(allow_enter, narrow)
    );
    Line::from(Span::styled(text, style))
}

/// The keys one footer names, in the order docs/spec/tui.md TUI-1 states. `allow_enter` is false
/// while the plan the terminal cannot draw is still waiting, because a bar names only the keys that
/// act there and `Enter` would not open anything (TUI-9 and TUI-14). `narrow` drops `Tab focus` and
/// `←→ pocket` so the remaining items fit an eighty-column bar whole.
fn key_bar_text(allow_enter: bool, narrow: bool) -> String {
    let mut keys: Vec<&str> = vec!["\u{2191}\u{2193} move", "Space check"];
    if !narrow {
        keys.push("Tab focus");
        keys.push("\u{2190}\u{2192} pocket");
    }
    if allow_enter {
        keys.push("Enter plan");
    }
    keys.push("r probe");
    keys.push("? help");
    keys.push("q/Esc quit");
    keys.join(" \u{b7} ")
}

fn draw_table(
    frame: &mut Frame,
    model: &Model<'_>,
    state: &State,
    info: &RunInfo,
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
    // Under the table the panel is compact: the pocket row folds into its title and its dividers go,
    // so at 80x24 it draws every fact it has beside four table rows (docs/spec/tui.md, TUI-1 and
    // TUI-3).
    let compact = !inspector_beside;
    let lines = panel_lines(model, state, info, palette, panel_inner, compact);
    // The panel takes the rows its facts need, and never more than leaves three rows of table: the
    // table's border, its header, three mirror rows and its bottom border are six cells. TUI-1 makes
    // "three rows of table" the floor, so a truncation at a small size is the panel's and never the
    // table's (docs/spec/tui.md, TUI-1; DESIGN.md, density).
    let panel_room = if inspector_beside {
        area.height
    } else {
        area.height.saturating_sub(6)
    };
    // A cut fact list is counted: the last line the panel draws says how many it kept back, and the
    // `… N more` mark never stands in for a fact that was clipped on its own line (TUI-1).
    let lines = counted_cut(lines, usize::from(panel_room.saturating_sub(2)));
    let panel_height = (lines.len() as u16 + 2).min(panel_room);
    // A wide terminal puts the inspector beside the table, where the demo puts it; a narrow one keeps
    // the panel underneath (DESIGN.md, geometry).
    let areas = if inspector_beside {
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(INSPECTOR_WIDTH)]).split(area)
    } else {
        Layout::vertical([Constraint::Min(3), Constraint::Length(panel_height)]).split(area)
    };
    // Below a hundred columns the bar goes before the number does (DESIGN.md, the table).
    // The column set is what fits the *table*, not the screen: beside a 49-column inspector a
    // 120-column terminal leaves 71 for the table, and eleven columns need a hundred (review of #180).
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
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(panel_title(
            state.focus == Focus::Detail,
            if compact { Some(state.pocket) } else { None },
            palette,
        ))),
        areas[1],
    );
}

/// The lines a panel can draw, with the ones it cannot counted on its last drawn line: `… N more`,
/// where `N` is how many lines were kept back. A cut at a line boundary and a fact clipped in place
/// are two different marks, and neither ever stands in for the other (docs/spec/tui.md, TUI-1;
/// DESIGN.md, density).
fn counted_cut(lines: Vec<Line<'static>>, inner: usize) -> Vec<Line<'static>> {
    if lines.len() <= inner {
        return lines;
    }
    if inner == 0 {
        return Vec::new();
    }
    let keep = inner - 1;
    let left_out = lines.len() - keep;
    let mut out: Vec<Line<'static>> = lines.into_iter().take(keep).collect();
    out.push(Line::from(format!("\u{2026} {left_out} more")));
    out
}

/// The inspector's width when it sits beside the table: a fourteen-cell label column, one space, a
/// thirty-two-cell URL and the two border cells. Under it the panel takes the screen's width. The
/// clip and the side rect read this one number, so a fact is never cut for a box it does not sit in
/// (review of #180; DESIGN.md, the frame).
const INSPECTOR_WIDTH: u16 = 49;

/// The inspector's title: `02 / INSPECTOR`, styled like `01 / MIRROR INDEX`. Under the table the
/// pocket row folds into the title, so the panel keeps its height for facts (docs/spec/tui.md,
/// TUI-1 and TUI-3; DESIGN.md, the frame).
fn panel_title(focused: bool, pocket: Option<Pocket>, palette: Palette) -> Line<'static> {
    let mut spans = vec![
        Span::styled(focus_mark(focused), palette.paint(Token::Orange)),
        Span::styled("02", palette.paint(Token::Orange)),
        Span::styled(" / ", palette.quiet()),
        Span::styled(
            "INSPECTOR".to_string(),
            palette.paint(Token::Body).patch(palette.bold()),
        ),
    ];
    if let Some(pocket) = pocket {
        spans.push(Span::styled("  ", palette.quiet()));
        spans.extend(pocket_spans(palette, pocket));
    }
    Line::from(spans)
}

/// The pocket row: `[ -updates ]   -security` with the active pocket bracketed and in the secondary
/// structure role, the other plain and quiet (DESIGN.md, the frame).
fn pocket_spans(palette: Palette, pocket: Pocket) -> Vec<Span<'static>> {
    let updates_active = pocket == Pocket::Updates;
    let updates = if updates_active {
        "[ -updates ]"
    } else {
        "-updates"
    };
    let security = if updates_active {
        "-security"
    } else {
        "[ -security ]"
    };
    vec![
        Span::styled(
            updates.to_string(),
            if updates_active {
                palette.purple()
            } else {
                palette.quiet()
            },
        ),
        Span::styled("   ", palette.quiet()),
        Span::styled(
            security.to_string(),
            if updates_active {
                palette.quiet()
            } else {
                palette.purple()
            },
        ),
    ]
}

/// The width of the inspector's label column, in cells; one space follows it (docs/spec/tui.md,
/// TUI-3).
const INSPECTOR_LABEL: usize = 14;

/// One inspector row: the label padded to the fourteen-cell column in the quiet role, one space, and
/// the value in the role its fact earns, clipped in place at the panel's inner width
/// (docs/spec/tui.md, TUI-3; DESIGN.md, the frame).
fn fact_line(
    label: &str,
    value: String,
    role: Style,
    palette: Palette,
    width: usize,
) -> Line<'static> {
    // A fact the run could not learn reads `unknown` and a measurement it never took reads `—`, both
    // in the quiet role, so the words carry the fact and the colour only repeats it (TUI-3, TUI-12).
    let role = if value == "unknown" || value == "\u{2014}" {
        palette.quiet()
    } else {
        role
    };
    let pad = INSPECTOR_LABEL.saturating_sub(label.chars().count());
    clip_line(
        Line::from(vec![
            Span::styled(label.to_string(), palette.quiet()),
            Span::styled(" ".repeat(pad + 1), palette.quiet()),
            Span::styled(value, role),
        ]),
        width,
    )
}

/// A string as the TUI draws it: a `\xNN` spelling of a control character becomes the `␛`
/// placeholder, because the run escaped foreign text at the boundary and the backslash-hex form is
/// not a fact the person should read as text; a raw control character becomes the same placeholder,
/// so nothing can carry one to the terminal (DESIGN.md, the glyph alphabet; TUI-3 and TEST-11).
/// Printable characters, `[2J` included, are left exactly as they are.
fn visible(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1] == b'x'
            && let Some(byte) = hex_byte(bytes[index + 2], bytes[index + 3])
            && is_control(byte)
        {
            out.push('\u{241b}');
            index += 4;
            continue;
        }
        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        if ch.is_control() {
            out.push('\u{241b}');
        } else {
            out.push(ch);
        }
        index += ch.len_utf8();
    }
    out
}

/// The byte two hexadecimal digits spell, or `None` when either is not one.
fn hex_byte(high: u8, low: u8) -> Option<u8> {
    Some(hex_digit(high)? << 4 | hex_digit(low)?)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Whether a byte is a control code `escape::control_free` escapes: `Cc`, the ASCII controls and the
/// C1 range a terminal may still honour.
fn is_control(byte: u8) -> bool {
    byte <= 0x1f || (0x7f..=0x9f).contains(&byte)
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

/// Cut a styled line to `width` characters, marking the cut with an ellipsis: the same in-place rule
/// `clip` applies to plain text, kept per span so a tick or a pocket keeps its role.
fn clip_line(line: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let total: usize = line
        .spans
        .iter()
        .map(|span| span.content.chars().count())
        .sum();
    if total <= width {
        return line;
    }
    let mut left = width - 1;
    let mut spans: Vec<Span<'static>> = Vec::new();
    for span in line.spans {
        let count = span.content.chars().count();
        let style = span.style;
        if count <= left {
            left -= count;
            spans.push(Span::styled(span.content.into_owned(), style));
        } else {
            let kept: String = span.content.chars().take(left).collect();
            spans.push(Span::styled(format!("{kept}\u{2026}"), style));
            left = 0;
            break;
        }
    }
    if left > 0 {
        spans.push(Span::raw("\u{2026}"));
    }
    Line::from(spans)
}

/// The inspector's lines, in the order docs/spec/tui.md TUI-3 states: one fact per row, a
/// fourteen-cell label column and a value column. Each row is clipped in place at the panel's inner
/// width, so a fact too long for its row ends in an ellipsis and a row that does not fit the panel at
/// all is counted by `counted_cut`. When the inspector sits under the table (`compact`) the pocket row
/// folds into the title and the dividers are dropped, so the panel draws every fact it has at 80x24
/// (TUI-1, TUI-3).
fn panel_lines(
    model: &Model<'_>,
    state: &State,
    info: &RunInfo,
    palette: Palette,
    width: usize,
    compact: bool,
) -> Vec<Line<'static>> {
    let Some(row) = state.cursor else {
        return vec![Line::from(clip("no mirror to show", width))];
    };
    if let Some(rejected) = model.rejected.get(row.wrapping_sub(model.entries.len()))
        && row >= model.entries.len()
    {
        // A refused row has no measurements, so the panel shows the reason instead of them.
        return vec![
            fact_line(
                "Host",
                visible(&rejected.host),
                palette.body(),
                palette,
                width,
            ),
            fact_line(
                "Status",
                format!("rejected ({})", visible(&rejected.kind)),
                palette.body(),
                palette,
                width,
            ),
            fact_line(
                "Reason",
                visible(&rejected.why),
                palette.body(),
                palette,
                width,
            ),
            fact_line(
                "Selection",
                String::from("not checkable: the probe refused this mirror"),
                palette.body(),
                palette,
                width,
            ),
        ];
    }
    let (Some(entry), Some(facts)) = (model.entries.get(row), model.facts.get(row)) else {
        return vec![Line::from(clip("no mirror to show", width))];
    };
    let pocket_name = match state.pocket {
        Pocket::Updates => "updates",
        Pocket::Security => "security",
    };
    let divider = || {
        Line::from(Span::styled(
            "\u{2500}".repeat(width),
            palette.paint(Token::Rule),
        ))
    };
    let updates_active = state.pocket == Pocket::Updates;
    let mut out: Vec<Line<'static>> = Vec::new();
    out.push(fact_line(
        "URL",
        visible(&facts.url),
        palette.body(),
        palette,
        width,
    ));
    out.push(fact_line(
        "Country",
        visible(&facts.place),
        palette.body(),
        palette,
        width,
    ));
    out.push(fact_line(
        "IP",
        visible(&facts.ip),
        palette.body(),
        palette,
        width,
    ));
    let as_line = if facts.as_number == "unknown" {
        String::from("unknown")
    } else {
        format!(
            "AS{} / {}",
            visible(&facts.as_number),
            visible(&facts.as_name)
        )
    };
    out.push(fact_line("AS", as_line, palette.body(), palette, width));
    if !compact {
        out.push(divider());
        out.push(clip_line(
            Line::from(pocket_spans(palette, state.pocket)),
            width,
        ));
    }
    let (date, behind) = match state.pocket {
        Pocket::Updates => (
            Some(facts.updates_date.clone()),
            Some(facts.updates_behind.clone()),
        ),
        Pocket::Security => (facts.security_date.clone(), facts.security_behind.clone()),
    };
    match date {
        Some(date) => {
            out.push(fact_line(
                "Date",
                visible(&date),
                palette.body(),
                palette,
                width,
            ));
            if let Some(behind) = behind {
                let ranking = if updates_active {
                    " / ranking input"
                } else {
                    ""
                };
                out.push(fact_line(
                    "Behind",
                    format!("{}{ranking}", visible(&behind)),
                    palette.body(),
                    palette,
                    width,
                ));
            }
        }
        None => out.push(fact_line(
            "Date",
            String::from("no InRelease"),
            palette.body(),
            palette,
            width,
        )),
    }
    match state.pocket {
        Pocket::Updates => {
            if facts.signature_text == "verified" {
                out.push(fact_line(
                    "Signature",
                    String::from("\u{2713} verified"),
                    palette.good(),
                    palette,
                    width,
                ));
            } else {
                out.push(fact_line(
                    "Signature",
                    visible(&facts.signature_text),
                    palette.warn(),
                    palette,
                    width,
                ));
            }
        }
        Pocket::Security => out.push(fact_line(
            "Signature",
            String::from("not measured for -security"),
            palette.body(),
            palette,
            width,
        )),
    }
    if !compact {
        out.push(divider());
    }
    if entry.recommended {
        out.push(fact_line(
            "Recommendation",
            String::from("freshest, fastest in tie"),
            palette.good(),
            palette,
            width,
        ));
    }
    out.push(fact_line(
        "Source",
        format!(
            "{} / {}-{pocket_name}",
            visible(&info.list_source),
            visible(&info.codename)
        ),
        palette.body(),
        palette,
        width,
    ));
    out
}

/// Whether every cleanup step succeeded: the one answer the refresh gate reads (docs/spec/tui.md,
/// TUI-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restored {
    Confirmed,
    Unconfirmed,
}

/// The restoration's own answer, from the three steps' results: confirmed only when all three
/// succeeded (TUI-11).
fn combine(raw: io::Result<()>, screen: io::Result<()>, cursor: io::Result<()>) -> Restored {
    if raw.is_ok() && screen.is_ok() && cursor.is_ok() {
        Restored::Confirmed
    } else {
        Restored::Unconfirmed
    }
}

/// Every cleanup step is attempted whatever an earlier one returned: a failure of one is not a
/// licence to leave the terminal the other two still control (TUI-11). The terminal is a parameter
/// and not a capture, so a test can pass a stand-in and inject each step's answer.
fn restore_with<T>(
    terminal: &mut T,
    raw: impl FnOnce() -> io::Result<()>,
    screen: impl FnOnce(&mut T) -> io::Result<()>,
    cursor: impl FnOnce(&mut T) -> io::Result<()>,
) -> Restored {
    let raw = raw();
    let screen = screen(terminal);
    let cursor = cursor(terminal);
    combine(raw, screen, cursor)
}

fn restore(terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Restored {
    restore_with(
        terminal,
        disable_raw_mode,
        |t| execute!(t.backend_mut(), DisableBracketedPaste, LeaveAlternateScreen),
        |t| t.show_cursor(),
    )
}

/// The one answer a restoration gives: the first call records it, and a later call returns that
/// record without attempting a step again (TUI-11). Split out so the once-only rule is a unit test
/// without a terminal.
fn restore_once(outcome: &mut Option<Restored>, restore: impl FnOnce() -> Restored) -> Restored {
    if let Some(answer) = *outcome {
        return answer;
    }
    let answer = restore();
    *outcome = Some(answer);
    answer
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
    /// The cells the terminal has, as it had them when the session opened: the input loop keeps it
    /// up to date on a resize so a key is measured against the view it is pressed against.
    area: Rect,
    /// The restoration's one answer, recorded on the first call so an explicit restore and drop do
    /// not both talk to the terminal (TUI-11).
    outcome: Option<Restored>,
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
                area,
                outcome: None,
            }),
            Err(error) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
                Err(error)
            }
        }
    }

    fn restore(&mut self) -> Restored {
        restore_once(&mut self.outcome, || restore(&mut self.terminal))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// What a key did to the screen.
enum Route {
    Stay(Screen),
    Quit,
    /// `r`: probe the run's own candidates again and rebuild from the answer (docs/spec/tui.md, TUI-15).
    Reprobe,
}

/// One key on one screen, as a pure state transition. Separate from [`run`] so the flow is testable
/// without a terminal: the keys, the driver's answers and the screen that follows are a unit that
/// needs no TTY (docs/spec/tui.md, TUI-7). `area` is the terminal the keys are pressed against, which
/// is what decides whether a plan can be drawn whole (TUI-14).
fn route(
    screen: &Screen,
    key: KeyCode,
    ctrl: bool,
    model: &Model<'_>,
    state: &mut State,
    driver: &mut dyn Driver,
    area: Rect,
) -> Route {
    match screen {
        Screen::Table => match key {
            // A quit after a changed selection asks first; an untouched table leaves at once
            // (docs/spec/tui.md, TUI-6).
            KeyCode::Char('q') | KeyCode::Esc => {
                if state.selection_changed(model) {
                    state.dialog_button = DialogButton::Ok;
                    Route::Stay(Screen::Quit {
                        lines: quit_lines(model, state),
                    })
                } else {
                    Route::Quit
                }
            }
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
            KeyCode::Tab => {
                state.focus = state.focus.cycle(false);
                Route::Stay(Screen::Table)
            }
            KeyCode::BackTab => {
                state.focus = state.focus.cycle(true);
                Route::Stay(Screen::Table)
            }
            KeyCode::Char('?') => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Help)
            }
            KeyCode::Char('r') => Route::Reprobe,
            KeyCode::Enter => open_plan(model, state, driver, area),
            _ => Route::Stay(Screen::Table),
        },
        // The help changes nothing: no cursor, no check, no plan. It closes on `Enter` (`[ Close ]`),
        // `Esc` or `?`, the keys its footer names, and `r`, `Space` and `y` do nothing here
        // (docs/spec/tui.md, TUI-6 and TUI-9).
        Screen::Help => match key {
            KeyCode::Enter if !ctrl => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Esc | KeyCode::Char('?') => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Char('c') if ctrl => Route::Quit,
            _ => Route::Stay(Screen::Help),
        },
        // The dialog accepts no toggle: nothing the plan describes can change under it, so the plan
        // cannot go stale between the screen and the write (docs/spec/tui.md, TUI-7). It is not a
        // second way round the fit rule either: its `Enter` passes the same gate the table's does, so
        // a view that cannot draw the plan whole cannot walk into the confirmation through it
        // (docs/spec/tui.md, TUI-14). `Enter` activates the focused button: `[ OK ]` continues, and
        // `[ Cancel ]` closes the dialog without continuing (TUI-9).
        Screen::Warnings { lines, .. } => match key {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab if !ctrl => {
                state.dialog_button = toggle(state.dialog_button);
                Route::Stay(screen.clone())
            }
            KeyCode::Enter if !ctrl && state.dialog_button == DialogButton::Cancel => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Enter if !ctrl && !plan_opens(lines, area, state) => {
                Route::Stay(screen.clone())
            }
            KeyCode::Enter if !ctrl => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Confirm {
                    lines: lines.clone(),
                })
            }
            KeyCode::Esc => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Char('c') if ctrl => Route::Quit,
            _ => Route::Stay(screen.clone()),
        },
        // `Enter` is the one key that authorizes a write, and only while `[ OK ]` is the focused
        // button of the dialog that already shows the plan it writes: the key that opened the dialog
        // is consumed by `unarmed_enter` until the dialog has armed (docs/spec/tui.md, TUI-10).
        // `Enter` on `[ Cancel ]` closes the dialog with no driver call, so it never commits and
        // never asks for the sudo line (TUI-9). Any other key, `y` included, leaves the screen as it
        // is.
        Screen::Confirm { lines } => match key {
            // A view too small to show the whole plan cannot confirm it: the footer says why and
            // `Enter` on `[ OK ]` does nothing. Growing the terminal back restores this same plan
            // with no second build (docs/spec/tui.md, TUI-14; ADR-0016).
            KeyCode::Enter
                if !ctrl && state.dialog_button == DialogButton::Ok && !plan_fits(lines, area) =>
            {
                Route::Stay(screen.clone())
            }
            KeyCode::Enter if !ctrl && state.dialog_button == DialogButton::Cancel => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Enter if !ctrl => {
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
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Result {
                    lines,
                    exit,
                    landed,
                })
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab if !ctrl => {
                state.dialog_button = toggle(state.dialog_button);
                Route::Stay(screen.clone())
            }
            KeyCode::Esc => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Char('c') if ctrl => Route::Quit,
            _ => Route::Stay(screen.clone()),
        },
        Screen::Quit { .. } => match key {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab if !ctrl => {
                state.dialog_button = toggle(state.dialog_button);
                Route::Stay(screen.clone())
            }
            KeyCode::Enter if !ctrl && state.dialog_button == DialogButton::Cancel => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
            KeyCode::Enter if !ctrl => Route::Quit,
            KeyCode::Esc => {
                state.dialog_button = DialogButton::Ok;
                Route::Stay(Screen::Table)
            }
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

/// The button focus `Left`, `Right`, `Tab` and `Shift+Tab` move between on a two-button dialog
/// (docs/spec/tui.md, TUI-9).
fn toggle(button: DialogButton) -> DialogButton {
    match button {
        DialogButton::Ok => DialogButton::Cancel,
        DialogButton::Cancel => DialogButton::Ok,
    }
}

/// `Enter` on the table: build the plan, and open the confirmation only where the terminal can draw
/// every line of it. Below that the run stays on the table and says the two numbers, and the bar stops
/// naming the key that would open it until one of them changes (docs/spec/tui.md, TUI-14; ADR-0016).
fn open_plan(model: &Model<'_>, state: &mut State, driver: &mut dyn Driver, area: Rect) -> Route {
    // Every dialog `Enter` can open starts with `[ OK ]` focused, whichever dialog was left before
    // (docs/spec/tui.md, TUI-9).
    state.dialog_button = DialogButton::Ok;
    let (primary, alternatives) = primary_and_alternatives(model, state);
    let mut chosen: Vec<usize> = Vec::new();
    if let Some(primary) = primary {
        chosen.push(primary);
        chosen.extend(alternatives);
    }
    let (lines, warnings) = match driver.prepare(&chosen) {
        Prepared::Plan { lines, warnings } => (lines, warnings),
        Prepared::Refused { lines, exit } => {
            return Route::Stay(Screen::Result {
                lines,
                exit,
                landed: false,
            });
        }
    };
    if !plan_opens(&lines, area, state) {
        return Route::Stay(Screen::Table);
    }
    // A warning is read before the plan is confirmed, never after (TUI-8).
    Route::Stay(if warnings.is_empty() {
        Screen::Confirm { lines }
    } else {
        Screen::Warnings { lines, warnings }
    })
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
    /// The Result screen reporting a landed write was drawn and the draw succeeded.
    pub result_shown: bool,
    /// The loop left through a key pressed on that Result screen (its quit path, Ctrl-C included).
    pub result_exited: bool,
    /// Every terminal cleanup step succeeded: raw mode off, the alternate screen left with
    /// bracketed paste disabled, and the cursor shown (TUI-11).
    pub restored: bool,
}

/// The model a re-probe replaced, owned by the run because it outlives the call that produced it.
struct Owned {
    entries: Vec<Entry>,
    facts: Vec<DetailFacts>,
    rejected: Vec<RejectedRow>,
}

impl Owned {
    fn view(&self, root: bool) -> Model<'_> {
        Model {
            entries: &self.entries,
            facts: &self.facts,
            rejected: &self.rejected,
            root,
        }
    }
}

/// What a re-probe's answer does to the run, as one transition so both halves of TUI-15 are asserted:
/// a result that arrives after the run has left the table is discarded rather than merged, and one
/// that arrives on the table replaces the model and keeps only the checks the new result still holds.
fn install_reprobe(screen: &Screen, state: &mut State, answer: Option<Reprobed>) -> Option<Owned> {
    if !matches!(screen, Screen::Table) {
        return None;
    }
    let answer = answer?;
    // The root flag decides what `Enter` may do, never what an identity is: any value reads the same
    // rows through the same rule.
    let next = Model {
        entries: &answer.entries,
        facts: &answer.facts,
        rejected: &answer.rejected,
        root: false,
    };
    state.rebuild(&next);
    Some(Owned {
        entries: answer.entries,
        facts: answer.facts,
        rejected: answer.rejected,
    })
}

/// How many queued events one drain reads before it stops. A bound and not a `while`: a terminal that
/// keeps reporting an event it cannot hand over must not hold the run for ever, and a queue deeper
/// than this is already a flood.
const DRAIN_LIMIT: usize = 64;

/// How one drain ended. `Empty` is the only outcome that proves the terminal had nothing left to
/// hand over: `Bound` means `DRAIN_LIMIT` events were consumed without ever observing an empty
/// queue, and `Failed` means a poll or read error ended the drain (TUI-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drain {
    Empty,
    Bound,
    Failed,
}

/// Discard everything the terminal queued while the run was working: a key pressed then was aimed at a
/// screen that no longer exists, so the first `Enter` after a re-probe reviews the rebuilt table and
/// writes nothing (docs/spec/tui.md, TUI-15; ADR-0016), and an `Enter` queued while the confirmation
/// frame was drawn cannot confirm the dialog it opened (TUI-10). A resize is not such a key: it is
/// the size the next frame is drawn at, so it updates the measured `area` instead of being dropped,
/// or the plan would be measured against a terminal that is no longer there and open on a view that
/// cannot draw it (TUI-14).
///
/// The second answer says whether the drain consumed any `Event::Resize`, whatever size it measured
/// and whether the final area differs from the starting one: the confirmation's arming step redraws
/// on that report before it may arm (TUI-10). A poll error ends the drain as `Failed` rather than
/// passing as an empty queue, and a read error ends it the same way because the next read would fail
/// the same way; what a residue there can still do is at worst press `Enter` on the rebuilt table,
/// where `open_plan` only opens a plan and writes nothing, or on the unarmed dialog, where
/// `unarmed_enter` consumes it. The three inputs are arguments, so all of this is asserted without a
/// terminal.
fn drain_queued(
    mut pending: impl FnMut() -> io::Result<bool>,
    mut take: impl FnMut() -> io::Result<Event>,
    area: &mut Rect,
) -> (Drain, bool) {
    let mut resized = false;
    for _ in 0..DRAIN_LIMIT {
        match pending() {
            Ok(true) => {}
            Ok(false) => return (Drain::Empty, resized),
            Err(_) => return (Drain::Failed, resized),
        }
        match take() {
            // The one queued event that outlives the screen it was aimed at: the size.
            Ok(Event::Resize(width, height)) => {
                *area = Rect::new(0, 0, width, height);
                resized = true;
            }
            Ok(_) => {}
            Err(_) => return (Drain::Failed, resized),
        }
    }
    (Drain::Bound, resized)
}

/// Whether `next` is the transition that has just opened the confirmation dialog, so the dialog is
/// not armed yet and the next post-draw step drains the queue for it (TUI-10).
fn opens_confirmation(prev: &Screen, next: &Screen) -> bool {
    matches!(next, Screen::Confirm { .. }) && !matches!(prev, Screen::Confirm { .. })
}

/// The one post-draw decision and transition for the confirmation dialog (TUI-10), called from
/// exactly two places: `run`, right after a frame was drawn successfully, and the `confirm_flow`
/// tests. It does nothing and answers `false` unless the drawn frame is the confirmation and the
/// dialog is not armed. Otherwise it drains what the terminal queued while the frame was drawn,
/// adopts the size a consumed `Event::Resize` measured, and updates `*area` and `*armed`:
/// - an empty drain that consumed no `Event::Resize` arms the dialog (`*armed = true`) and answers
///   `false`;
/// - an empty drain that consumed one — whatever the measured size, so a resize to the current
///   area counts, and whether `adopt_area` accepts it or keeps the current area (TUI-14) — leaves
///   the dialog unarmed, stores the adopted (or kept) area in `*area`, and answers `true`: the
///   caller MUST redraw at `*area` before the dialog can arm, so a resize among the drained events
///   is always honoured and arming never happens while the old-area frame is still on screen
///   (TUI-10);
/// - `Drain::Bound` and `Drain::Failed` leave the dialog unarmed and answer `false`, so the
///   blocking read below fails closed until a later draw and clean drain (TUI-10).
///
/// The redraw itself is the caller's: this function never draws and never loops. Whether to redraw
/// is `drain_queued`'s own resize report and never a comparison of the final drained size with the
/// current area, so a queued same-size resize cannot arm the dialog without that redraw.
fn post_draw_confirm(
    screen: &Screen,
    area: &mut Rect,
    armed: &mut bool,
    pending: impl FnMut() -> io::Result<bool>,
    take: impl FnMut() -> io::Result<Event>,
    resize: impl FnOnce(Rect) -> io::Result<()>,
) -> bool {
    if !matches!(screen, Screen::Confirm { .. }) || *armed {
        return false;
    }
    let mut measured = *area;
    let (outcome, resized) = drain_queued(pending, take, &mut measured);
    if resized {
        *area = adopt_area(*area, measured, resize);
    }
    match outcome {
        Drain::Empty if resized => true,
        Drain::Empty => {
            *armed = true;
            false
        }
        Drain::Bound | Drain::Failed => false,
    }
}

/// Whether a key on the confirmation dialog is consumed and ignored because the dialog is not
/// armed yet: any `Enter` while unarmed — `Ctrl+Enter` included — confirms nothing and closes
/// nothing (TUI-9, TUI-10). There is no modifier escape here: the terminal's modifiers are not the
/// dialog's arming state.
fn unarmed_enter(screen: &Screen, code: KeyCode, armed: bool) -> bool {
    matches!(screen, Screen::Confirm { .. }) && !armed && code == KeyCode::Enter
}

/// Whether a successful draw of this screen records that the landed Result was shown: true only for a
/// drawn `Result` screen whose write landed (TUI-7, APPLY-15).
fn records_result_shown(screen: &Screen, drawn: bool) -> bool {
    drawn && matches!(screen, Screen::Result { landed: true, .. })
}

/// Whether a key that quit the run records that the landed Result was left: true only for a quit
/// pressed on a `Result` screen whose write landed (TUI-7, APPLY-15).
fn records_result_exited(screen: &Screen, quit: bool) -> bool {
    quit && matches!(screen, Screen::Result { landed: true, .. })
}

/// The size the key gate measures after the terminal was asked for `measured`: `measured` when the
/// terminal accepted it, and `current` — the size the frame is still drawn at — when it refused.
///
/// The frame is drawn at the terminal's own viewport, and only an accepted resize moves it, so the
/// gate and the drawing are one number on every path. The refusal is dropped on purpose rather than
/// surfaced: a terminal that keeps its size is still a terminal at that size, so what a refused
/// resize must not do is believe itself. Keeping `current` is the fail-closed half of TUI-14 — a
/// terminal that grew while the resize failed cannot arm `Enter` on a plan the smaller frame still
/// cannot draw, and growing again retries the same plan (docs/spec/tui.md, TUI-14; ADR-0016).
fn adopt_area(current: Rect, measured: Rect, resize: impl FnOnce(Rect) -> io::Result<()>) -> Rect {
    match resize(measured) {
        Ok(()) => measured,
        Err(_) => current,
    }
}

/// Run until the user leaves. The terminal is restored on every exit path: `q`, `Esc`, Ctrl-C, a
/// read or draw error, and a panic (the hook restores before it chains to the previous one).
pub fn run(model: &Model<'_>, info: &RunInfo, driver: &mut dyn Driver, palette: Palette) -> Ended {
    let mut session = match Session::start() {
        Ok(session) => session,
        Err(error) => {
            return Ended {
                exit: 1,
                error: Some(error),
                landed: false,
                result_shown: false,
                result_exited: false,
                restored: false,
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
    let mut area = session.area;
    let mut state = State::new(model);
    let mut screen = Screen::Table;
    let mut owned: Option<Owned> = None;
    let mut exit = 0;
    let mut landed = false;
    let mut error: Option<io::Error> = None;
    let mut confirm_armed = false;
    let mut result_shown = false;
    let mut result_exited = false;
    loop {
        // What the frame draws: the run's first model, or the one a re-probe replaced it with
        // (docs/spec/tui.md, TUI-15).
        let view = match &owned {
            Some(owned) => owned.view(model.root),
            None => Model {
                entries: model.entries,
                facts: model.facts,
                rejected: model.rejected,
                root: model.root,
            },
        };
        if let Err(draw_error) = session
            .terminal
            .draw(|frame| draw(frame, &view, &state, &screen, info, palette))
        {
            error = Some(draw_error);
            break;
        }
        // The Result fact is read from the draw that succeeded, never from the key that landed the
        // write: a draw or read failure after `landed` was set must not claim the screen was shown
        // (TUI-7, APPLY-15).
        if records_result_shown(&screen, true) {
            result_shown = true;
        }
        // The post-draw step for the confirmation dialog (TUI-10): `true` means the drain consumed a
        // resize, so the loop goes back to the draw at `area` before anything can arm.
        if post_draw_confirm(
            &screen,
            &mut area,
            &mut confirm_armed,
            || event::poll(std::time::Duration::ZERO),
            event::read,
            |size| session.terminal.resize(size),
        ) {
            continue;
        }
        let quit = match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                let routed = if unarmed_enter(&screen, key.code, confirm_armed) {
                    None
                } else {
                    Some(route(
                        &screen, key.code, ctrl, &view, &mut state, driver, area,
                    ))
                };
                match routed {
                    None => false,
                    Some(Route::Stay(next)) => {
                        if let Screen::Result {
                            exit: code,
                            landed: wrote,
                            ..
                        } = &next
                        {
                            exit = *code;
                            landed = *wrote;
                        }
                        // The flag lives only while the armed frame is the one on screen: opening
                        // the dialog or leaving it (a key that stays on Confirm keeps it) clears it.
                        if opens_confirmation(&screen, &next)
                            || !matches!(next, Screen::Confirm { .. })
                        {
                            confirm_armed = false;
                        }
                        screen = next;
                        false
                    }
                    Some(Route::Quit) => {
                        result_exited = records_result_exited(&screen, true);
                        true
                    }
                    Some(Route::Reprobe) => {
                        let answer = {
                            // The screen that owns the terminal draws the re-probe's work, so it
                            // reports the same phases and counts the first probe did (TUI-13,
                            // TUI-15).
                            let mut work = Working::start(&mut session.terminal, palette);
                            driver.reprobe(&mut work)
                        };
                        let mut drained = area;
                        let _ = drain_queued(
                            || event::poll(std::time::Duration::ZERO),
                            event::read,
                            &mut drained,
                        );
                        // The frame is drawn against a fixed viewport, so a size the drain measured
                        // is the size the next draw is given — the same pair the `Resize` arm below
                        // applies, and refused the same way.
                        area = adopt_area(area, drained, |size| session.terminal.resize(size));
                        if let Some(next) = install_reprobe(&screen, &mut state, answer) {
                            owned = Some(next);
                        }
                        false
                    }
                }
            }
            Ok(Event::Resize(width, height)) => {
                let measured = Rect::new(0, 0, width, height);
                area = adopt_area(area, measured, |size| session.terminal.resize(size));
                // An armed frame was drawn at the old size: the dialog must be redrawn at the new
                // one and drained again before it can arm (TUI-10).
                confirm_armed = false;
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
    let restored = session.restore() == Restored::Confirmed;
    Ended {
        exit,
        error,
        landed,
        result_shown,
        result_exited,
        restored,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Buttons, Committed, DRAIN_LIMIT, Depth, DialogButton, Drain, Driver, Entry, FALLBACK_AREA,
        Focus, HELP_KEYS, INSPECTOR_WIDTH, LiveView, Model, NEAR_LAG_SECS, Palette, Pocket,
        Prepared, RESULT_KEYS, RejectedRow, Reporter, Reprobed, Restored, Route, RunInfo, Screen,
        State, Token, Tone, TooSmall, WORDMARK, Wrap, adopt_area, area_of, badge_words,
        box_content, box_width, clip, combine, confirm_keys, counted_cut, drain_queued, draw,
        draw_dialog, escaped, fact_line, help_lines, install_reprobe, key_bar_text, lag_cell,
        letter, live_frame, opens_confirmation, plan_fits, plan_opens, plan_rows,
        post_draw_confirm, primary_and_alternatives, progress_bar, quit_keys, quit_lines,
        records_result_exited, records_result_shown, restore_once, restore_with, route, speed_bar,
        split_stage, too_small_footer, unarmed_enter, visible, warnings_keys, wordmark_lines,
        wrapped, wrapped_keymap,
    };
    use crate::DetailFacts;
    use crate::PhaseLine;
    use crate::Role;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::crossterm::terminal::WindowSize;
    use ratatui::layout::Rect;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    /// The terminal the flow tests press their keys against: wide and tall enough for every dialog
    /// this module builds, so a test that is not about the too-small rule never trips over it.
    const SCREEN: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 40,
    };

    fn entries() -> Vec<Entry> {
        vec![
            Entry {
                url: String::from("http://mirror.example/ubuntu/"),
                host: String::from("mirror.example"),
                country: String::from("LT"),
                latency_ms: 21,
                throughput_bps: 12_400_000,
                lag_secs: 3 * 3600,
                verified: true,
                recommended: true,
            },
            Entry {
                url: String::from("https://slow.example/ubuntu/"),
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
                as_number: String::from("12929"),
                as_name: String::from("Telia"),
                updates_text: String::from("2026-11-12 08:29 UTC, 5m lag"),
                updates_date: String::from("2026-11-12 08:29 UTC"),
                updates_behind: String::from("5m"),
                security_text: String::from("no InRelease"),
                security_date: None,
                security_behind: None,
                signature_text: String::from("verified"),
                redirect: Some(String::from("mirror.example.net")),
            },
            DetailFacts {
                url: String::from("https://slow.example/ubuntu/"),
                place: String::from("Germany"),
                ip: String::from("198.51.100.9"),
                as_label: String::from("unknown"),
                as_number: String::from("unknown"),
                as_name: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:34 UTC, -1m lag"),
                updates_date: String::from("2026-11-12 08:34 UTC"),
                updates_behind: String::from("-1m"),
                security_text: String::from("2026-11-12 08:30 UTC, 1m lag"),
                security_date: Some(String::from("2026-11-12 08:30 UTC")),
                security_behind: Some(String::from("1m")),
                signature_text: String::from("unverified (no signature)"),
                redirect: None,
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

    /// The run's chrome as the fixtures name it: a known Ubuntu LTS in Norway with one apt file.
    fn info() -> RunInfo {
        RunInfo {
            list_source: String::from("Launchpad"),
            distro: String::from("UBUNTU"),
            release: String::from("24.04"),
            lts: true,
            codename: String::from("noble"),
            arch: String::from("amd64"),
            country: Some(String::from("NO")),
            files: Some(1),
        }
    }

    fn render(model: &Model<'_>, state: &State) -> String {
        render_at(model, state, 92, 26)
    }

    fn render_at(model: &Model<'_>, state: &State, width: u16, height: u16) -> String {
        render_at_info(model, state, &info(), width, height)
    }

    fn render_at_info(
        model: &Model<'_>,
        state: &State,
        info: &RunInfo,
        width: u16,
        height: u16,
    ) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, model, state, &Screen::Table, info, Palette::off()))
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

    /// The corners of the dialog box whose top border carries `title`: the index of that border row
    /// and the columns of its two corners (docs/spec/tui.md, TUI-16).
    fn dialog_box(text: &str, title: &str) -> (usize, usize, usize) {
        let lines: Vec<Vec<char>> = text.lines().map(|line| line.chars().collect()).collect();
        let lines_text: Vec<String> = lines.iter().map(|line| line.iter().collect()).collect();
        // The title names the box's own border row, not the table frame's border behind it.
        let top = lines_text
            .iter()
            .position(|line| line.contains(title))
            .expect("the dialog has a top border");
        let title_chars: Vec<char> = title.chars().collect();
        let at = lines[top]
            .windows(title_chars.len())
            .position(|window| window == title_chars.as_slice())
            .expect("the title is on the top border");
        let left = lines[top][..at]
            .iter()
            .rposition(|cell| *cell == '\u{250c}')
            .expect("the dialog has a top-left corner");
        let right = at
            + lines[top][at..]
                .iter()
                .position(|cell| *cell == '\u{2510}')
                .expect("the dialog has a top-right corner");
        (top, left, right)
    }

    /// The rows inside the dialog box a frame drew, found by the title on its top border: the box is
    /// the block between its own corners, so the table frame behind it is not read as content
    /// (docs/spec/tui.md, TUI-16).
    fn dialog_rows(text: &str, title: &str) -> Vec<String> {
        let (top, left, right) = dialog_box(text, title);
        let lines: Vec<Vec<char>> = text.lines().map(|line| line.chars().collect()).collect();
        let mut rows = Vec::new();
        for line in &lines[top + 1..] {
            if line.get(left) == Some(&'\u{2514}') {
                break;
            }
            let row: String = line[left + 1..right].iter().collect();
            rows.push(row.trim_end().to_string());
        }
        rows
    }

    /// The dialog's interior rows with the two cells of left padding stripped: the content column
    /// every row, the button row and the footer share (docs/spec/tui.md, TUI-16).
    fn content_rows(text: &str, title: &str) -> Vec<String> {
        dialog_rows(text, title)
            .into_iter()
            .map(|row| row.strip_prefix("  ").unwrap_or(&row).to_string())
            .collect()
    }

    /// One inspector row as the panel draws it: the label in a fourteen-cell column, one space, then
    /// the value (docs/spec/tui.md, TUI-3).
    fn fact_row(label: &str, value: &str) -> String {
        format!("{label:<14} {value}")
    }

    /// The dialog's interior rows as raw cells from the left border to the right border exclusive,
    /// including the two-cell padding on each side (docs/spec/tui.md, TUI-16).
    fn interior_chars(text: &str, title: &str) -> Vec<Vec<char>> {
        let (top, left, right) = dialog_box(text, title);
        let lines: Vec<Vec<char>> = text.lines().map(|line| line.chars().collect()).collect();
        let mut rows = Vec::new();
        for line in &lines[top + 1..] {
            if line.get(left) == Some(&'\u{2514}') {
                break;
            }
            rows.push(line[left + 1..right].to_vec());
        }
        rows
    }

    /// The dialog's footer row (its last interior row, padding stripped).
    fn footer_of(text: &str, title: &str) -> String {
        content_rows(text, title)
            .pop()
            .expect("the dialog has a footer")
    }

    /// The dialog's button row (the interior row above the footer, padding stripped).
    fn buttons_of(text: &str, title: &str) -> String {
        let rows = content_rows(text, title);
        rows.get(rows.len().saturating_sub(2))
            .cloned()
            .expect("the dialog has a button row")
    }

    /// Every row of a buffer as a string of its cells.
    fn buffer_rows(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    /// The character column of `needle` in `row`, or `None`.
    fn char_cols(row: &str, needle: &str) -> Option<usize> {
        let chars: Vec<char> = row.chars().collect();
        let target: Vec<char> = needle.chars().collect();
        chars
            .windows(target.len())
            .position(|w| w == target.as_slice())
    }

    /// A model with four ranked mirrors and one refused, for the rule that the table keeps four
    /// rows at 80x24 (docs/spec/tui.md, TUI-1).
    fn four_entries() -> (Vec<Entry>, Vec<DetailFacts>, Vec<RejectedRow>) {
        let (mut entries, facts, rejected) = fixture();
        for index in 3..=4 {
            let host = format!("extra{index}.example");
            entries.push(Entry {
                url: format!("http://{host}/ubuntu/"),
                host,
                country: String::from("NO"),
                latency_ms: 40 + index * 10,
                throughput_bps: 5_000_000,
                lag_secs: 3600,
                verified: true,
                recommended: false,
            });
        }
        (entries, facts, rejected)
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
        let narrow = render(&model, &state);
        assert!(
            narrow.contains(
                "\u{2191}\u{2193} move \u{b7} Space check \u{b7} Enter plan \u{b7} r probe \u{b7} ? help \u{b7} q/Esc quit"
            ),
            "{narrow}"
        );
        assert!(!narrow.contains("Tab focus"), "{narrow}");
        assert!(!narrow.contains("\u{2190}\u{2192} pocket"), "{narrow}");
        assert!(
            !narrow.contains("read only"),
            "a footer must not claim the run changes nothing: {narrow}"
        );
        let wide = render_at(&model, &state, 120, 40);
        assert!(
            wide.contains(
                "\u{2191}\u{2193} move \u{b7} Space check \u{b7} Tab focus \u{b7} \u{2190}\u{2192} pocket \u{b7} Enter plan \u{b7} r probe \u{b7} ? help \u{b7} q/Esc quit"
            ),
            "{wide}"
        );
        assert!(
            !key_bar_text(false, false).contains("Enter plan"),
            "a bar named Enter while the plan cannot open"
        );
    }

    /// The badge names the run and what it may do: `DEMO` only in the offline fixture build, and
    /// the privilege words follow the uid (DESIGN.md, the badge; docs/spec/tui.md, TUI-10).
    #[test]
    fn badge_words_name_the_run_and_its_privilege() {
        assert_eq!(badge_words(false, false), "NON-ROOT / READ ONLY");
        assert_eq!(badge_words(true, false), "ROOT / CAN WRITE");
        assert_eq!(badge_words(false, true), "DEMO / READ ONLY");
        assert_eq!(badge_words(true, true), "DEMO / CAN WRITE");
    }

    /// The identity header names the distribution, release, codename, arch and country, and a
    /// value the run does not have prints the dash instead of a guessed one. A line too wide for its
    /// cells is ellipsized in place (DESIGN.md, the identity header).
    #[test]
    fn the_identity_header_names_the_release_codename_arch_and_country() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render_at(&model, &state, 120, 40);
        assert!(text.contains("UBUNTU / MIRROR SCOUT"), "{text}");
        assert!(text.contains("24.04 LTS // noble // amd64 // NO"), "{text}");
        assert!(text.contains("NON-ROOT / READ ONLY"), "{text}");
        assert!(text.contains("LAUNCHPAD / 3 HOSTS"), "{text}");

        let missing = RunInfo {
            distro: String::new(),
            release: String::new(),
            lts: false,
            country: None,
            ..info()
        };
        let text = render_at_info(&model, &state, &missing, 120, 40);
        assert!(text.contains("unknown / MIRROR SCOUT"), "{text}");
        assert!(
            text.contains("unknown // noble // amd64 // unknown"),
            "{text}"
        );

        let narrow = render_at(&model, &state, 100, 30);
        let line = narrow
            .lines()
            .find(|line| line.contains("24.04 LTS //"))
            .expect("the release line is drawn at 100 columns");
        assert!(
            line.contains('\u{2026}'),
            "the release line was clipped silently: {line}"
        );
    }

    /// The footer states the primary URL, the alternatives and the file count, and says `— FILE`
    /// when the run cannot know the count; nothing checked keeps its own sentence (TUI-5).
    #[test]
    fn the_footer_names_the_primary_url_the_alternatives_and_the_file_count() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render_at(&model, &state, 100, 44);
        assert!(
            text.contains("PRIMARY  http://mirror.example/ubuntu/   /   0 ALT   /   1 FILE"),
            "{text}"
        );
        let no_files = RunInfo {
            files: None,
            ..info()
        };
        let text = render_at_info(&model, &state, &no_files, 100, 44);
        assert!(text.contains("0 ALT   /   \u{2014} FILE"), "{text}");
        let zero_files = RunInfo {
            files: Some(0),
            ..info()
        };
        let text = render_at_info(&model, &state, &zero_files, 100, 44);
        assert!(text.contains("0 ALT   /   \u{2014} FILE"), "{text}");
        let mut empty = State::new(&model);
        empty.checked.clear();
        let text = render_at(&model, &empty, 100, 44);
        assert!(
            text.contains("PRIMARY  none checked: Space marks a mirror"),
            "{text}"
        );
    }

    /// An unknown AS number reads `unknown` on its own row in the quiet role, and a row that is not
    /// recommended draws no recommendation row; the source row names the source and the pocket
    /// (TUI-3).
    #[test]
    fn an_unknown_as_reads_unknown_and_a_non_recommended_row_has_no_recommendation() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 1);
        let text = render_at(&model, &state, 100, 44);
        assert!(
            text.lines().any(|line| {
                line.trim_start_matches('\u{2502}')
                    .trim_end_matches(['\u{2502}', ' '])
                    == fact_row("AS", "unknown")
            }),
            "the unknown AS row is missing: {text}"
        );
        assert!(
            !text.contains("freshest, fastest in tie"),
            "a non-recommended row drew the recommendation: {text}"
        );
        assert!(
            text.contains(&fact_row("Source", "Launchpad / noble-updates")),
            "{text}"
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
        assert_eq!(clip("abcdef", 3), "ab\u{2026}");
        assert_eq!(clip("abcdef", 0), "");
    }

    /// A control character in foreign text is escaped at the boundary and drawn as `␛` in the TUI: no
    /// backslash-hex spelling and no raw control byte reaches the screen, and a printable `[2J`
    /// survives as it stands (docs/spec/tui.md, TUI-3; docs/spec/testing.md, TEST-11).
    #[test]
    fn a_control_character_is_drawn_as_the_placeholder() {
        let escaped = crate::escape::control_free("Lit\u{1b}[2Jhuania");
        assert_eq!(escaped, "Lit\\x1b[2Jhuania");
        let drawn = visible(&escaped);
        assert_eq!(drawn, "Lit\u{241b}[2Jhuania");
        assert!(
            !drawn.chars().any(char::is_control),
            "a control byte survived"
        );
        assert!(
            !drawn.contains("\\x"),
            "the backslash-hex spelling survived"
        );
        // A raw control character is replaced as well, so nothing hands one to the terminal.
        let raw = visible("Lit\u{1b}[2Jhuania");
        assert_eq!(raw, "Lit\u{241b}[2Jhuania");
        assert!(
            !raw.chars().any(char::is_control),
            "a raw control byte survived"
        );
        // Text with nothing escaped is unchanged, a literal `[2J` and a printable `\x41` included.
        assert_eq!(visible("[2J"), "[2J");
        assert_eq!(visible("Lithuania"), "Lithuania");
        assert_eq!(visible("\\x41"), "\\x41");
    }

    /// A fact the run could not learn reads `unknown` and a measurement it never took reads `—`, both
    /// in the quiet role, while an ordinary value is `Body`; the label column is fourteen cells and
    /// one space (docs/spec/tui.md, TUI-3 and TUI-12).
    #[test]
    fn an_unknown_value_is_drawn_in_the_quiet_role() {
        let palette = Palette::new(Depth::True);
        let unknown = fact_line("AS", String::from("unknown"), palette.body(), palette, 60);
        assert_eq!(unknown.spans[0].content, "AS");
        assert_eq!(unknown.spans[1].content, " ".repeat(13));
        assert_eq!(unknown.spans[0].style.fg, palette.quiet().fg);
        assert_eq!(unknown.spans[2].style.fg, palette.quiet().fg);
        let never = fact_line(
            "Behind",
            String::from("\u{2014}"),
            palette.body(),
            palette,
            60,
        );
        assert_eq!(never.spans[2].style.fg, palette.quiet().fg);
        let known = fact_line(
            "AS",
            String::from("AS12929 / Telia"),
            palette.body(),
            palette,
            60,
        );
        assert_eq!(known.spans[2].style.fg, palette.body().fg);
    }

    /// A refused row replaces the panel's facts with `Host`, `Status`, `Reason` and `Selection`, each
    /// a fourteen-cell label and a value, in that order (docs/spec/tui.md, TUI-3).
    #[test]
    fn a_refused_row_names_its_own_four_rows() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        state.move_by(&model, 2);
        let text = render_at(&model, &state, 100, 44);
        let order = [
            fact_row("Host", "gone.example"),
            fact_row("Status", "rejected (404)"),
            fact_row("Reason", "HTTP 404 not found"),
            fact_row("Selection", "not checkable: the probe refused this mirror"),
        ];
        let mut at = 0;
        for needle in order {
            let found = text[at..]
                .find(needle.as_str())
                .unwrap_or_else(|| panic!("{needle} missing after {at}: {text}"));
            at += found + needle.len();
        }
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
        // Wide enough that the inspector sits beside the table, where every fact row and both `Rule`
        // dividers are drawn; the compact form under the table is the title test's subject.
        let text = render_at(&model, &state, 160, 50);
        assert!(text.contains("02 / INSPECTOR"), "{text}");
        let rule = "\u{2500}".repeat(usize::from(INSPECTOR_WIDTH - 2));
        let order = [
            String::from("02 / INSPECTOR"),
            fact_row("URL", "http://mirror.example/ubuntu/"),
            fact_row("Country", "Lithuania"),
            fact_row("IP", "192.0.2.7"),
            fact_row("AS", "AS12929 / Telia"),
            rule.clone(),
            String::from("[ -updates ]   -security"),
            fact_row("Date", "2026-11-12 08:29 UTC"),
            fact_row("Behind", "5m / ranking input"),
            fact_row("Signature", "\u{2713} verified"),
            rule,
            fact_row("Recommendation", "freshest, fastest in tie"),
            fact_row("Source", "Launchpad / noble-updates"),
        ];
        let mut at = 0;
        for needle in &order {
            let found = text[at..]
                .find(needle.as_str())
                .unwrap_or_else(|| panic!("{needle} missing after {at}: {text}"));
            at += found + needle.len();
        }
        // The mockup's field list left these to the plain report; the inspector draws none of them.
        for gone in [
            "scheme:",
            "latency:",
            "throughput:",
            "same as server",
            "redirects to",
            "status: accepted",
            "mirrors:",
        ] {
            assert!(
                !text.contains(gone),
                "{gone} is still in the inspector: {text}"
            );
        }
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
        assert!(text.contains(&fact_row("Country", "Germany")), "{text}");
        assert!(text.contains(&fact_row("IP", "198.51.100.9")), "{text}");
        assert!(
            text.contains(&fact_row("Signature", "unverified (no signature)")),
            "{text}"
        );
        assert!(!text.contains("freshest, fastest in tie"), "{text}");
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
        assert!(text.contains("XXXX"), "{text}");
        assert!(
            text.lines()
                .any(|line| line.contains("XXXX") && line.contains("…│")),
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
        assert!(
            text.contains(&fact_row("Status", "rejected (404)")),
            "{text}"
        );
        assert!(
            text.contains(&fact_row("Reason", "HTTP 404 not found")),
            "{text}"
        );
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
        prepares: usize,
        commits: usize,
        sudo_calls: Cell<usize>,
        plan: Vec<String>,
        warnings: Vec<String>,
        /// What a `commit` refuses with, when the test is about a failed write.
        refusal: Option<Vec<String>>,
        /// What `r` answers, and how many times the run asked for one.
        reprobed: Option<Reprobed>,
        reprobes: usize,
    }

    impl Driver for FakeDriver {
        fn prepare(&mut self, chosen: &[usize]) -> Prepared {
            self.prepared_with = chosen.to_vec();
            self.prepares += 1;
            Prepared::Plan {
                lines: self.plan.clone(),
                warnings: self.warnings.clone(),
            }
        }

        fn commit(&mut self) -> Committed {
            self.commits += 1;
            match &self.refusal {
                Some(lines) => Committed::Refused {
                    lines: lines.clone(),
                    exit: 1,
                },
                None => Committed::Written {
                    lines: vec![String::from("wrote nothing in this test")],
                },
            }
        }

        fn root(&self) -> bool {
            self.root
        }

        fn sudo_line(&self) -> String {
            self.sudo_calls.set(self.sudo_calls.get() + 1);
            String::from("sudo apt-scout --tui")
        }

        fn reprobe(&mut self, work: &mut dyn Reporter) -> Option<Reprobed> {
            self.reprobes += 1;
            // The screen a re-probe draws its work on is the one thing this fake can exercise: the
            // phases it is handed are the first probe's, and a settled line stays (TUI-13).
            work.rewrite(&PhaseLine {
                role: Role::Accent,
                frame: None,
                text: String::from("probing 2 mirrors\u{2026} 1/2"),
            });
            work.settle(&PhaseLine {
                role: Role::Plain,
                frame: None,
                text: String::from("done \u{2014} 1 usable, 1 rejected in 0.2 s"),
            });
            self.reprobed.take()
        }
    }

    fn fake(root: bool) -> FakeDriver {
        FakeDriver {
            root,
            prepared_with: Vec::new(),
            prepares: 0,
            commits: 0,
            sudo_calls: Cell::new(0),
            plan: vec![String::from(
                "  sources.list  http://a.example  ->  http://b.example",
            )],
            warnings: Vec::new(),
            refusal: None,
            reprobed: None,
            reprobes: 0,
        }
    }

    /// One pass is one iteration of `run`'s loop: the draw at `area` (recorded), the same
    /// `post_draw_confirm` call, then — only when that answered `false` — one key from `keys`, with
    /// `unarmed_enter` applied before `route` and the flag cleared the way the loop clears it.
    /// Returns the areas drawn, the sizes passed to `resize`, the area at which the dialog armed,
    /// how many times the driver committed, and the screen the flow ended on. No redraw or arming
    /// rule is repeated here: `continue` is this loop's own, exactly as in `run`.
    #[allow(clippy::too_many_arguments)]
    fn confirm_flow(
        root: bool,
        mut screen: Screen,
        mut area: Rect,
        mut armed: bool,
        queued: &RefCell<VecDeque<Event>>,
        keys: &mut VecDeque<Event>,
        driver: &mut FakeDriver,
        mut resize: impl FnMut(Rect) -> std::io::Result<()>,
    ) -> (Vec<Rect>, Vec<Rect>, Option<Rect>, usize, Screen) {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root,
        };
        let mut state = State::new(&model);
        let mut drawn = Vec::new();
        let mut resized = Vec::new();
        let mut armed_at = None;
        loop {
            drawn.push(area);
            let was_armed = armed;
            if post_draw_confirm(
                &screen,
                &mut area,
                &mut armed,
                || Ok(!queued.borrow().is_empty()),
                || next_event(queued),
                |size| {
                    resized.push(size);
                    resize(size)
                },
            ) {
                continue;
            }
            if armed && !was_armed && armed_at.is_none() {
                armed_at = Some(area);
            }
            let Some(event) = keys.pop_front() else {
                break;
            };
            match event {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    let routed = if unarmed_enter(&screen, key.code, armed) {
                        Route::Stay(screen.clone())
                    } else {
                        route(&screen, key.code, ctrl, &model, &mut state, driver, area)
                    };
                    match routed {
                        Route::Stay(next) => {
                            if opens_confirmation(&screen, &next)
                                || !matches!(next, Screen::Confirm { .. })
                            {
                                armed = false;
                            }
                            screen = next;
                        }
                        Route::Quit => break,
                        Route::Reprobe => {}
                    }
                }
                Event::Resize(width, height) => {
                    area = adopt_area(area, Rect::new(0, 0, width, height), |size| {
                        resized.push(size);
                        resize(size)
                    });
                    armed = false;
                }
                _ => {}
            }
        }
        (drawn, resized, armed_at, driver.commits, screen)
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
            SCREEN,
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

    /// A non-root uid confirms the same plan with `Enter` and writes nothing: the writer is never
    /// called, the screen prints the line that runs the same mode under `sudo`, and the run leaves
    /// with the plain run's exit code for it (docs/spec/tui.md, TUI-7 step 2 and TUI-10).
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
            SCREEN,
        ) {
            Route::Stay(Screen::Result {
                lines,
                exit,
                landed,
            }) => {
                assert_eq!(lines, vec![String::from("sudo apt-scout --tui")]);
                assert_eq!(
                    exit, 3,
                    "a non-root confirmation exits as the plain run does"
                );
                assert!(!landed, "a non-root confirmation wrote nothing");
            }
            _ => panic!("a confirmation must land on the result screen"),
        }
        assert_eq!(
            driver.commits, 0,
            "a non-root run must never reach the writer"
        );
    }

    /// A physically held `Enter` that opened the dialog is drained before the dialog can confirm:
    /// the presses that queued while the confirmation frame was drawn are discarded, so only a
    /// fresh `Enter` after the dialog armed writes (docs/spec/tui.md, TUI-10).
    #[test]
    fn a_held_enter_that_opened_the_dialog_is_drained_before_it_can_confirm() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        // The press that opens the dialog...
        let opened = match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(screen @ Screen::Confirm { .. }) => screen,
            _ => panic!("Enter on the table must open the confirmation"),
        };
        // ...and two more from the same held key, which is what autorepeat queues while the
        // confirmation frame is drawn.
        let queued = RefCell::new(VecDeque::from([
            press(KeyCode::Enter),
            press(KeyCode::Enter),
        ]));
        let mut no_keys = VecDeque::new();
        let (drawn, _, armed_at, commits, screen) = confirm_flow(
            true,
            opened,
            SCREEN,
            false,
            &queued,
            &mut no_keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(drawn, vec![SCREEN], "the dialog redrew for an empty drain");
        assert!(
            queued.borrow().is_empty(),
            "a queued repeat survived the arming drain"
        );
        assert_eq!(commits, 0, "a queued Enter confirmed the dialog it opened");
        assert_eq!(
            armed_at,
            Some(SCREEN),
            "the dialog armed only after the drain"
        );
        assert_eq!(screen_name(&screen), "the confirmation");
        // `y` and `Ctrl-y` remain inert on the dialog...
        for (code, ctrl) in [(KeyCode::Char('y'), false), (KeyCode::Char('y'), true)] {
            match route(&screen, code, ctrl, &model, &mut state, &mut driver, SCREEN) {
                Route::Stay(next) => {
                    assert_eq!(screen_name(&next), "the confirmation");
                    assert_eq!(driver.commits, 0, "{code:?} confirmed the dialog");
                }
                _ => panic!("{code:?} left the confirmation"),
            }
        }
        // ...and one fresh `Enter` on the armed dialog writes exactly once.
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(next) => assert_eq!(screen_name(&next), "the result"),
            _ => panic!("a fresh Enter on the armed dialog must confirm it"),
        }
        assert_eq!(driver.commits, 1);
    }

    /// `Enter` is the one key that writes, and it writes once: a second `Enter` on the result
    /// screen quits, and `Enter` on the table only opens the dialog (docs/spec/tui.md, TUI-6, TUI-7,
    /// TUI-9 and TUI-10). `y` is inert on every screen, the dialog included.
    #[test]
    fn enter_in_the_confirmation_writes_once() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let confirm = Screen::Confirm {
            lines: vec![String::from("a plan")],
        };
        let result = match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(screen @ Screen::Result { .. }) => screen,
            _ => panic!("Enter on the confirmation must land on the result screen"),
        };
        assert_eq!(
            driver.commits, 1,
            "Enter must reach the writer exactly once"
        );
        match route(
            &result,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Quit => {}
            _ => panic!("a second Enter on the result screen must quit"),
        }
        assert_eq!(driver.commits, 1, "Enter on the result screen wrote again");
        // `y` anywhere else is not a confirmation: the table, the warnings, the dialog and the
        // result screen each ignore it, and the screen they end on is the screen they were on.
        let elsewhere = [
            Screen::Table,
            Screen::Warnings {
                lines: driver.plan.clone(),
                warnings: vec![String::from("mirror.example is served over http")],
            },
            confirm,
            result,
        ];
        for screen in &elsewhere {
            match route(
                screen,
                KeyCode::Char('y'),
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(next) => assert_eq!(screen_name(&next), screen_name(screen)),
                _ => panic!("y left {}", screen_name(screen)),
            }
        }
        assert_eq!(driver.commits, 1, "y outside the confirmation wrote again");
        // `Enter` on the table only opens the dialog; it writes nothing on its own.
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Enter on the table must open the confirmation"),
        }
        assert_eq!(driver.commits, 1, "Enter on the table wrote a plan");
    }

    /// A failed write's screen carries the writer's own sentence, and the run does not claim a write
    /// landed (docs/spec/tui.md, TUI-8).
    #[test]
    fn a_refused_write_is_never_a_landed_write() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let sentence = String::from(
            "cannot write /etc/apt/sources.list.d/ubuntu.sources: it changed while this run was \
             writing: the device or inode changed. This run had already changed \
             sources.list.d/system-security.sources before this failure, and those changes stand",
        );
        driver.refusal = Some(vec![sentence.clone()]);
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
            SCREEN,
        ) {
            Route::Stay(Screen::Result {
                lines,
                exit,
                landed,
            }) => {
                assert_eq!(lines, vec![sentence.clone()]);
                assert_eq!(exit, 1);
                assert!(!landed, "a refused write must not report a landed write");
            }
            _ => panic!("a refused write must land on the result screen"),
        }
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
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { lines }) => {
                assert_eq!(lines, vec![String::from("a plan")])
            }
            _ => panic!("Space on the confirmation must change nothing"),
        }
        assert_eq!(state.checked, checked_before);
    }

    /// The name of a screen, for a test that has to say which one it ended on: `Screen` holds plan
    /// lines and is deliberately not printed as a whole.
    fn screen_name(screen: &Screen) -> &'static str {
        match screen {
            Screen::Table => "the table",
            Screen::Help => "the help",
            Screen::Warnings { .. } => "the warnings",
            Screen::Confirm { .. } => "the confirmation",
            Screen::Quit { .. } => "the quit question",
            Screen::Result { .. } => "the result",
        }
    }

    /// A dialog acts only on the keys its footer names: `r`, `?`, `Space` and `y` leave every dialog
    /// where it is, because a plan built once may not change under the key that confirms it and `y`
    /// confirms nothing (docs/spec/tui.md, TUI-6 and TUI-10).
    #[test]
    fn no_dialog_acts_on_a_key_its_footer_does_not_name() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let checked_before = state.checked.clone();
        let lines = vec![String::from("a plan")];
        let dialogs = [
            Screen::Warnings {
                lines: lines.clone(),
                warnings: vec![String::from("http only")],
            },
            Screen::Confirm {
                lines: lines.clone(),
            },
            Screen::Quit {
                lines: lines.clone(),
            },
            Screen::Result {
                lines: lines.clone(),
                exit: 0,
                landed: true,
            },
        ];
        for dialog in &dialogs {
            for key in [
                KeyCode::Char('r'),
                KeyCode::Char('?'),
                KeyCode::Char(' '),
                KeyCode::Char('y'),
            ] {
                match route(dialog, key, false, &model, &mut state, &mut driver, SCREEN) {
                    Route::Stay(next) => assert_eq!(
                        screen_name(&next),
                        screen_name(dialog),
                        "{key:?} left {}",
                        screen_name(dialog)
                    ),
                    _ => panic!("{key:?} left {}", screen_name(dialog)),
                }
            }
        }
        assert_eq!(driver.reprobes, 0, "a dialog started a re-probe");
        assert_eq!(driver.prepares, 0, "a dialog built a plan");
        assert_eq!(driver.commits, 0, "a dialog key confirmed a plan");
        assert_eq!(state.checked, checked_before, "a dialog changed a check");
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
                    confirm_keys(true, DialogButton::Ok),
                    Tone::Plan,
                    Buttons::Decision(DialogButton::Ok),
                    Wrap::Flush,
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
        assert!(text.contains("[ OK ]"), "{text}");
        assert!(text.contains("[ Cancel ]"), "{text}");
        assert!(text.contains("Enter write"), "{text}");
        assert!(text.contains("Esc back"), "{text}");
        assert!(
            !text.contains("y write") && !text.contains("y print"),
            "the footer still named `y`: {text}"
        );
    }

    /// The confirmation's bar names `Enter`, the key that writes, and `Esc`, and no `y`: a bar names
    /// only the keys that act (docs/spec/tui.md, TUI-9 and TUI-10).
    #[test]
    fn the_confirmation_bar_names_enter_and_no_y() {
        let ok_root = confirm_keys(true, DialogButton::Ok);
        assert_eq!(
            ok_root,
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter write \u{b7} Esc back"
        );
        assert!(!ok_root.contains('y'), "{ok_root}");
        let ok_non_root = confirm_keys(false, DialogButton::Ok);
        assert_eq!(
            ok_non_root,
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter print sudo line \u{b7} Esc back"
        );
        for root in [true, false] {
            let cancel = confirm_keys(root, DialogButton::Cancel);
            assert_eq!(
                cancel,
                "\u{2190}\u{2192}/Tab focus \u{b7} Enter cancel \u{b7} Esc back"
            );
            assert!(!cancel.contains('y'), "{cancel}");
        }
    }

    /// A non-root run's confirmation promises no write, because `Enter` there prints the `sudo` line
    /// and writes nothing (docs/spec/tui.md, TUI-9 and TUI-10).
    #[test]
    fn the_non_root_confirmation_bar_promises_no_write() {
        for button in [DialogButton::Ok, DialogButton::Cancel] {
            let bar = confirm_keys(false, button);
            assert!(bar.contains("Enter"), "{bar}");
            assert!(bar.contains("Esc back"), "{bar}");
            assert!(
                !bar.contains("write"),
                "a non-root bar promised a write: {bar}"
            );
            assert!(!bar.contains('y'), "{bar}");
        }
        let bar = confirm_keys(false, DialogButton::Ok);
        assert!(bar.contains("sudo"), "{bar}");
    }

    /// Two mirrors whose escaped display URLs collide must stay two rows: checking one prepares its
    /// own index, not the other's (security audit of PR #162 — `control_free` is not injective).
    #[test]
    fn a_colliding_display_url_does_not_check_the_other_row() {
        let entries = vec![
            Entry {
                // The same URL in both rows: a collision the run never produces, and the case this
                // test exists for — one check must still prepare the row it was pressed on.
                url: String::from("http://collide.example/ubuntu/"),
                host: String::from("a.example"),
                country: String::from("LT"),
                latency_ms: 10,
                throughput_bps: 1_000_000,
                lag_secs: 0,
                verified: true,
                recommended: false,
            },
            Entry {
                url: String::from("http://collide.example/ubuntu/"),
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
                as_number: String::from("unknown"),
                as_name: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:29 UTC, 0m lag"),
                updates_date: String::from("2026-11-12 08:29 UTC"),
                updates_behind: String::from("0m"),
                security_text: String::from("no InRelease"),
                security_date: None,
                security_behind: None,
                signature_text: String::from("verified"),
                redirect: None,
            },
            // The same escaped URL for a different row: the collision the string key could not see.
            DetailFacts {
                url: String::from("http://collide.example/ubuntu/"),
                place: String::from("Lithuania"),
                ip: String::from("192.0.2.2"),
                as_label: String::from("unknown"),
                as_number: String::from("unknown"),
                as_name: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:29 UTC, 0m lag"),
                updates_date: String::from("2026-11-12 08:29 UTC"),
                updates_behind: String::from("0m"),
                security_text: String::from("no InRelease"),
                security_date: None,
                security_behind: None,
                signature_text: String::from("verified"),
                redirect: None,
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
            SCREEN,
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
            SCREEN,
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
            SCREEN,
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
            SCREEN,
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
            .draw(|frame| draw(frame, model, state, screen, &info(), Palette::off()))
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
            .draw(|frame| draw(frame, &model, &state, &Screen::Table, &info(), palette))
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
            .draw(|frame| draw(frame, &model, &state, &Screen::Table, &info(), palette))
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

    /// The buffer a frame drew, for the tests that read cells rather than text.
    fn buffer_of(
        width: u16,
        height: u16,
        screen: &Screen,
        model: &Model<'_>,
        state: &State,
        palette: Palette,
    ) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, model, state, screen, &info(), palette))
            .expect("draw");
        terminal.backend().buffer().clone()
    }

    /// `Mint` marks the recommended row and the verified signature and nothing else: a checked box is
    /// `Body`, a checked mirror that is not recommended is not mint, and the key bar paints none
    /// (docs/spec/tui.md, TUI-12; DESIGN.md, the colour table).
    #[test]
    fn mint_marks_only_the_recommended_row_and_the_verified_signature() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        // A second, non-recommended mirror boxed too: checked is not recommended.
        if let Some(id) = model.id_of(1) {
            state.checked.insert(id);
        }
        let palette = Palette::new(Depth::True);
        let buffer = buffer_of(80, 24, &Screen::Table, &model, &state, palette);
        let mint = Token::Mint.colour(Depth::True).expect("mint");
        let mut minted: Vec<String> = Vec::new();
        for y in 0..buffer.area.height {
            let painted = (0..buffer.area.width).any(|x| buffer[(x, y)].fg == mint);
            if painted {
                let row: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                minted.push(row);
            }
        }
        assert!(
            minted.iter().all(|row| {
                row.contains("mirror.example")
                    || row.contains("\u{2713} verified")
                    || row.contains(fact_row("Recommendation", "freshest, fastest in tie").as_str())
            }),
            "Mint leaked past the recommended row and the verified signature: {minted:?}"
        );
        assert!(
            minted.iter().any(|row| row.contains("mirror.example")),
            "the recommended row is not mint: {minted:?}"
        );
        assert!(
            minted.iter().any(|row| row.contains("\u{2713} verified")),
            "the verified signature is not mint: {minted:?}"
        );
        assert!(
            minted
                .iter()
                .any(|row| row.contains(&fact_row("Recommendation", "freshest, fastest in tie"))),
            "the recommendation value is not mint: {minted:?}"
        );
        // The ticked box on the non-recommended row is `Body` bold, and the key bar is the one
        // inverted band in `Orange` on `Canvas`.
        let slow = (0..buffer.area.height)
            .find(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, *y)].symbol())
                    .collect::<String>()
                    .contains("slow.example")
            })
            .expect("the second row is on the screen");
        let ticked = (0..buffer.area.width)
            .find(|x| buffer[(*x, slow)].symbol() == "x")
            .expect("the second row carries a ticked box");
        assert_eq!(
            buffer[(ticked, slow)].fg,
            Token::Body.colour(Depth::True).expect("body"),
            "a checked box is Body, never Mint"
        );
        let bar = buffer.area.height - 1;
        assert!(
            !(0..buffer.area.width).any(|x| buffer[(x, bar)].fg == mint),
            "the key bar carries Mint"
        );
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
            .draw(|frame| draw(frame, model, &state, screen, &info(), palette))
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
            .draw(|frame| draw(frame, model, &state, screen, &info(), palette))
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
            .draw(|frame| {
                draw(
                    frame,
                    &model,
                    &state,
                    &Screen::Table,
                    &info(),
                    Palette::off(),
                )
            })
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
                assert_eq!(
                    cell.bg,
                    ratatui::style::Color::Reset,
                    "a cell was filled with the palette off at {x},{y}"
                );
                let allowed = ratatui::style::Modifier::REVERSED;
                let extra = cell.modifier.difference(allowed);
                assert!(
                    extra.is_empty(),
                    "a modifier survived the palette off at {x},{y}: {extra:?}"
                );
            }
        }

        // Every dialog with the palette off: no colour and no modifier but `REVERSED` anywhere,
        // and the focus mark stays in the glyphs (docs/spec/tui.md, TUI-12 and TUI-16).
        let plan = vec![String::from("a plan")];
        let dialogs = [
            (" Help ", Screen::Help),
            (
                " Apply changes? ",
                Screen::Confirm {
                    lines: plan.clone(),
                },
            ),
            (
                " Before you confirm ",
                Screen::Warnings {
                    lines: plan.clone(),
                    warnings: vec![String::from("http only")],
                },
            ),
            (
                " Quit? ",
                Screen::Quit {
                    lines: vec![String::from(
                        "the selection changed; nothing has been written",
                    )],
                },
            ),
            (
                " Result ",
                Screen::Result {
                    lines: vec![String::from("nothing was written")],
                    exit: 1,
                    landed: false,
                },
            ),
        ];
        for (title, screen) in &dialogs {
            for button in [DialogButton::Ok, DialogButton::Cancel] {
                let mut dialog_state = State::new(&model);
                dialog_state.dialog_button = button;
                let buffer = buffer_of(100, 40, screen, &model, &dialog_state, Palette::off());
                let text = frame_text(100, 40, screen, &model, &dialog_state);
                let rows = content_rows(&text, title);
                let token = match screen {
                    Screen::Help | Screen::Result { .. } => "\u{25b8} [ Close ]",
                    _ if button == DialogButton::Ok => "\u{25b8} [ OK ]",
                    _ => "\u{25b8} [ Cancel ]",
                };
                assert!(
                    rows.iter().any(|row| row.contains(token)),
                    "{title} ({button:?}): the focus mark {token} is not in the glyphs: {text}"
                );
                for y in 0..buffer.area.height {
                    for x in 0..buffer.area.width {
                        let cell = &buffer[(x, y)];
                        assert_eq!(
                            cell.fg,
                            ratatui::style::Color::Reset,
                            "{title} ({button:?}): fg painted at {x},{y}"
                        );
                        assert_eq!(
                            cell.bg,
                            ratatui::style::Color::Reset,
                            "{title} ({button:?}): bg painted at {x},{y}"
                        );
                        let extra = cell.modifier.difference(ratatui::style::Modifier::REVERSED);
                        assert!(
                            extra.is_empty(),
                            "{title} ({button:?}): modifier {extra:?} at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    /// A line the live screen is handed is escaped where the screen takes it, so a hostile host
    /// cannot reach the terminal even if a caller forgot (security pass on #170). Only the text is
    /// escaped: the role and the frame are the run's own, and escaping them is what once turned the
    /// app's own colour into visible text (docs/spec/tui.md, TUI-13).
    #[test]
    fn the_live_screen_escapes_the_lines_it_is_handed() {
        // The transformation both drawn screens apply, without the terminal: `Live::rewrite`,
        // `Live::settle`, `Working::rewrite` and `Working::settle` all pass through it.
        let hostile = "evil\u{7}.example is served over http";
        let handed = PhaseLine {
            role: Role::Accent,
            frame: Some('⠋'),
            text: hostile.to_string(),
        };
        let clean = escaped(&handed);
        assert!(
            !clean.text.contains('\u{7}'),
            "a control character survived: {:?}",
            clean.text
        );
        assert!(
            clean.text.contains("evil"),
            "the host must still be read: {:?}",
            clean.text
        );
        // The role and the frame cross the boundary exactly as the run handed them over.
        assert_eq!(clean.role, Role::Accent, "the role was rewritten");
        assert_eq!(clean.frame, Some('⠋'), "the frame was rewritten");
        // A settled line is text only, and the notes it lands in are escaped the same way.
        let settled = escaped(&PhaseLine {
            role: Role::Plain,
            frame: None,
            text: hostile.to_string(),
        });
        assert!(!settled.text.contains('\u{7}'), "{:?}", settled.text);
        assert_eq!(settled.frame, None);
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
    /// is the phase's own text (docs/spec/tui.md, TUI-13). The line it reads is plain text: the frame
    /// is a field of its own and no Braille cell at the front of a line is read back out of it.
    #[test]
    fn a_phase_line_is_read_apart_from_its_count() {
        let (stage, done, total) = split_stage("probing 40 mirrors… 12/40");
        assert_eq!(stage, "probing 40 mirrors…");
        assert_eq!((done, total), (12, 40));
        let (stage, done, total) = split_stage("verifying the reference");
        assert_eq!(stage, "verifying the reference");
        assert_eq!((done, total), (0, 0));
        let (stage, done, total) = split_stage("reading 3 sources");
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
                        role: Role::Accent,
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

    /// The spinner turns while the run's animation advances, and it turns in the accent the screen
    /// paints that one cell from its own palette: the glyph the run handed over, not a string it
    /// painted, and the phase text beside it is plain (docs/spec/tui.md, TUI-13).
    #[test]
    fn the_live_screen_turns_the_run_frame_in_the_accent() {
        let notes: Vec<String> = Vec::new();
        let palette = Palette::new(Depth::True);
        let cell_of = |spin: Option<char>, palette: Palette| {
            let backend = TestBackend::new(80, 20);
            let mut terminal = Terminal::new(backend).expect("test terminal");
            terminal
                .draw(|f| {
                    live_frame(
                        f,
                        &LiveView {
                            palette,
                            spin,
                            role: Role::Accent,
                            stage: "probing 40 mirrors… 12/40",
                            done: 12,
                            total: 40,
                            notes: &notes,
                            elapsed: 4,
                        },
                    )
                })
                .expect("draw");
            let buffer = terminal.backend().buffer();
            // The phase row is the one below the bordered title: its first column is the frame cell
            // and its second is the space that keeps the phase text off that cell.
            let mark = buffer[(0, 3)].clone();
            let text = buffer[(2, 3)].clone();
            (mark.symbol().to_string(), mark.fg, text.fg)
        };
        let accent = palette.accent().fg.expect("the accent has a colour");
        let first = cell_of(Some('⠋'), palette);
        let second = cell_of(Some('⠙'), palette);
        assert_eq!(first.0, "⠋", "the frame the run handed over is drawn");
        assert_eq!(second.0, "⠙", "the next frame replaces it");
        assert_ne!(first.0, second.0, "the glyph changes while the run works");
        assert_eq!(first.1, accent, "the frame cell is the accent");
        assert_eq!(
            second.1, accent,
            "the accent does not change with the glyph"
        );
        assert!(
            first.2 != accent,
            "the phase text beside the frame is not the accent: {:?}",
            first.2
        );
        // A line with no frame keeps the static mark, so a finished run does not spin.
        let idle = cell_of(None, palette);
        assert_eq!(idle.0, "▸", "no frame means the static mark");
        assert_eq!(idle.1, accent, "the static mark is the accent too");
        // A role the screen does not paint draws the cell in the terminal's own colour.
        let plain = cell_of(Some('⠋'), Palette::off());
        assert_eq!(plain.0, "⠋");
        assert_eq!(
            plain.1,
            ratatui::style::Color::Reset,
            "no colour means no paint on the frame cell"
        );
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
        // The read-only badge is `Purple` on `Canvas` and the can-write one `Caution` on `Canvas`, the
        // two tokens DESIGN.md's colour table gives them.
        let palette = Palette::new(Depth::True);
        let read_only = super::badge_style(palette, false);
        assert_eq!(
            read_only.bg,
            Some(Token::Purple.colour(Depth::True).expect("purple"))
        );
        assert_eq!(
            read_only.fg,
            Some(Token::Canvas.colour(Depth::True).expect("canvas"))
        );
        let can_write = super::badge_style(palette, true);
        assert_eq!(
            can_write.bg,
            Some(Token::Caution.colour(Depth::True).expect("caution"))
        );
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
        // The badge word is its own label: the last header cell is empty.
        let header = text
            .lines()
            .find(|line| line.contains("VERIFIED") && line.contains("HOST"))
            .expect("the table has a header row");
        assert!(
            !header.contains("REC"),
            "the badge column still carries a header label: {header}"
        );
        // At 200 columns the host cell is wide enough to carry its badge whole on the row.
        let wide = render_at(&model, &state, 200, 40);
        assert!(
            wide.lines().any(|line| line.starts_with('│')
                && line.contains("mirror.example")
                && line.contains("Recommended")),
            "the recommended row lost its badge: {wide}"
        );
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

    /// The frame fixture's own regeneration: `cargo test regenerate_the_frame_fixture -- --ignored`
    /// rewrites `tests/fixtures/tui/table-80x24.txt` from the frame this build draws, so a layout
    /// change is one reviewed diff and never a hand-edited snapshot (DESIGN.md, verification).
    #[test]
    #[ignore = "writes the fixture; run it by hand after an intended layout change"]
    fn regenerate_the_frame_fixture() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = frame_text(80, 24, &Screen::Table, &model, &state);
        std::fs::write("tests/fixtures/tui/table-80x24.txt", text)
            .expect("the frame fixture is writable");
    }

    /// At 80x24 the panel has room for every fact TUI-3 mandates, and the selection is the last of
    /// them: a marker drawn as a content row used to push the last three off the bottom here, and the
    /// fixture above was edited to accept it (review of #180, TUI-1).
    #[test]
    fn the_narrow_panel_counts_the_facts_it_cannot_fit() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        // At 80x24 the panel draws every fact it has: the pocket row folded into its title and the
        // dividers dropped leave room for all nine rows and four table rows (docs/spec/tui.md,
        // TUI-1 and TUI-3).
        let text = render_at(&model, &state, 80, 24);
        assert!(
            !text.contains("\u{2026} more"),
            "the panel counted a fact away at 80x24: {text}"
        );
        for fact in [
            fact_row("URL", "http://mirror.example/ubuntu/"),
            fact_row("Country", "Lithuania"),
            fact_row("IP", "192.0.2.7"),
            fact_row("AS", "AS12929 / Telia"),
            fact_row("Date", "2026-11-12 08:29 UTC"),
            fact_row("Behind", "5m / ranking input"),
            fact_row("Signature", "\u{2713} verified"),
            fact_row("Recommendation", "freshest, fastest in tie"),
            fact_row("Source", "Launchpad / noble-updates"),
        ] {
            assert!(text.contains(&fact), "{fact} is not on the screen: {text}");
        }
        // Shorter than 80x24 the panel cuts at a line boundary and counts what it kept back: six
        // rows above the six the table keeps leave three facts and the mark.
        let short = render_at(&model, &state, 80, 18);
        let lines: Vec<&str> = short.lines().collect();
        let close = lines
            .iter()
            .rposition(|line| line.starts_with('\u{2514}'))
            .expect("the panel has a bottom border");
        let last = lines[close - 1];
        assert!(
            last.starts_with("\u{2502}\u{2026} 6 more"),
            "the panel did not count what it kept back: {last}"
        );
        // With the room, every mandated fact is drawn, in the order TUI-3 states.
        let roomy = render_at(&model, &state, 120, 30);
        let order = [
            fact_row("URL", "http://mirror.example/ubuntu/"),
            fact_row("Country", "Lithuania"),
            fact_row("IP", "192.0.2.7"),
            fact_row("AS", "AS12929 / Telia"),
            String::from("[ -updates ]   -security"),
            fact_row("Date", "2026-11-12 08:29 UTC"),
            fact_row("Behind", "5m / ranking input"),
            fact_row("Signature", "\u{2713} verified"),
            fact_row("Recommendation", "freshest, fastest in tie"),
            fact_row("Source", "Launchpad / noble-updates"),
        ];
        let mut at = 0;
        for fact in &order {
            let found = roomy
                .lines()
                .skip(at)
                .position(|line| line.contains(fact.as_str()))
                .unwrap_or_else(|| panic!("{fact} is missing or out of order: {roomy}"));
            at += found + 1;
        }
    }

    /// At 80x24 the table keeps four ranked rows while the panel draws every fact it has; nothing is
    /// cut down to `… N more` (docs/spec/tui.md, TUI-1).
    #[test]
    fn the_table_keeps_four_ranked_rows_at_80x24() {
        let (entries, facts, rejected) = four_entries();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = render_at(&model, &state, 80, 24);
        for row in [
            "mirror.example",
            "slow.example ?",
            "extra3.example",
            "extra4.example",
        ] {
            assert!(text.contains(row), "{row} fell out of the table: {text}");
        }
        assert!(
            !text.contains("\u{2026} more"),
            "the table or the panel counted a row away: {text}"
        );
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

    /// The inspector's title is `02 / INSPECTOR`, styled like the mirror index, and the pockets sit
    /// on a content row of their own with the active one bracketed (docs/spec/tui.md, TUI-3).
    #[test]
    fn the_inspector_title_reads_02_and_the_pockets_sit_on_their_own_row() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        // Under the table the pocket row folds into the title, so the panel keeps its height for
        // facts (TUI-1, TUI-3).
        let updates = render_at(&model, &state, 92, 26);
        let title = updates
            .lines()
            .find(|line| line.contains("INSPECTOR"))
            .expect("the panel has a title");
        assert!(
            title.contains("02 / INSPECTOR  [ -updates ]   -security"),
            "{title}"
        );
        state.pocket = Pocket::Security;
        let security = render_at(&model, &state, 92, 26);
        let title = security
            .lines()
            .find(|line| line.contains("INSPECTOR"))
            .expect("the panel has a title");
        assert!(
            title.contains("02 / INSPECTOR  -updates   [ -security ]"),
            "the title does not follow the pocket: {title}"
        );
        // Beside the table the title names only the section and the pocket row keeps its own row
        // between the two `Rule` dividers.
        state.pocket = Pocket::Updates;
        let wide = render_at(&model, &state, 160, 50);
        let title = wide
            .lines()
            .find(|line| line.contains("INSPECTOR"))
            .expect("the panel has a title");
        assert!(title.contains("02 / INSPECTOR"), "{title}");
        assert!(
            !title.contains("-updates"),
            "the pocket row did not leave the title beside the table: {title}"
        );
        assert!(
            wide.lines()
                .any(|line| line.contains("\u{2502}[ -updates ]   -security")),
            "the pocket row is not a content line beside the table: {wide}"
        );
    }

    /// The signature row is scoped to the pocket above it: the panel holds the `-updates` proof that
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
        let updates = render_at(&model, &state, 100, 44);
        assert!(
            updates.contains(&fact_row("Signature", "\u{2713} verified")),
            "{updates}"
        );
        state.pocket = Pocket::Security;
        let security = render_at(&model, &state, 100, 44);
        assert!(
            security.contains(&fact_row("Signature", "not measured for -security")),
            "{security}"
        );
        assert!(
            !security.contains("\u{2713}"),
            "the security pocket must carry no tick: {security}"
        );
        // An unverified `-updates` signature prints the reason and no tick.
        let mut unverified = fixture().1;
        unverified[0].signature_text = String::from("unverified (invalid signature)");
        let model = Model {
            entries: &entries,
            facts: &unverified,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let text = render_at(&model, &state, 100, 44);
        assert!(
            text.contains(&fact_row("Signature", "unverified (invalid signature)")),
            "{text}"
        );
        assert!(
            !text.contains("\u{2713}"),
            "a non-verified value got a tick: {text}"
        );

        // ... and the `-security` pocket's absence reads `no InRelease` on its `Date` row, with no
        // `Behind` row at all.
        state.pocket = Pocket::Security;
        let text = render_at(&model, &state, 100, 44);
        assert!(text.contains(&fact_row("Date", "no InRelease")), "{text}");
        assert!(
            !text.contains("Behind"),
            "a pocket with no InRelease carried a lag: {text}"
        );
        assert!(!text.contains("ranking input"), "{text}");
        assert!(
            text.contains(&fact_row("Source", "Launchpad / noble-security")),
            "{text}"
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
            SCREEN,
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
            SCREEN,
        );
        assert_eq!(state.pocket, Pocket::Updates);
    }

    /// A reporter that keeps what it was handed, so a re-probe's work is asserted without a terminal.
    #[derive(Default)]
    struct Recorder {
        lines: Vec<String>,
        settled: Vec<String>,
        clears: usize,
    }

    impl Reporter for Recorder {
        fn rewrite(&mut self, line: &PhaseLine) {
            self.lines.push(line.text.clone());
        }

        fn clear(&mut self) {
            self.clears += 1;
        }

        fn settle(&mut self, line: &PhaseLine) {
            self.settled.push(line.text.clone());
        }
    }

    /// Three ranked mirrors with their facts, so a re-probe test can drop, add and reorder rows
    /// without sharing a fixture with the tests that only draw one frame.
    fn three() -> (Vec<Entry>, Vec<DetailFacts>) {
        let hosts = ["first.example", "second.example", "third.example"];
        let entries = hosts
            .iter()
            .enumerate()
            .map(|(index, host)| Entry {
                url: format!("https://{host}/ubuntu/"),
                host: (*host).to_string(),
                country: String::from("LT"),
                latency_ms: 10 + index as u64,
                throughput_bps: 1_000_000,
                lag_secs: 0,
                verified: true,
                recommended: index == 0,
            })
            .collect();
        let facts = hosts
            .iter()
            .map(|host| DetailFacts {
                url: format!("https://{host}/ubuntu/"),
                place: String::from("Lithuania"),
                ip: String::from("192.0.2.7"),
                as_label: String::from("unknown"),
                as_number: String::from("unknown"),
                as_name: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:29 UTC, 0m lag"),
                updates_date: String::from("2026-11-12 08:29 UTC"),
                updates_behind: String::from("0m"),
                security_text: String::from("no InRelease"),
                security_date: None,
                security_behind: None,
                signature_text: String::from("verified"),
                redirect: None,
            })
            .collect();
        (entries, facts)
    }

    /// The model of one entry list, which the re-probe tests build twice from different answers.
    fn model_of<'a>(entries: &'a [Entry], facts: &'a [DetailFacts]) -> Model<'a> {
        Model {
            entries,
            facts,
            rejected: &[],
            root: false,
        }
    }

    /// A plan too tall to draw in a short terminal, and wide enough that one of its lines wraps: the
    /// two facts TUI-14 hangs on.
    fn tall_plan() -> Vec<String> {
        let url = format!("https://mirror.example/ubuntu/{}", "a".repeat(160));
        let mut lines: Vec<String> = (1..=8)
            .map(|index| format!("  sources.list.d/{index}.list  http://a.example  ->  {url}"))
            .collect();
        lines.push(String::from("  backup: /var/backups/apt-scout/1/MANIFEST"));
        lines
    }

    /// `?` opens the key map TUI-6 states, with its own footer, and it closes on `Enter`, `Esc` or
    /// `?`; `r`, `Space` and `y` do nothing there (docs/spec/tui.md, TUI-6 and TUI-9).
    #[test]
    fn the_help_dialog_shows_the_key_map_and_changes_nothing() {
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
            KeyCode::Char('?'),
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Help) => {}
            _ => panic!("? on the table must open the help"),
        }

        let expected = [
            "Up / Down        move in the focused section",
            "Left / Right     switch pocket, or move between dialog buttons",
            "Tab / Shift+Tab  focus sections, or dialog buttons",
            "Space            check the mirror under the cursor",
            "Enter            activate the focused button; open the plan",
            "Esc              close a dialog, or quit (asks after a change)",
            "r                re-probe the same candidates",
            "?                this help",
            "Insert           add a mirror URL (last milestone)",
            "Delete           remove the highlighted entry (last milestone)",
            "Ctrl-C           restore the terminal and leave",
        ];
        assert_eq!(help_lines().len(), expected.len());
        for line in expected {
            assert!(
                help_lines().iter().any(|entry| entry == line),
                "{line:?} is not one of the help entries"
            );
        }
        assert!(
            help_lines().iter().all(|line| !line.contains("[ Close ]")),
            "the help body names its own button"
        );
        let text = frame_text(100, 30, &Screen::Help, &model, &state);
        for line in expected {
            assert!(
                text.contains(line),
                "{line} is missing from the map: {text}"
            );
        }
        assert!(
            !text.contains("y                write"),
            "the help still offers `y` as the write key: {text}"
        );
        // The box carries its one button where section 3.3 puts it: the row above the footer.
        let rows = content_rows(&text, " Help ");
        let footer = rows.last().expect("the help has a key footer");
        assert_eq!(footer, "Enter close \u{b7} Esc/? close \u{b7} Ctrl-C quit");
        let buttons = rows
            .get(rows.len().saturating_sub(2))
            .expect("the help has a button row");
        assert!(buttons.contains("\u{25b8} [ Close ]"), "{buttons}");

        let checked_before = state.checked.clone();
        let cursor_before = state.cursor;
        for key in [KeyCode::Char('r'), KeyCode::Char(' '), KeyCode::Char('y')] {
            match route(
                &Screen::Help,
                key,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Help) => {}
                _ => panic!("{key:?} must do nothing in the help"),
            }
        }
        assert_eq!(state.checked, checked_before, "the help checked a mirror");
        assert_eq!(state.cursor, cursor_before, "the help moved the cursor");
        assert_eq!(driver.prepares, 0, "the help built a plan");

        for key in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('?')] {
            match route(
                &Screen::Help,
                key,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Table) => {}
                _ => panic!("{key:?} must close the help"),
            }
        }
    }

    /// Every dialog draws as a centred box over the table frame: the box is at most eighty cells and
    /// at most the frame's width less two, the frame stays visible outside it on each side, the key
    /// row sits inside its border, and the confirmation, warnings, result, help and quit all use the
    /// same box (docs/spec/tui.md, TUI-16).
    #[test]
    fn every_dialog_draws_a_centred_box() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let plan = vec![String::from(
            "  sources.list  http://a.example  ->  https://b.example",
        )];
        let screens = [
            (" Help ", Screen::Help),
            (
                " Before you confirm ",
                Screen::Warnings {
                    lines: plan.clone(),
                    warnings: vec![String::from("the mirror is near the lag limit")],
                },
            ),
            (
                " Apply changes? ",
                Screen::Confirm {
                    lines: plan.clone(),
                },
            ),
            (
                " Quit? ",
                Screen::Quit {
                    lines: vec![String::from(
                        "the selection changed; nothing has been written",
                    )],
                },
            ),
            (
                " Result ",
                Screen::Result {
                    lines: vec![String::from("nothing was written")],
                    exit: 1,
                    landed: false,
                },
            ),
        ];
        let (width, height) = (120usize, 40usize);
        for (title, screen) in screens {
            let text = frame_text(width as u16, height as u16, &screen, &model, &state);
            let (top, left, right) = dialog_box(&text, title);
            let box_width = right - left + 1;
            assert_eq!(
                box_width,
                usize::from(super::box_width(width as u16)),
                "{title}: the box is not the seventy-percent width: {text}"
            );
            assert!(
                width - box_width >= 2,
                "{title}: the box is {box_width} cells wide in a {width}-cell frame: {text}"
            );
            let (narrow_width, mid_width) = (80u16, 100u16);
            assert_eq!(
                super::box_width(narrow_width),
                60,
                "the sixty-cell floor did not hold at 80"
            );
            assert_eq!(
                super::box_width(mid_width),
                70,
                "the box is not seventy percent at 100"
            );
            assert_eq!(
                super::box_width(width as u16),
                84,
                "the box is not 84 at 120"
            );
            let before = left;
            let after = width - 1 - right;
            assert!(
                before >= 1 && after >= 1 && before.abs_diff(after) <= 1,
                "{title}: the box is not centred: {before} cells before, {after} after: {text}"
            );
            // The frame behind the box is drawn: the row the box's top border rides carries the
            // table's own border outside the box on each side.
            let cells: Vec<char> = text
                .lines()
                .nth(top)
                .expect("the title row is on the screen")
                .chars()
                .collect();
            assert!(
                cells[..left].iter().any(|cell| *cell != ' '),
                "{title}: nothing of the frame is left of the box: {text}"
            );
            assert!(
                cells[right + 1..].iter().any(|cell| *cell != ' '),
                "{title}: nothing of the frame is right of the box: {text}"
            );
            let rows = dialog_rows(&text, title);
            let box_height = rows.len() + 2;
            let below = height - (top + box_height);
            assert!(
                top.abs_diff(below) <= 1,
                "{title}: the box is not centred vertically: {top} rows above, {below} below: {text}"
            );
            // The key footer is the last row inside the border, never the frame's key bar.
            let footer = rows.last().expect("the box has a key row");
            assert!(
                !footer.is_empty(),
                "{title}: the box has no key row: {text}"
            );
        }
    }

    /// The frame behind a dialog is the table frame drawn again with `Modifier::DIM`: the dim adds no
    /// token and no colour, it leaves the box's own cells at full strength, and a terminal with no
    /// colour gets no dim at all (docs/spec/tui.md, TUI-16 and TUI-12).
    #[test]
    fn the_frame_behind_a_dialog_is_dimmed_and_a_monochrome_one_is_not() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let screen = Screen::Help;
        let palette = Palette::new(Depth::True);
        let text = frame_text(120, 40, &screen, &model, &state);
        let (top, left, _) = dialog_box(&text, " Help ");
        let buffer = buffer_of(120, 40, &screen, &model, &state, palette);
        // The wordmark above the box is the frame's own orange, dimmed.
        let wordmark = &buffer[(1, 0)];
        assert_eq!(
            wordmark.fg,
            Token::Orange.colour(Depth::True).expect("orange")
        );
        assert!(
            wordmark.modifier.contains(ratatui::style::Modifier::DIM),
            "the frame behind the box is not dimmed: {wordmark:?}"
        );
        // The box's border and its content are not dimmed.
        let corner = &buffer[(left as u16, top as u16)];
        assert_eq!(
            corner.fg,
            Token::Purple.colour(Depth::True).expect("purple")
        );
        assert!(
            !corner.modifier.contains(ratatui::style::Modifier::DIM),
            "the box itself is dimmed: {corner:?}"
        );
        let footer = &buffer[(left as u16 + 2, top as u16 + 1)];
        assert!(
            !footer.modifier.contains(ratatui::style::Modifier::DIM),
            "the box's content is dimmed: {footer:?}"
        );
        // No colour depth, no dim: `--no-color` gives every cell the terminal default style.
        let off = buffer_of(120, 40, &screen, &model, &state, Palette::off());
        for y in 0..off.area.height {
            for x in 0..off.area.width {
                assert!(
                    !off[(x, y)].modifier.contains(ratatui::style::Modifier::DIM),
                    "a monochrome screen dimmed a cell at ({x}, {y})"
                );
            }
        }
    }

    /// `Tab` and `Shift+Tab` cycle the three sections, the focused one carries a mark that survives a
    /// terminal without colour, and the footer names that section's keys
    /// (docs/spec/tui.md, TUI-6 and TUI-12).
    #[test]
    fn tab_cycles_focus_and_the_footer_keeps_one_order() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        // No colour anywhere: the mark, not a tint, is what says where the keys act (TUI-12).
        let table = render_at(&model, &state, 80, 24);
        assert!(table.contains("\u{25b8} 01 / MIRROR INDEX"), "{table}");
        assert!(table.contains("Enter plan"), "{table}");
        assert!(table.contains("q/Esc quit"), "{table}");

        for (key, expected) in [
            (KeyCode::Tab, Focus::Detail),
            (KeyCode::Tab, Focus::Buttons),
            (KeyCode::Tab, Focus::Table),
        ] {
            match route(
                &Screen::Table,
                key,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Table) => assert_eq!(state.focus, expected),
                _ => panic!("Tab must stay on the table"),
            }
        }
        // Shift+Tab walks the cycle the other way: `BackTab` is what a terminal sends for it.
        match route(
            &Screen::Table,
            KeyCode::BackTab,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Table) => assert_eq!(state.focus, Focus::Buttons),
            _ => panic!("Shift+Tab must stay on the table"),
        }

        // On the detail panel the marker moves to the inspector's title and the key bar keeps its
        // one fixed order, so it names no section's private keys.
        state.focus = Focus::Detail;
        let detail = render_at(&model, &state, 80, 24);
        assert!(detail.contains("\u{25b8} 02 / INSPECTOR"), "{detail}");
        assert!(!detail.contains("\u{25b8} 01 / MIRROR INDEX"), "{detail}");
        assert!(
            detail.contains("Space check \u{b7} Enter plan \u{b7} r probe"),
            "{detail}"
        );

        // On the buttons the bar itself is the marked section.
        state.focus = Focus::Buttons;
        let buttons = render_at(&model, &state, 80, 24);
        assert!(
            buttons.contains("\u{25b8} \u{2191}\u{2193} move"),
            "{buttons}"
        );
        assert!(buttons.contains("q/Esc quit"), "{buttons}");
        assert!(!buttons.contains("\u{25b8} 02 / INSPECTOR"), "{buttons}");
    }

    /// A re-probe keeps a check only where the new result still ranks that mirror: the check survives
    /// a reordering by identity, a dropped or refused mirror loses it, and no other row inherits it
    /// (docs/spec/tui.md, TUI-15; ADR-0016).
    #[test]
    fn a_re_probe_keeps_only_the_checks_the_new_result_still_ranks() {
        let (entries, facts) = three();
        let model = model_of(&entries, &facts);
        let mut state = State::new(&model);
        state.move_by(&model, 1);
        state.toggle(&model);
        assert_eq!(
            state.checked.len(),
            2,
            "the recommended mirror and one more"
        );

        // The new result reorders the table and drops `second.example`, whose check must not move to
        // the row that took its index.
        let (mut reordered, _) = three();
        reordered.swap(0, 2);
        reordered.retain(|entry| !entry.host.starts_with("second"));
        reordered[0].recommended = false;
        let mut next_facts: Vec<DetailFacts> = reordered
            .iter()
            .map(|entry| DetailFacts {
                url: entry.url.clone(),
                place: String::from("Lithuania"),
                ip: String::from("192.0.2.7"),
                as_label: String::from("unknown"),
                as_number: String::from("unknown"),
                as_name: String::from("unknown"),
                updates_text: String::from("2026-11-12 08:29 UTC, 0m lag"),
                updates_date: String::from("2026-11-12 08:29 UTC"),
                updates_behind: String::from("0m"),
                security_text: String::from("no InRelease"),
                security_date: None,
                security_behind: None,
                signature_text: String::from("verified"),
                redirect: None,
            })
            .collect();
        next_facts.truncate(reordered.len());
        let next = model_of(&reordered, &next_facts);
        state.rebuild(&next);

        assert_eq!(
            state.cursor,
            Some(0),
            "the rebuilt table starts at its first row"
        );
        assert!(
            state.is_checked(&next, 1),
            "the surviving mirror lost its check"
        );
        assert!(
            !state.is_checked(&next, 0) && !state.is_checked(&next, 2),
            "a row inherited a check from a mirror the result dropped"
        );
        assert_eq!(state.checked.len(), 1);

        // A result that ranks nothing leaves nothing checked: no row may inherit the last check.
        let empty: Vec<Entry> = Vec::new();
        let empty_facts: Vec<DetailFacts> = Vec::new();
        let gone = model_of(&empty, &empty_facts);
        state.rebuild(&gone);
        assert!(state.checked.is_empty(), "a dropped mirror kept its check");
        assert_eq!(state.cursor, None);
    }

    /// A plan built before a re-probe is gone, and the first `Enter` after one builds the new plan and
    /// writes nothing (docs/spec/tui.md, TUI-15; ADR-0016).
    #[test]
    fn the_first_enter_after_a_re_probe_builds_the_new_plan_and_writes_nothing() {
        let (entries, facts) = three();
        let model = model_of(&entries, &facts);
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let mut recorder = Recorder::default();

        // A plan built before the re-probe.
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Enter on the table must open the confirmation"),
        }
        assert_eq!(driver.prepares, 1);
        route(
            &Screen::Confirm {
                lines: driver.plan.clone(),
            },
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        );

        // `r` probes again; the answer below is the new ranking.
        match route(
            &Screen::Table,
            KeyCode::Char('r'),
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Reprobe => {}
            _ => panic!("r on the table must ask for a re-probe"),
        }
        let (again_entries, again_facts) = three();
        driver.reprobed = Some(Reprobed {
            entries: again_entries,
            facts: again_facts,
            rejected: Vec::new(),
        });
        let answer = driver.reprobe(&mut recorder);
        assert_eq!(driver.reprobes, 1);
        // The driver was handed the screen to draw on, and it drew there (TUI-13's phases).
        assert!(
            recorder
                .lines
                .iter()
                .any(|line| line.contains("probing 2 mirrors")),
            "the re-probe reported nothing: {:?}",
            recorder.lines
        );
        assert!(
            recorder.settled.iter().any(|line| line.contains("done")),
            "the re-probe left no settled line: {:?}",
            recorder.settled
        );
        let installed = install_reprobe(&Screen::Table, &mut state, answer);
        assert!(installed.is_some(), "the answer must replace the model");

        // The first Enter after it reviews the rebuilt table and writes nothing.
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Enter after a re-probe must show the new plan"),
        }
        assert_eq!(driver.prepares, 2, "the new plan was built, not reused");
        assert_eq!(driver.commits, 0, "a key confirmed a plan nobody saw");
    }

    /// A result that arrives after the run has left the table is discarded rather than merged
    /// (docs/spec/tui.md, TUI-15).
    #[test]
    fn a_result_that_arrives_after_the_run_left_the_table_is_discarded() {
        let (entries, facts) = three();
        let model = model_of(&entries, &facts);
        let mut state = State::new(&model);
        let checked_before = state.checked.clone();
        let cursor_before = state.cursor;
        let (again_entries, again_facts) = three();
        let answer = Reprobed {
            entries: again_entries,
            facts: again_facts,
            rejected: Vec::new(),
        };
        let dialog = Screen::Confirm {
            lines: vec![String::from("a plan")],
        };
        assert!(
            install_reprobe(&dialog, &mut state, Some(answer)).is_none(),
            "a result that arrives on a dialog was merged"
        );
        assert_eq!(state.checked, checked_before);
        assert_eq!(state.cursor, cursor_before);
    }

    /// A key press as the terminal reports it: the kind of event a drain throws away.
    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// The `read` half of a drain over a queue the test owns: the next event, or the error a terminal
    /// with nothing to hand over reports.
    fn next_event(queue: &RefCell<VecDeque<Event>>) -> std::io::Result<Event> {
        queue
            .borrow_mut()
            .pop_front()
            .ok_or_else(|| std::io::Error::other("nothing queued"))
    }

    /// Keys the terminal queued while the run worked are dropped: they were aimed at a screen that no
    /// longer exists, so no queued keystroke can confirm a plan nobody saw (TUI-15, ADR-0016).
    #[test]
    fn the_keys_queued_while_the_run_worked_are_dropped() {
        // Three keys arrived while the run was probing: the run takes all three and acts on none.
        let queued = RefCell::new(VecDeque::from([
            press(KeyCode::Char('a')),
            press(KeyCode::Char('b')),
            press(KeyCode::Char('c')),
        ]));
        let mut area = SCREEN;
        drain_queued(
            || Ok(!queued.borrow().is_empty()),
            || next_event(&queued),
            &mut area,
        );
        assert!(
            queued.borrow().is_empty(),
            "a queued key survived the re-probe"
        );
        assert_eq!(area, SCREEN, "a key moved the measurement of the terminal");
        // An empty queue takes nothing, so the next key is the user's own and is not lost.
        let after = Cell::new(0usize);
        drain_queued(
            || Ok(false),
            || {
                after.set(after.get() + 1);
                Ok(press(KeyCode::Char('x')))
            },
            &mut area,
        );
        assert_eq!(after.get(), 0);
    }

    /// A terminal that keeps reporting an event it cannot hand over cannot hold the run in the drain:
    /// the loop is bounded, so a flood ends at that bound instead of never.
    #[test]
    fn a_flood_of_queued_events_cannot_hold_the_drain_open() {
        let taken = Cell::new(0usize);
        let mut area = SCREEN;
        let outcome = drain_queued(
            || Ok(true),
            || {
                taken.set(taken.get() + 1);
                Ok(press(KeyCode::Char('a')))
            },
            &mut area,
        );
        assert_eq!(taken.get(), DRAIN_LIMIT, "the drain read past its bound");
        assert_eq!(
            outcome,
            (Drain::Bound, false),
            "a flood read as a clean drain"
        );
        assert_eq!(area, SCREEN);
    }

    /// A terminal that cannot answer ends the drain rather than being read as an empty queue: a poll
    /// error reads nothing, and a read error is not retried — trying again would fail the same way and
    /// is how a `while` over a wedged terminal never returns (TUI-15). What such a residue can still
    /// do is one `Enter` on the rebuilt table, and `open_plan` only opens a plan.
    #[test]
    fn the_drain_stops_where_the_terminal_cannot_answer() {
        let mut area = SCREEN;
        let read = Cell::new(0usize);
        assert_eq!(
            drain_queued(
                || Err(std::io::Error::other("poll failed")),
                || {
                    read.set(read.get() + 1);
                    Ok(press(KeyCode::Char('a')))
                },
                &mut area,
            ),
            (Drain::Failed, false),
            "a poll error read as a clean drain"
        );
        assert_eq!(read.get(), 0, "a poll error was read past");

        // `poll` keeps promising an event and `read` keeps failing: one attempt is all the run may
        // spend, and the measurement stays where it was.
        let reads = Cell::new(0usize);
        assert_eq!(
            drain_queued(
                || Ok(true),
                || {
                    reads.set(reads.get() + 1);
                    Err(std::io::Error::other("read failed"))
                },
                &mut area,
            ),
            (Drain::Failed, false),
            "a read error read as a clean drain"
        );
        assert_eq!(reads.get(), 1, "the drain kept reading after an error");
        assert_eq!(area, SCREEN);
    }

    /// A confirmation dialog with a plan, for the tests that only need the screen's shape.
    fn confirm_screen() -> Screen {
        Screen::Confirm {
            lines: vec![String::from("a plan")],
        }
    }

    /// The transition that opens the dialog is the one that drains for it: `Table` and `Warnings`
    /// open it, and no move out of or within the confirmation is an opening (docs/spec/tui.md,
    /// TUI-10).
    #[test]
    fn opening_the_confirmation_is_the_one_transition_that_drains() {
        let confirm = confirm_screen();
        let warnings = Screen::Warnings {
            lines: vec![String::from("a plan")],
            warnings: vec![String::from("http only")],
        };
        let result = Screen::Result {
            lines: vec![String::from("a plan")],
            exit: 0,
            landed: true,
        };
        assert!(opens_confirmation(&Screen::Table, &confirm));
        assert!(opens_confirmation(&warnings, &confirm));
        assert!(!opens_confirmation(&confirm, &confirm));
        assert!(!opens_confirmation(&confirm, &Screen::Table));
        assert!(!opens_confirmation(&Screen::Table, &warnings));
        assert!(!opens_confirmation(&Screen::Table, &Screen::Help));
        assert!(!opens_confirmation(&confirm, &result));
    }

    /// The post-draw step arms the dialog on an empty drain and nothing else: a screen other than
    /// the confirmation or an already-armed dialog is left untouched, and a bounded or failed drain
    /// leaves it unarmed (docs/spec/tui.md, TUI-10).
    #[test]
    fn post_draw_confirm_arms_only_on_an_empty_queue_with_no_resize() {
        let confirm = confirm_screen();
        let empty = RefCell::new(VecDeque::new());
        let mut area = SCREEN;
        let mut armed = false;
        assert!(!post_draw_confirm(
            &Screen::Table,
            &mut area,
            &mut armed,
            || Ok(!empty.borrow().is_empty()),
            || next_event(&empty),
            |_| Ok(()),
        ));
        assert!(
            !armed,
            "a screen other than the confirmation armed the dialog"
        );
        assert_eq!(area, SCREEN);

        // An already-armed dialog is not drained again and keeps its arm.
        let resize = RefCell::new(VecDeque::from([Event::Resize(80, 12)]));
        let mut armed = true;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Ok(!resize.borrow().is_empty()),
            || next_event(&resize),
            |_| Ok(()),
        ));
        assert!(armed, "an armed dialog was disarmed by the post-draw step");
        assert_eq!(area, SCREEN, "an armed dialog redrew for a resize");
        assert_eq!(
            resize.borrow().len(),
            1,
            "an armed dialog drained the queue"
        );

        // A clean empty drain arms.
        let mut armed = false;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Ok(false),
            || Err(std::io::Error::other("empty")),
            |_| Ok(()),
        ));
        assert!(armed, "an empty drain did not arm the dialog");
        assert_eq!(area, SCREEN);

        // A bounded drain leaves the dialog unarmed and answers `false`.
        let mut armed = false;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Ok(true),
            || Ok(press(KeyCode::Char('a'))),
            |_| Ok(()),
        ));
        assert!(!armed, "a bounded drain armed the dialog");

        // A failed drain leaves the dialog unarmed and answers `false`.
        let mut armed = false;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Err(std::io::Error::other("poll failed")),
            || Err(std::io::Error::other("read failed")),
            |_| Ok(()),
        ));
        assert!(!armed, "a failed drain armed the dialog");
    }

    /// An `Enter` that arrived while the confirmation frame was being drawn is one of the events
    /// the arming drain consumes: the drain then observes an empty queue and arms, and only a
    /// fresh `Enter` after that writes (docs/spec/tui.md, TUI-10).
    #[test]
    fn an_enter_arriving_while_the_dialog_is_drawn_is_discarded() {
        let confirm = confirm_screen();
        let queued = RefCell::new(VecDeque::from([press(KeyCode::Enter)]));
        let mut area = SCREEN;
        let mut armed = false;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Ok(!queued.borrow().is_empty()),
            || next_event(&queued),
            |_| Ok(()),
        ));
        assert!(
            queued.borrow().is_empty(),
            "the during-draw Enter survived the arming drain"
        );
        assert!(armed, "the clean drain did not arm the dialog");

        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            area,
        ) {
            Route::Stay(next) => assert_eq!(screen_name(&next), "the result"),
            _ => panic!("a fresh Enter on the armed dialog must confirm it"),
        }
        assert_eq!(driver.commits, 1, "the fresh Enter did not commit once");
    }

    /// Event 65 of a flood is read by the blocking read while the dialog is still unarmed after a
    /// bounded drain, so it confirms nothing; only a later, fresh `Enter` after a clean drain arms
    /// and writes (docs/spec/tui.md, TUI-10).
    #[test]
    fn event_sixty_five_keeps_the_dialog_unarmed_and_confirms_nothing() {
        let confirm = confirm_screen();
        let queued = RefCell::new(
            (0..DRAIN_LIMIT)
                .map(|_| press(KeyCode::Char('a')))
                .collect::<VecDeque<_>>(),
        );
        // Event 65 is the one the blocking read takes after the drain hit its bound.
        let mut keys = VecDeque::from([press(KeyCode::Enter)]);
        let mut driver = fake(true);
        let (drawn, _, armed_at, commits, screen) = confirm_flow(
            true,
            confirm,
            SCREEN,
            false,
            &queued,
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(drawn, vec![SCREEN, SCREEN]);
        assert_eq!(
            commits, 0,
            "the 65th event confirmed a dialog that was never armed"
        );
        assert_eq!(
            armed_at,
            Some(SCREEN),
            "the clean drain after the bound must arm the dialog"
        );
        assert_eq!(screen_name(&screen), "the confirmation");
        assert_eq!(driver.commits, 0);

        // One later, fresh `Enter` on the armed dialog commits once.
        let mut fresh = VecDeque::from([press(KeyCode::Enter)]);
        let (_, _, _, commits, screen) = confirm_flow(
            true,
            screen,
            SCREEN,
            true,
            &RefCell::new(VecDeque::new()),
            &mut fresh,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(commits, 1, "a fresh Enter on the armed dialog must commit");
        assert_eq!(screen_name(&screen), "the result");
    }

    /// A terminal that cannot answer leaves the dialog unarmed and confirms nothing: the failed
    /// drain answers `false`, an `Enter` read now commits nothing, and a clean drain afterwards arms
    /// it so a fresh `Enter` commits once (docs/spec/tui.md, TUI-10; TUI-15).
    #[test]
    fn a_poll_or_read_error_during_the_arming_drain_fails_closed() {
        let confirm = confirm_screen();
        for poll_failed in [true, false] {
            let mut area = SCREEN;
            let mut armed = false;
            let answer = if poll_failed {
                post_draw_confirm(
                    &confirm,
                    &mut area,
                    &mut armed,
                    || Err(std::io::Error::other("poll failed")),
                    || panic!("a poll error must not be read past"),
                    |_| panic!("a failed drain must not resize"),
                )
            } else {
                post_draw_confirm(
                    &confirm,
                    &mut area,
                    &mut armed,
                    || Ok(true),
                    || Err(std::io::Error::other("read failed")),
                    |_| panic!("a failed drain must not resize"),
                )
            };
            assert!(!answer, "a failed drain asked for a redraw");
            assert!(!armed, "a failed drain armed the dialog");

            // The dialog is unarmed, so the loop's key arm consumes the next `Enter` through
            // `unarmed_enter` and never calls `route`.
            assert!(unarmed_enter(&confirm, KeyCode::Enter, armed));
            let (entries, facts, rejected) = fixture();
            let model = Model {
                entries: &entries,
                facts: &facts,
                rejected: &rejected,
                root: true,
            };
            let mut state = State::new(&model);
            let mut driver = fake(true);
            let routed = if unarmed_enter(&confirm, KeyCode::Enter, armed) {
                None
            } else {
                Some(route(
                    &confirm,
                    KeyCode::Enter,
                    false,
                    &model,
                    &mut state,
                    &mut driver,
                    area,
                ))
            };
            assert!(
                routed.is_none(),
                "an Enter on the unarmed dialog was routed"
            );
            assert_eq!(driver.commits, 0, "an Enter on an unarmed dialog wrote");

            // A clean drain afterwards arms, and a fresh `Enter` commits once.
            let mut fresh = VecDeque::from([press(KeyCode::Enter)]);
            let (_, _, armed_at, commits, screen) = confirm_flow(
                true,
                confirm.clone(),
                area,
                armed,
                &RefCell::new(VecDeque::new()),
                &mut fresh,
                &mut driver,
                |_| Ok(()),
            );
            assert_eq!(armed_at, Some(SCREEN), "a clean drain did not arm");
            assert_eq!(commits, 1, "a fresh Enter after arming did not commit");
            assert_eq!(screen_name(&screen), "the result");
        }
    }

    /// A resize among the drained events is adopted and the frame is redrawn at the new area before
    /// the dialog can arm; a refused resize still redraws at the kept area before arming
    /// (docs/spec/tui.md, TUI-10 and TUI-14).
    #[test]
    fn a_queued_resize_is_adopted_and_redrawn_before_the_dialog_arms() {
        let confirm = confirm_screen();
        let shrunk = Rect::new(0, 0, 80, 12);
        let mut driver = fake(true);
        let queued = RefCell::new(VecDeque::from([Event::Resize(80, 12)]));
        let (drawn, resized, armed_at, commits, _) = confirm_flow(
            true,
            confirm.clone(),
            SCREEN,
            false,
            &queued,
            &mut VecDeque::new(),
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(
            drawn,
            vec![SCREEN, shrunk],
            "the dialog armed before the resized frame was drawn"
        );
        assert_eq!(resized, vec![shrunk]);
        assert_eq!(armed_at, Some(shrunk));
        assert_eq!(commits, 0);

        // A resize the terminal refuses keeps the current area, but the consumed resize still
        // forces a redraw at the kept area before the dialog arms.
        let queued = RefCell::new(VecDeque::from([Event::Resize(80, 12)]));
        let (drawn, resized, armed_at, commits, _) = confirm_flow(
            true,
            confirm,
            SCREEN,
            false,
            &queued,
            &mut VecDeque::new(),
            &mut driver,
            |_| Err(std::io::Error::other("refused")),
        );
        assert_eq!(drawn, vec![SCREEN, SCREEN]);
        assert_eq!(resized, vec![shrunk]);
        assert_eq!(armed_at, Some(SCREEN));
        assert_eq!(commits, 0);
    }

    /// A queued resize that reports the size the screen already has still counts as a consumed
    /// resize: the redraw happens because the drain consumed one, not because the final area differs
    /// from the starting one (docs/spec/tui.md, TUI-10).
    #[test]
    fn a_same_size_queued_resize_still_redraws_before_the_dialog_arms() {
        let confirm = confirm_screen();
        let mut driver = fake(true);
        let queued = RefCell::new(VecDeque::from([Event::Resize(SCREEN.width, SCREEN.height)]));
        let (drawn, resized, armed_at, commits, _) = confirm_flow(
            true,
            confirm,
            SCREEN,
            false,
            &queued,
            &mut VecDeque::new(),
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(
            drawn,
            vec![SCREEN, SCREEN],
            "a same-size resize did not redraw before arming"
        );
        assert_eq!(resized, vec![SCREEN]);
        assert_eq!(armed_at, Some(SCREEN));
        assert_eq!(commits, 0);
    }

    /// `Ctrl+Enter` confirms nothing, unarmed or armed: while unarmed `unarmed_enter` consumes it
    /// regardless of modifiers, and on an armed dialog it matches neither `Enter` guard of the
    /// confirmation (docs/spec/tui.md, TUI-10).
    #[test]
    fn a_ctrl_enter_confirms_nothing_unarmed_or_armed() {
        let confirm = confirm_screen();
        // Unarmed: the loop's `unarmed_enter` consumes any `Enter`, modifiers or not.
        assert!(unarmed_enter(&confirm, KeyCode::Enter, false));
        assert!(!unarmed_enter(&confirm, KeyCode::Enter, true));
        assert!(!unarmed_enter(&Screen::Table, KeyCode::Enter, false));

        // Armed: the key reaches `route(Confirm, Enter, ctrl = true, ..)` and is inert.
        let mut driver = fake(true);
        let ctrl_enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        let mut keys = VecDeque::from([ctrl_enter]);
        let (_, _, armed_at, commits, screen) = confirm_flow(
            true,
            confirm.clone(),
            SCREEN,
            false,
            &RefCell::new(VecDeque::new()),
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(armed_at, Some(SCREEN), "the dialog never armed");
        assert_eq!(commits, 0, "Ctrl+Enter confirmed the armed dialog");
        assert_eq!(screen_name(&screen), "the confirmation");

        // A plain `Enter` on the same armed dialog commits once, so the test cannot pass on an
        // inert dialog.
        let mut keys = VecDeque::from([press(KeyCode::Enter)]);
        let (_, _, _, commits, screen) = confirm_flow(
            true,
            screen,
            SCREEN,
            true,
            &RefCell::new(VecDeque::new()),
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(commits, 1);
        assert_eq!(screen_name(&screen), "the result");
    }

    /// `Esc` still closes an unarmed dialog: `unarmed_enter` only consumes `Enter`, so the dialog
    /// goes back to the table and nothing commits (docs/spec/tui.md, TUI-10).
    #[test]
    fn esc_still_closes_an_unarmed_dialog() {
        let confirm = confirm_screen();
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let mut area = SCREEN;
        let mut armed = false;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Err(std::io::Error::other("poll failed")),
            || Err(std::io::Error::other("read failed")),
            |_| Ok(()),
        ));
        assert!(!armed);
        assert!(!unarmed_enter(&confirm, KeyCode::Esc, armed));
        match route(
            &confirm,
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            area,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Esc on an unarmed dialog must go back to the table"),
        }
        assert_eq!(driver.commits, 0, "Esc on an unarmed dialog wrote");
    }

    /// The loop's own `Event::Resize` arm adopts the area and clears the arm, so the dialog must be
    /// redrawn at the new area and drained cleanly before an `Enter` can commit (docs/spec/tui.md,
    /// TUI-10 and TUI-14).
    #[test]
    fn a_resize_while_unarmed_adopts_the_area_and_disarms() {
        let confirm = confirm_screen();
        let shrunk = Rect::new(0, 0, 80, 12);

        // The helper's key queue runs the loop's resize arm: the armed dialog is disarmed, the area
        // is adopted, and the next pass redraws at the new area before a clean drain arms it.
        let mut driver = fake(true);
        let mut keys = VecDeque::from([Event::Resize(80, 12)]);
        let (drawn, resized, armed_at, commits, _) = confirm_flow(
            true,
            confirm.clone(),
            SCREEN,
            true,
            &RefCell::new(VecDeque::new()),
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(drawn, vec![SCREEN, shrunk]);
        assert_eq!(resized, vec![shrunk]);
        assert_eq!(
            armed_at,
            Some(shrunk),
            "the dialog re-armed at the old area after a resize"
        );
        assert_eq!(commits, 0);

        // Once the resize arm has cleared the flag, an `Enter` read before the re-arming drain is
        // consumed by `unarmed_enter` and commits nothing.
        let mut armed = true;
        assert!(!unarmed_enter(&confirm, KeyCode::Enter, armed));
        armed = false;
        assert!(
            unarmed_enter(&confirm, KeyCode::Enter, armed),
            "an Enter after a disarming resize must be consumed while unarmed"
        );

        // At the adopted area the redraw comes first, then the clean drain arms, then a fresh Enter
        // commits once.
        let mut keys = VecDeque::from([press(KeyCode::Enter)]);
        let (drawn, _, armed_at, commits, screen) = confirm_flow(
            true,
            confirm,
            shrunk,
            armed,
            &RefCell::new(VecDeque::new()),
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(
            drawn,
            vec![shrunk, shrunk],
            "the confirmation and then its result must draw at the adopted area"
        );
        assert_eq!(armed_at, Some(shrunk));
        assert_eq!(commits, 1);
        assert_eq!(screen_name(&screen), "the result");
    }

    /// The accepted residual (docs/threat-model.md Appendix B; the human acceptance of 2026-12-21):
    /// once the dialog has armed on a clean drain, an autorepeat that arrives afterwards is a fresh
    /// key and confirms it. The test records that behaviour so it is not mistaken for a control the
    /// code has: there is no timer, no sleep and no release wait.
    #[test]
    fn a_repeat_arriving_after_the_dialog_armed_commits_once() {
        let confirm = confirm_screen();
        let mut area = SCREEN;
        let mut armed = false;
        assert!(!post_draw_confirm(
            &confirm,
            &mut area,
            &mut armed,
            || Ok(false),
            || Err(std::io::Error::other("empty")),
            |_| Ok(()),
        ));
        assert!(armed, "a clean drain must arm the dialog");

        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let result = match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            area,
        ) {
            Route::Stay(screen @ Screen::Result { .. }) => screen,
            _ => panic!("a repeat after arming must land on the result screen"),
        };
        assert_eq!(
            driver.commits, 1,
            "a repeat after arming must confirm the dialog once"
        );
        match route(
            &result,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            area,
        ) {
            Route::Quit => {}
            _ => panic!("a repeat on the result screen must only quit"),
        }
        assert_eq!(driver.commits, 1, "the repeat on the result wrote again");
    }

    /// A held `Enter` cannot reach the dialog through the warnings step: the repeats queued while
    /// the confirmation frame draws are drained before the dialog arms, and only a fresh `Enter`
    /// after that writes (docs/spec/tui.md, TUI-8 and TUI-10).
    #[test]
    fn a_held_enter_cannot_reach_the_dialog_and_commit_through_the_warnings_step() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        driver.warnings = vec![String::from("mirror.example is served over http")];
        let warnings = match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(screen @ Screen::Warnings { .. }) => screen,
            _ => panic!("a plan with a warning must show it first"),
        };
        let confirm = match route(
            &warnings,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(screen @ Screen::Confirm { .. }) => screen,
            _ => panic!("Enter on the warning must continue to the confirmation"),
        };
        assert_eq!(driver.commits, 0, "Enter on the warning wrote a plan");
        let queued = RefCell::new(VecDeque::from([
            press(KeyCode::Enter),
            press(KeyCode::Enter),
        ]));
        let (drawn, _, armed_at, commits, screen) = confirm_flow(
            true,
            confirm,
            SCREEN,
            false,
            &queued,
            &mut VecDeque::new(),
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(drawn, vec![SCREEN]);
        assert!(queued.borrow().is_empty());
        assert_eq!(
            commits, 0,
            "a held Enter reached the dialog through the warnings step"
        );
        assert_eq!(armed_at, Some(SCREEN));
        assert_eq!(screen_name(&screen), "the confirmation");

        let mut fresh = VecDeque::from([press(KeyCode::Enter)]);
        let (_, _, _, commits, screen) = confirm_flow(
            true,
            screen,
            SCREEN,
            true,
            &RefCell::new(VecDeque::new()),
            &mut fresh,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(commits, 1, "a fresh Enter on the armed dialog must commit");
        assert_eq!(screen_name(&screen), "the result");
        assert_eq!(driver.commits, 1);
    }

    /// A Result screen whose draw failed was not shown, so the refresh gate cannot believe it was:
    /// the fact comes from the successful draw and not from the write that landed (docs/spec/apply.md,
    /// APPLY-15; docs/spec/tui.md, TUI-7).
    #[test]
    fn a_failed_result_draw_leaves_result_shown_false() {
        let landed = Screen::Result {
            lines: vec![String::from("a plan")],
            exit: 0,
            landed: true,
        };
        let refused = Screen::Result {
            lines: vec![String::from("a plan")],
            exit: 1,
            landed: false,
        };
        assert!(records_result_shown(&landed, true));
        assert!(
            !records_result_shown(&landed, false),
            "a failed draw recorded the Result as shown"
        );
        assert!(
            !records_result_shown(&refused, true),
            "a failed write's Result recorded a landed write"
        );
        assert!(!records_result_shown(&confirm_screen(), true));
    }

    /// A Result screen that was drawn but never left by a key was not exited: a read failure ends
    /// the loop with the fact false (docs/spec/apply.md, APPLY-15; docs/spec/tui.md, TUI-7).
    #[test]
    fn a_read_failure_on_the_result_screen_leaves_result_exited_false() {
        let landed = Screen::Result {
            lines: vec![String::from("a plan")],
            exit: 0,
            landed: true,
        };
        let refused = Screen::Result {
            lines: vec![String::from("a plan")],
            exit: 1,
            landed: false,
        };
        assert!(records_result_exited(&landed, true));
        assert!(
            !records_result_exited(&landed, false),
            "a read failure recorded the Result as left"
        );
        assert!(
            !records_result_exited(&refused, true),
            "a failed write's Result recorded a quit of a landed write"
        );
        assert!(!records_result_exited(&confirm_screen(), true));
    }

    /// One cleanup step failing does not skip the others: every step is attempted, and the answer
    /// is unconfirmed (docs/spec/tui.md, TUI-11).
    #[test]
    fn every_cleanup_step_is_attempted_when_the_first_fails() {
        struct StandIn;
        let mut terminal = StandIn;
        let calls = RefCell::new(Vec::new());
        let answer = restore_with(
            &mut terminal,
            || {
                calls.borrow_mut().push("raw");
                Err(std::io::Error::other("raw"))
            },
            |_: &mut StandIn| {
                calls.borrow_mut().push("screen");
                Ok(())
            },
            |_: &mut StandIn| {
                calls.borrow_mut().push("cursor");
                Ok(())
            },
        );
        assert_eq!(
            *calls.borrow(),
            ["raw", "screen", "cursor"],
            "a failing cleanup step short-circuited the rest"
        );
        assert_eq!(answer, Restored::Unconfirmed);
    }

    /// Any single cleanup failure leaves the restoration unconfirmed; only all three succeeding
    /// confirms it (docs/spec/tui.md, TUI-11).
    #[test]
    fn each_single_cleanup_failure_leaves_the_restoration_unconfirmed() {
        struct StandIn;
        let run = |raw: bool, screen: bool, cursor: bool| -> Restored {
            let mut terminal = StandIn;
            restore_with(
                &mut terminal,
                || {
                    if raw {
                        Ok(())
                    } else {
                        Err(std::io::Error::other("raw"))
                    }
                },
                |_: &mut StandIn| {
                    if screen {
                        Ok(())
                    } else {
                        Err(std::io::Error::other("screen"))
                    }
                },
                |_: &mut StandIn| {
                    if cursor {
                        Ok(())
                    } else {
                        Err(std::io::Error::other("cursor"))
                    }
                },
            )
        };
        assert_eq!(run(true, true, true), Restored::Confirmed);
        assert_eq!(run(false, true, true), Restored::Unconfirmed);
        assert_eq!(run(true, false, true), Restored::Unconfirmed);
        assert_eq!(run(true, true, false), Restored::Unconfirmed);
        assert_eq!(
            combine(
                Err(std::io::Error::other("raw")),
                Err(std::io::Error::other("screen")),
                Err(std::io::Error::other("cursor")),
            ),
            Restored::Unconfirmed
        );
    }

    /// The first restoration answer is recorded and returned on every later call without attempting
    /// any step again (docs/spec/tui.md, TUI-11).
    #[test]
    fn a_restore_answer_is_recorded_once_and_returned_twice() {
        let mut record = None;
        let calls = Cell::new(0usize);
        let first = restore_once(&mut record, || {
            calls.set(calls.get() + 1);
            Restored::Unconfirmed
        });
        let second = restore_once(&mut record, || {
            calls.set(calls.get() + 1);
            Restored::Confirmed
        });
        assert_eq!(first, Restored::Unconfirmed);
        assert_eq!(
            second,
            Restored::Unconfirmed,
            "the second call returned a different answer"
        );
        assert_eq!(calls.get(), 1, "the cleanup steps ran on the second call");
    }

    /// A size the terminal queued while the run worked is not a stale measurement: the drain drops the
    /// keys and keeps the resize, so the plan is measured against the terminal that is actually there
    /// and does not open on a view that cannot draw it (docs/spec/tui.md, TUI-14, TUI-15).
    #[test]
    fn a_resize_queued_while_the_run_worked_is_honoured_before_the_plan_opens() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        driver.plan = tall_plan();
        let mut area = SCREEN;
        assert!(
            plan_fits(&driver.plan, area),
            "the fixture plan must fit the screen the run opened on"
        );

        // While the run worked the terminal was shrunk and `Enter` was pressed: the key was aimed at
        // a screen that no longer exists, but the size is the one the next frame is drawn at.
        let queued = RefCell::new(VecDeque::from([
            Event::Resize(80, 12),
            press(KeyCode::Enter),
        ]));
        drain_queued(
            || Ok(!queued.borrow().is_empty()),
            || next_event(&queued),
            &mut area,
        );
        assert_eq!(
            area,
            Rect::new(0, 0, 80, 12),
            "the queued resize was dropped"
        );
        assert!(
            queued.borrow().is_empty(),
            "the queued key survived the re-probe"
        );

        // The plan does not open against the size the run has just been told about, and the table
        // says the two numbers for the terminal that is really there.
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            area,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("the plan opened on a terminal that was already smaller"),
        }
        let needs = plan_rows(&driver.plan, 80);
        assert_eq!(state.too_small, Some(TooSmall { needs }));
        let text = frame_text(80, 12, &Screen::Table, &model, &state);
        assert!(
            text.contains(&format!(
                "the plan needs {needs} rows and the terminal has 12"
            )),
            "{text}"
        );
    }

    /// A terminal that reports a size it then refuses to take keeps drawing at the size it had, so
    /// the gate has to measure that size rather than the one it was told about: a grow the terminal
    /// refused leaves `Enter` disarmed on a plan the smaller frame cannot draw, which is the
    /// fail-closed direction TUI-14 names (docs/spec/tui.md, TUI-14; ADR-0016).
    #[test]
    fn a_refused_resize_keeps_enter_off_a_plan_the_screen_cannot_draw() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        driver.plan = tall_plan();
        // The size the terminal reported fits the plan; the size it kept does not, so the two
        // measurements disagree and the one the frame is drawn at decides.
        let kept = Rect::new(0, 0, 80, 12);
        assert!(
            plan_fits(&driver.plan, SCREEN),
            "the reported size must be able to draw the fixture plan"
        );
        assert!(
            !plan_fits(&driver.plan, kept),
            "the kept size must not be able to draw the fixture plan"
        );

        // The terminal grew while the resize failed: `Enter` is pressed with the frame still at the
        // size it refused to leave.
        let area = adopt_area(kept, SCREEN, |_| {
            Err(std::io::Error::other("resize refused"))
        });
        assert_eq!(
            area, kept,
            "a refused resize armed the gate on a size the screen does not have"
        );
        let confirm = Screen::Confirm {
            lines: driver.plan.clone(),
        };
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            area,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("a refused resize let `Enter` through on a view too small for the plan"),
        }
        assert_eq!(
            driver.commits, 0,
            "a refused resize let the plan be written by a view that cannot draw it"
        );
    }

    /// The warning screen is not a second way into the confirmation: its `Enter` passes the same fit
    /// rule the table's does, so a view below the line refuses it there too and no route reaches a
    /// write on a view that cannot show the plan (docs/spec/tui.md, TUI-14).
    #[test]
    fn a_warning_below_the_fit_line_cannot_open_the_confirmation() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        driver.plan = tall_plan();
        driver.warnings = vec![String::from("mirror.example is served over http")];
        let screen = match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(screen @ Screen::Warnings { .. }) => screen,
            _ => panic!("a plan with a warning must show it first"),
        };
        let lines = driver.plan.clone();

        // The boundary is the plan's own row count: `plan_fits` asks `plan_rows <= area.height`, so
        // that many rows is the shortest terminal that draws the dialog whole, and one row fewer is
        // the tallest that cannot.
        let needs = plan_rows(&lines, 80);
        assert!(
            needs > 2,
            "the fixture plan must be tall enough to have a boundary below it"
        );
        let below = Rect::new(0, 0, 80, needs - 1);
        assert!(
            !plan_fits(&lines, below),
            "the fixture must not fit {below:?}"
        );
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            below,
        ) {
            Route::Stay(Screen::Warnings { .. }) => {}
            _ => panic!("the warning screen opened a confirmation its view cannot draw"),
        }
        assert_eq!(driver.prepares, 1, "the refused `Enter` rebuilt the plan");
        assert_eq!(
            driver.commits, 0,
            "a view too small to show the plan wrote it"
        );
        assert_eq!(state.too_small, Some(TooSmall { needs }));
        // Its footer names the two numbers instead of a key that does nothing on that view.
        let text = frame_text(80, needs - 1, &screen, &model, &state);
        assert!(
            text.contains(&format!("too small: needs {needs} rows, has {}", needs - 1)),
            "{text}"
        );
        assert!(
            !text.contains("Enter continue"),
            "a footer named a key that cannot act: {text}"
        );

        // One row more is the boundary itself: the same `Enter` continues to the confirmation, with the
        // plan the warning was about and no second build.
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            Rect::new(0, 0, 80, needs),
        ) {
            Route::Stay(Screen::Confirm { lines: kept }) => assert_eq!(kept, lines),
            _ => panic!("the confirmation must open where the plan fits"),
        }
        assert!(state.too_small.is_none(), "the notice outlived the plan");
        assert_eq!(
            driver.prepares, 1,
            "reaching the confirmation rebuilt the plan"
        );
    }

    /// A plan the terminal cannot draw whole never opens: the run stays on the table, says the two
    /// numbers, and no key bar names `Enter` while it does (docs/spec/tui.md, TUI-14).
    #[test]
    fn a_plan_the_terminal_cannot_draw_does_not_open() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        driver.plan = tall_plan();
        let small = Rect::new(0, 0, 80, 12);
        assert!(
            !plan_fits(&driver.plan, small),
            "the fixture plan must not fit twelve rows"
        );
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            small,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("the confirmation opened on a view that cannot draw it"),
        }
        let needs = plan_rows(&driver.plan, 80);
        assert_eq!(state.too_small, Some(TooSmall { needs }));
        let text = frame_text(80, 12, &Screen::Table, &model, &state);
        assert!(
            text.contains(&format!(
                "the plan needs {needs} rows and the terminal has 12"
            )),
            "{text}"
        );
        assert!(
            !text.contains("Enter"),
            "a key bar named Enter while the plan does not fit: {text}"
        );
        for narrow in [true, false] {
            assert!(
                !key_bar_text(false, narrow).contains("Enter"),
                "a footer names Enter while the plan does not fit"
            );
        }

        // The same plan on a terminal that can hold it opens, with no second build.
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { lines }) => assert_eq!(lines, driver.plan),
            _ => panic!("the confirmation must open where the plan fits"),
        }
        assert!(state.too_small.is_none(), "the notice outlived the plan");
        assert_eq!(driver.prepares, 2);
    }

    /// A resize that takes the view below the rule keeps the open dialog, says the two numbers in its
    /// footer and makes `y` inert; growing back restores the same plan, with no second build and no
    /// second confirmation (docs/spec/tui.md, TUI-14; ADR-0016).
    #[test]
    fn an_undersized_confirmation_keeps_its_plan_and_refuses_enter() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(true);
        let lines = tall_plan();
        let screen = Screen::Confirm {
            lines: lines.clone(),
        };
        let needs = plan_rows(&lines, 80);
        assert!(needs > 10, "the fixture plan must need more than ten rows");

        let shrunk = frame_text(80, 10, &screen, &model, &state);
        assert!(
            shrunk.contains(&format!("too small: needs {needs} rows, has 10")),
            "the shrunk dialog does not say why: {shrunk}"
        );
        assert!(shrunk.contains("Esc back"), "{shrunk}");
        assert!(
            !shrunk.contains("Enter"),
            "the shrunk footer offered Enter on a view that cannot show the plan: {shrunk}"
        );
        // Drawing at the new size re-lays out what is held and changes nothing else: the cursor, the
        // pocket and the checked set are the same after it as before (TUI-14).
        let cursor_before = state.cursor;
        let checked_before = state.checked.clone();
        let pocket_before = state.pocket;
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            Rect::new(0, 0, 80, 10),
        ) {
            Route::Stay(Screen::Confirm { lines: kept }) => assert_eq!(kept, lines),
            _ => panic!("an undersized confirmation must keep the dialog"),
        }
        assert_eq!(
            driver.commits, 0,
            "a view too small to show the plan wrote it"
        );
        assert_eq!(
            state.cursor, cursor_before,
            "an undersized view moved the cursor"
        );
        assert_eq!(
            state.checked, checked_before,
            "an undersized view changed a check"
        );
        assert_eq!(
            state.pocket, pocket_before,
            "an undersized view switched the pocket"
        );

        // Growing back restores `Enter` on the same plan: nothing is rebuilt and nothing is asked
        // twice.
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Result { exit, .. }) => assert_eq!(exit, 0),
            _ => panic!("Enter must work again once the plan fits"),
        }
        assert_eq!(driver.commits, 1);
        assert_eq!(driver.prepares, 0, "growing back rebuilt the plan");
    }

    /// The panel counts the lines it could not draw on the last line it does draw, and a fact clipped
    /// in place keeps its own ellipsis: the two marks never stand in for one another
    /// (docs/spec/tui.md, TUI-1; DESIGN.md, density).
    #[test]
    fn a_short_terminal_counts_the_facts_the_panel_left_out() {
        let (entries, mut facts, rejected) = fixture();
        facts[0].place = "X".repeat(120);
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let total = super::panel_lines(&model, &state, &info(), Palette::off(), 78, true).len();
        // Eighteen rows leave the panel six rows above the six the table keeps: it can show three
        // facts and has to say what it left out.
        let text = render_at(&model, &state, 80, 18);
        let lines: Vec<&str> = text.lines().collect();
        let title = lines
            .iter()
            .position(|line| line.contains("INSPECTOR"))
            .expect("the panel has a title");
        let close = lines
            .iter()
            .rposition(|line| line.starts_with('\u{2514}'))
            .expect("the panel has a bottom border");
        let content: Vec<&str> = lines[title + 1..close].to_vec();
        assert!(content.len() > 1, "the panel drew nothing: {text}");
        let kept = content.len() - 1;
        let last = content[kept]
            .trim_start_matches('\u{2502}')
            .trim_end_matches(['\u{2502}', ' ']);
        assert_eq!(
            last,
            format!("\u{2026} {} more", total - kept),
            "the panel did not count what it kept back: {text}"
        );
        // The fact that was too long for its own line still ends in an ellipsis of its own, on a row
        // of its own: the counted mark is not a substitute for it.
        assert!(
            content[..kept]
                .iter()
                .any(|line| line.contains("XXXX") && line.contains('\u{2026}')),
            "a clipped fact lost its own mark, or the counted row stood in for it: {text}"
        );
    }

    /// The counted cut is a boundary rule, not a character one: it keeps whole lines and states how
    /// many it left out (docs/spec/tui.md, TUI-1).
    #[test]
    fn the_counted_cut_marks_what_it_kept_back_at_a_line_boundary() {
        let lines: Vec<ratatui::text::Line<'static>> = (0..10)
            .map(|index| ratatui::text::Line::from(format!("fact {index}")))
            .collect();
        assert_eq!(counted_cut(lines.clone(), 10), lines);
        let cut = counted_cut(lines.clone(), 4);
        assert_eq!(cut.len(), 4);
        assert_eq!(cut[3], ratatui::text::Line::from("\u{2026} 7 more"));
        assert_eq!(cut[..3], lines[..3], "a cut moved the lines it kept");
        assert!(counted_cut(lines, 0).is_empty());
    }

    /// A dialog line wraps instead of being cut, at a space where there is one and mid-word only
    /// when a single word is wider than the row, so no plan line ever ends in an ellipsis
    /// (docs/spec/tui.md, TUI-14).
    #[test]
    fn a_dialog_line_wraps_and_loses_no_character() {
        assert_eq!(wrapped("abcdef", 4), vec!["abcd", "ef"]);
        assert_eq!(wrapped("aa bb cc", 4), vec!["aa", "bb", "cc"]);
        assert_eq!(wrapped("http://aaaa", 6), vec!["http:/", "/aaaa"]);
        assert_eq!(wrapped("", 6), vec![String::new()]);
        assert!(wrapped("abcdef", 0).is_empty());
    }

    /// A wrapped plan line reads whole on the confirmation: no ellipsis, and every character of the
    /// URI the user is agreeing to is on the screen (docs/spec/tui.md, TUI-14).
    #[test]
    fn the_confirmation_wraps_a_long_plan_line_instead_of_cutting_it() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let url = format!("https://mirror.example/ubuntu/{}", "a".repeat(120));
        let lines = vec![format!("  sources.list  {url}")];
        let screen = Screen::Confirm {
            lines: lines.clone(),
        };
        let text = frame_text(80, 20, &screen, &model, &state);
        let rows = content_rows(&text, " Apply changes? ");
        let body = rows.join("");
        assert!(
            !body.contains('\u{2026}'),
            "a decision screen cut a plan line: {text}"
        );
        assert!(
            rows.join("").contains(&url),
            "the wrapped plan line does not read whole: {text}"
        );
        // The two-cell padding is not part of the content column: the first row of the wrapped plan
        // starts at the content column with its own two-cell indent.
        assert!(
            rows.iter().any(|row| row.starts_with("  sources.list")),
            "the plan's own header indent is not measured from the content column: {text}"
        );
    }

    /// `Esc` quits at once when the selection is untouched and asks first when it changed, and the
    /// question itself changes nothing (docs/spec/tui.md, TUI-6).
    #[test]
    fn esc_asks_before_dropping_a_changed_selection() {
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
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Quit => {}
            _ => panic!("an untouched table must leave at once"),
        }

        state.toggle(&model);
        assert!(state.selection_changed(&model));
        let question = match route(
            &Screen::Table,
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Quit { lines }) => Screen::Quit { lines },
            _ => panic!("a changed selection must be asked about before it is dropped"),
        };
        let text = frame_text(80, 20, &question, &model, &state);
        assert!(text.contains("nothing has been written"), "{text}");
        assert!(
            text.contains("Enter quit"),
            "the dialog has no footer: {text}"
        );

        // Esc keeps the selection; Enter leaves with it still unchanged on the way out.
        let checked_before = state.checked.clone();
        match route(
            &question,
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Esc must return to the table"),
        }
        assert_eq!(state.checked, checked_before, "the question moved a check");
        match route(
            &question,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Quit => {}
            _ => panic!("Enter on the question must quit"),
        }
    }

    /// Every footer fits an eighty-column key bar whole, so the last key named is never the one the
    /// terminal clipped (docs/spec/tui.md, TUI-1).
    #[test]
    fn every_footer_fits_the_eighty_column_bar() {
        for allow_enter in [true, false] {
            for narrow in [true, false] {
                let text = key_bar_text(allow_enter, narrow);
                // The bar's own padding and the two-cell focus mark are part of what has to fit.
                let cells = text.chars().count() + 4;
                let limit = if narrow { 80 } else { 100 };
                assert!(
                    cells <= limit,
                    "(enter={allow_enter}, narrow={narrow}) footer is {cells} cells: {text}"
                );
            }
        }
        // The confirmation's bar is a dialog footer like any other: it has to fit the same eighty
        // columns, whichever button is focused.
        for root in [true, false] {
            for button in [DialogButton::Ok, DialogButton::Cancel] {
                let text = confirm_keys(root, button);
                let cells = text.chars().count() + 4;
                assert!(
                    cells <= 80,
                    "(root={root}, button={button:?}) confirmation footer is {cells} cells: {text}"
                );
            }
        }
    }

    /// A dialog box is seventy percent of the frame rounded down, at least sixty cells and at most
    /// the frame's width less two; its content column is the box less its two borders and four
    /// padding cells (docs/spec/tui.md, TUI-16).
    #[test]
    fn dialog_box_width_is_seventy_percent_with_a_sixty_cell_floor() {
        for (width, box_cells, content) in [
            (30u16, 28u16, 22u16),
            (61, 59, 53),
            (62, 60, 54),
            (80, 60, 54),
            (85, 60, 54),
            (86, 60, 54),
            (100, 70, 64),
            (120, 84, 78),
            (160, 112, 106),
        ] {
            assert_eq!(box_width(width), box_cells, "box at {width}");
            assert_eq!(box_content(width), content, "content at {width}");
        }
        assert_eq!(box_width(120), 84);
    }

    /// Every dialog pads two cells on each side, and its content, button row and footer share one
    /// content column (docs/spec/tui.md, TUI-16).
    #[test]
    fn a_dialog_pads_two_cells_and_shares_one_content_column() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let plan = vec![
            String::from("  sources.list  http://a.ex  ->  https://b.ex"),
            String::from("    + deb https://b.ex/ubuntu noble main"),
            String::from("    - deb http://a.ex/ubuntu noble main"),
        ];
        let confirm = Screen::Confirm { lines: plan };
        for (width, height) in [(80u16, 24u16), (120, 40)] {
            for (title, screen) in [
                (" Apply changes? ", confirm.clone()),
                (" Help ", Screen::Help),
            ] {
                let mut state = State::new(&model);
                state.dialog_button = DialogButton::Ok;
                let text = frame_text(width, height, &screen, &model, &state);
                let rows = interior_chars(&text, title);
                for row in &rows {
                    let last = row.len() - 1;
                    for column in [0usize, 1, last - 1, last] {
                        assert_eq!(
                            row[column], ' ',
                            "{title} {width}x{height}: padding cell {column} is not blank"
                        );
                    }
                }
                // The footer's first glyph is at the content column: left + 1 border + 2 padding.
                let footer = rows.last().expect("the dialog has a footer");
                assert_eq!(
                    footer.iter().position(|cell| *cell != ' '),
                    Some(2),
                    "{title} {width}x{height}: the footer does not start at the content column"
                );
                // The button row starts at the same column: the focused mark at content cell 0,
                // and the labels at content cells 2 and 12 whichever button is focused.
                let buttons = &rows[rows.len() - 2];
                let content: String = buttons[2..].iter().collect();
                if let Screen::Confirm { .. } = screen {
                    assert_eq!(char_cols(&content, "[ OK ]"), Some(2), "{content:?}");
                    assert_eq!(char_cols(&content, "[ Cancel ]"), Some(12), "{content:?}");
                    assert!(
                        content.starts_with("\u{25b8} [ OK ]"),
                        "{title}: the focus mark is not at the content column: {content:?}"
                    );
                } else {
                    assert_eq!(char_cols(&content, "[ Close ]"), Some(2), "{content:?}");
                }
                if let Screen::Confirm { .. } = screen {
                    state.dialog_button = DialogButton::Cancel;
                    let text = frame_text(width, height, &screen, &model, &state);
                    let rows = interior_chars(&text, title);
                    let buttons = &rows[rows.len() - 2];
                    let content: String = buttons[2..].iter().collect();
                    assert_eq!(char_cols(&content, "[ OK ]"), Some(2), "{content:?}");
                    assert_eq!(char_cols(&content, "[ Cancel ]"), Some(12), "{content:?}");
                    assert!(
                        content.starts_with("  [ OK ]  \u{25b8} [ Cancel ]"),
                        "{title}: the unfocused mark slot moved a label: {content:?}"
                    );
                    // With Cancel focused the first `[` sits at left + 5: 2 padding + 2 mark slot.
                    assert_eq!(
                        buttons.iter().position(|cell| *cell == '['),
                        Some(4),
                        "{title}: the unfocused mark slot is not two cells"
                    );
                    state.dialog_button = DialogButton::Ok;
                }
                // Content indentation is measured from that column, not from the border.
                if let Screen::Confirm { .. } = screen {
                    let rows = content_rows(&text, title);
                    let header = rows
                        .iter()
                        .find(|row| row.contains("sources.list"))
                        .expect("the plan header");
                    assert_eq!(
                        header.chars().position(|cell| cell != ' '),
                        Some(2),
                        "the plan header indent is not two cells from the content column"
                    );
                    let added = rows
                        .iter()
                        .find(|row| row.contains("+ deb"))
                        .expect("the added line");
                    assert_eq!(
                        added.chars().position(|cell| cell != ' '),
                        Some(4),
                        "the added line indent is not four cells from the content column"
                    );
                    let removed = rows
                        .iter()
                        .find(|row| row.contains("- deb"))
                        .expect("the removed line");
                    assert_eq!(
                        removed.chars().position(|cell| cell != ' '),
                        Some(4),
                        "the removed line indent is not four cells from the content column"
                    );
                } else {
                    // Help rows start their label at the content column and their body at 17.
                    let first = &rows[0];
                    assert_eq!(
                        first.iter().position(|cell| *cell != ' '),
                        Some(2),
                        "the help label does not start at the content column"
                    );
                    assert_eq!(
                        rows[0][2 + 17],
                        'm',
                        "the help body is not at content cell 17"
                    );
                }
            }
        }
    }

    /// A dialog draws its content, then one blank spacer row, then the button row, then the footer
    /// as the last inner row; a frame too short keeps the footer and drops content first
    /// (docs/spec/tui.md, TUI-16).
    #[test]
    fn a_dialog_draws_content_then_a_blank_row_then_buttons_then_the_footer() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let plan = vec![String::from(
            "  sources.list  http://a.example  ->  https://b.example",
        )];
        let dialogs = [
            (" Help ", Screen::Help, HELP_KEYS, "[ Close ]"),
            (
                " Before you confirm ",
                Screen::Warnings {
                    lines: plan.clone(),
                    warnings: vec![String::from("http only")],
                },
                "\u{2190}\u{2192}/Tab focus \u{b7} Enter continue \u{b7} Esc back",
                "[ OK ]",
            ),
            (
                " Apply changes? ",
                Screen::Confirm {
                    lines: plan.clone(),
                },
                "\u{2190}\u{2192}/Tab focus \u{b7} Enter print sudo line \u{b7} Esc back",
                "[ OK ]",
            ),
            (
                " Quit? ",
                Screen::Quit {
                    lines: vec![String::from(
                        "the selection changed; nothing has been written",
                    )],
                },
                "\u{2190}\u{2192}/Tab focus \u{b7} Enter quit \u{b7} Esc back",
                "[ OK ]",
            ),
            (
                " Result ",
                Screen::Result {
                    lines: vec![String::from("nothing was written")],
                    exit: 1,
                    landed: false,
                },
                RESULT_KEYS,
                "[ Close ]",
            ),
        ];
        for (width, height) in [(80u16, 24u16), (120, 40)] {
            for (title, screen, footer, button) in &dialogs {
                let text = frame_text(width, height, screen, &model, &state);
                let rows = content_rows(&text, title);
                assert_eq!(
                    rows.last().map(String::as_str),
                    Some(*footer),
                    "{title} {width}x{height}: the last inner row is not the footer: {text}"
                );
                let buttons = &rows[rows.len() - 2];
                assert!(
                    buttons.contains(button),
                    "{title} {width}x{height}: the button row is not above the footer: {buttons:?}"
                );
                assert!(
                    rows[rows.len() - 3].is_empty(),
                    "{title} {width}x{height}: no blank spacer above the buttons: {rows:?}"
                );
            }
        }
        // A frame three rows tall holds one inner row: the footer survives, the button row and the
        // content are dropped (TUI-16's order).
        let needs = plan_rows(&plan, 80);
        let confirm = Screen::Confirm { lines: plan };
        let footer = too_small_footer(needs, 3);
        let text = frame_text(80, 3, &confirm, &model, &state);
        assert!(text.contains(&footer), "the footer did not survive: {text}");
        assert!(!text.contains("[ OK ]"), "a button survived: {text}");
        assert!(!text.contains("[ Cancel ]"), "a button survived: {text}");
        assert!(!text.contains("sources.list"), "content survived: {text}");
        let footer = too_small_footer(needs, 4);
        let text = frame_text(80, 4, &confirm, &model, &state);
        assert!(
            text.contains(&footer),
            "the footer did not survive 80x4: {text}"
        );
        assert!(
            text.contains("[ OK ]"),
            "the button row did not survive 80x4: {text}"
        );
        assert!(
            !text.contains("sources.list"),
            "content survived 80x4: {text}"
        );
    }

    /// The focused button carries a `\u{25b8}` in a two-cell mark slot before its label, the labels
    /// keep their columns in both focus states, and the mark survives a terminal without colour
    /// (docs/spec/tui.md, TUI-12 and TUI-16).
    #[test]
    fn the_focused_button_is_marked_and_the_mark_survives_no_colour() {
        let draw = |buttons: Buttons, palette: Palette| -> ratatui::buffer::Buffer {
            let backend = TestBackend::new(100, 20);
            let mut terminal = Terminal::new(backend).expect("test terminal");
            terminal
                .draw(|frame| {
                    draw_dialog(
                        frame,
                        " Apply changes? ",
                        &[String::from("a plan")],
                        "a footer",
                        Tone::Plain,
                        buttons,
                        Wrap::Flush,
                        palette,
                    );
                })
                .expect("draw");
            terminal.backend().buffer().clone()
        };
        let true_colour = Palette::new(Depth::True);
        let ok = draw(Buttons::Decision(DialogButton::Ok), true_colour);
        let ok_rows = buffer_rows(&ok);
        let ok_y = ok_rows
            .iter()
            .position(|row| row.contains("[ OK ]"))
            .expect("the button row");
        let ok_row = &ok_rows[ok_y];
        assert!(ok_row.contains("\u{25b8} [ OK ]"), "{ok_row}");
        assert!(ok_row.contains("  [ Cancel ]"), "{ok_row}");

        let cancel = draw(Buttons::Decision(DialogButton::Cancel), true_colour);
        let cancel_rows = buffer_rows(&cancel);
        let cancel_y = cancel_rows
            .iter()
            .position(|row| row.contains("[ OK ]"))
            .expect("the button row");
        let cancel_row = &cancel_rows[cancel_y];
        assert!(cancel_row.contains("  [ OK ]"), "{cancel_row}");
        assert!(cancel_row.contains("\u{25b8} [ Cancel ]"), "{cancel_row}");
        assert_eq!(char_cols(ok_row, "[ OK ]"), char_cols(cancel_row, "[ OK ]"));
        assert_eq!(
            char_cols(ok_row, "[ Cancel ]"),
            char_cols(cancel_row, "[ Cancel ]")
        );

        let close = draw(Buttons::Close, true_colour);
        let close_rows = buffer_rows(&close);
        let close_y = close_rows
            .iter()
            .position(|row| row.contains("[ Close ]"))
            .expect("the button row");
        assert!(close_rows[close_y].contains("\u{25b8} [ Close ]"));

        let orange = Token::Orange.colour(Depth::True).expect("orange");
        let body = Token::Body.colour(Depth::True).expect("body");
        let mark = char_cols(ok_row, "\u{25b8} [ OK ]").expect("the focused OK mark");
        assert_eq!(ok[(mark as u16, ok_y as u16)].fg, orange);
        assert_eq!(ok[((mark + 2) as u16, ok_y as u16)].fg, orange);
        let unfocused = char_cols(ok_row, "[ Cancel ]").expect("the Cancel label");
        assert_eq!(ok[(unfocused as u16, ok_y as u16)].fg, body);
        let mark = char_cols(cancel_row, "\u{25b8} [ Cancel ]").expect("the focused Cancel mark");
        assert_eq!(cancel[(mark as u16, cancel_y as u16)].fg, orange);
        assert_eq!(cancel[((mark + 2) as u16, cancel_y as u16)].fg, orange);
        let unfocused = char_cols(cancel_row, "[ OK ]").expect("the OK label");
        assert_eq!(cancel[(unfocused as u16, cancel_y as u16)].fg, body);

        for (buttons, mark) in [
            (Buttons::Decision(DialogButton::Ok), "\u{25b8} [ OK ]"),
            (
                Buttons::Decision(DialogButton::Cancel),
                "\u{25b8} [ Cancel ]",
            ),
            (Buttons::Close, "\u{25b8} [ Close ]"),
        ] {
            let buffer = draw(buttons, Palette::off());
            let rows = buffer_rows(&buffer);
            assert!(
                rows.iter().any(|row| row.contains(mark)),
                "{mark} vanished without colour"
            );
            for y in 0..buffer.area.height {
                for x in 0..buffer.area.width {
                    let cell = &buffer[(x, y)];
                    assert_eq!(
                        cell.fg,
                        ratatui::style::Color::Reset,
                        "fg painted at {x},{y} with the palette off"
                    );
                    assert_eq!(
                        cell.bg,
                        ratatui::style::Color::Reset,
                        "bg painted at {x},{y} with the palette off"
                    );
                    let extra = cell.modifier.difference(ratatui::style::Modifier::REVERSED);
                    assert!(
                        extra.is_empty(),
                        "modifier {extra:?} at {x},{y} with the palette off"
                    );
                }
            }
        }
    }

    /// Every dialog opens with `[ OK ]` focused, movement keys toggle the two-button dialogs and
    /// nothing on the single-button ones, and closing a dialog resets the focus
    /// (docs/spec/tui.md, TUI-9).
    #[test]
    fn a_dialog_opens_with_ok_focused_and_movement_keys_toggle_only_two_button_dialogs() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(false);
        let movement = [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Tab,
            KeyCode::BackTab,
        ];

        // Help: one button, `[ Close ]`, focused; movement keys are inert.
        match route(
            &Screen::Table,
            KeyCode::Char('?'),
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Help) => {}
            _ => panic!("? on the table must open the help"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);
        let text = frame_text(100, 40, &Screen::Help, &model, &state);
        assert!(
            buttons_of(&text, " Help ").contains("\u{25b8} [ Close ]"),
            "{text}"
        );
        for key in movement {
            match route(
                &Screen::Help,
                key,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Help) => {}
                _ => panic!("{key:?} must leave the help on the help"),
            }
            assert_eq!(
                state.dialog_button,
                DialogButton::Ok,
                "{key:?} moved a one-button dialog"
            );
        }
        match route(
            &Screen::Help,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Enter must close the help"),
        }

        // Confirm: two buttons, `[ OK ]` focused, footer and mark follow the focus and return.
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Enter on the table must open the confirmation"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);
        let confirm = confirm_screen();
        let text = frame_text(100, 40, &confirm, &model, &state);
        assert_eq!(
            footer_of(&text, " Apply changes? "),
            confirm_keys(false, DialogButton::Ok)
        );
        assert!(buttons_of(&text, " Apply changes? ").contains("\u{25b8} [ OK ]"));
        for (index, key) in movement.iter().enumerate() {
            match route(
                &confirm,
                *key,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Confirm { .. }) => {}
                _ => panic!("{key:?} must stay on the confirmation"),
            }
            let expected = if index % 2 == 0 {
                DialogButton::Cancel
            } else {
                DialogButton::Ok
            };
            assert_eq!(
                state.dialog_button, expected,
                "{key:?} did not toggle the focus"
            );
            let text = frame_text(100, 40, &confirm, &model, &state);
            assert_eq!(
                footer_of(&text, " Apply changes? "),
                confirm_keys(false, expected)
            );
            let mark = match expected {
                DialogButton::Ok => "\u{25b8} [ OK ]",
                DialogButton::Cancel => "\u{25b8} [ Cancel ]",
            };
            assert!(
                buttons_of(&text, " Apply changes? ").contains(mark),
                "{text}"
            );
        }

        // Warnings: two buttons, `[ OK ]` focused, movement keys toggle it too.
        driver.warnings = vec![String::from("mirror.example is served over http")];
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Warnings { .. }) => {}
            _ => panic!("Enter with a warning must open the warnings dialog"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);
        let text = frame_text(
            100,
            40,
            &Screen::Warnings {
                lines: driver.plan.clone(),
                warnings: driver.warnings.clone(),
            },
            &model,
            &state,
        );
        assert_eq!(
            footer_of(&text, " Before you confirm "),
            warnings_keys(DialogButton::Ok)
        );
        assert!(buttons_of(&text, " Before you confirm ").contains("\u{25b8} [ OK ]"));
        match route(
            &Screen::Warnings {
                lines: driver.plan.clone(),
                warnings: driver.warnings.clone(),
            },
            KeyCode::Right,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Warnings { .. }) => {}
            _ => panic!("Right must stay on the warnings dialog"),
        }
        assert_eq!(state.dialog_button, DialogButton::Cancel);
        let text = frame_text(
            100,
            40,
            &Screen::Warnings {
                lines: driver.plan.clone(),
                warnings: driver.warnings.clone(),
            },
            &model,
            &state,
        );
        assert_eq!(
            footer_of(&text, " Before you confirm "),
            warnings_keys(DialogButton::Cancel)
        );
        assert!(buttons_of(&text, " Before you confirm ").contains("\u{25b8} [ Cancel ]"));

        // Quit: two buttons, `[ OK ]` focused, movement keys toggle it.
        state.toggle(&model);
        assert!(state.selection_changed(&model));
        match route(
            &Screen::Table,
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Quit { lines }) => {
                assert_eq!(lines, quit_lines(&model, &state));
            }
            _ => panic!("Esc on a changed selection must ask before quitting"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);
        let quit = Screen::Quit {
            lines: quit_lines(&model, &state),
        };
        let text = frame_text(100, 40, &quit, &model, &state);
        assert_eq!(footer_of(&text, " Quit? "), quit_keys(DialogButton::Ok));
        assert!(buttons_of(&text, " Quit? ").contains("\u{25b8} [ OK ]"));
        match route(
            &quit,
            KeyCode::Tab,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Quit { .. }) => {}
            _ => panic!("Tab must stay on the quit question"),
        }
        assert_eq!(state.dialog_button, DialogButton::Cancel);
        let text = frame_text(100, 40, &quit, &model, &state);
        assert_eq!(footer_of(&text, " Quit? "), quit_keys(DialogButton::Cancel));
        assert!(buttons_of(&text, " Quit? ").contains("\u{25b8} [ Cancel ]"));
        // Closing the Cancel-focused dialog resets the focus for the next opening.
        match route(
            &quit,
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Esc must return to the table"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);

        // Result: one button, `[ Close ]`; movement keys are inert.
        let confirm = Screen::Confirm {
            lines: driver.plan.clone(),
        };
        let result = match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(screen @ Screen::Result { .. }) => screen,
            _ => panic!("Enter on the confirmation must land on the result screen"),
        };
        assert_eq!(state.dialog_button, DialogButton::Ok);
        let text = frame_text(100, 40, &result, &model, &state);
        assert_eq!(footer_of(&text, " Result "), RESULT_KEYS);
        assert!(buttons_of(&text, " Result ").contains("\u{25b8} [ Close ]"));
        for key in movement {
            match route(&result, key, false, &model, &mut state, &mut driver, SCREEN) {
                Route::Stay(Screen::Result { .. }) => {}
                _ => panic!("{key:?} must stay on the result screen"),
            }
            assert_eq!(state.dialog_button, DialogButton::Ok);
        }

        // A Cancel-focused dialog closed and reopened opens with `[ OK ]` focused again.
        let confirm = confirm_screen();
        match route(
            &confirm,
            KeyCode::Right,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Right must toggle the focus"),
        }
        assert_eq!(state.dialog_button, DialogButton::Cancel);
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Enter on Cancel must close the dialog"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);
        driver.warnings.clear();
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("reopening must show the confirmation"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);

        // `open_plan` resets the focus itself, not only the close edge: a Cancel left in the state
        // cannot carry into the next confirmation the table opens.
        state.dialog_button = DialogButton::Cancel;
        match route(
            &Screen::Table,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Enter on the table must open the confirmation"),
        }
        assert_eq!(state.dialog_button, DialogButton::Ok);
    }

    /// `Enter` with `[ Cancel ]` focused closes the dialog without calling the writer or asking for
    /// the sudo line; moving to `[ OK ]` and pressing `Enter` does the run's own action
    /// (docs/spec/tui.md, TUI-9 and TUI-10).
    #[test]
    fn enter_on_cancel_closes_without_writing_or_printing_the_sudo_line() {
        let (entries, facts, rejected) = fixture();
        for root in [true, false] {
            let model = Model {
                entries: &entries,
                facts: &facts,
                rejected: &rejected,
                root,
            };
            let mut state = State::new(&model);
            let mut driver = fake(root);
            let confirm = confirm_screen();

            state.dialog_button = DialogButton::Cancel;
            match route(
                &confirm,
                KeyCode::Enter,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Table) => {}
                _ => panic!("Enter on Cancel must close the confirmation to the table"),
            }
            assert_eq!(driver.commits, 0, "Enter on Cancel called the writer");
            assert_eq!(
                driver.sudo_calls.get(),
                0,
                "Enter on Cancel asked for the sudo line"
            );
            assert_eq!(state.dialog_button, DialogButton::Ok);

            state.dialog_button = DialogButton::Cancel;
            let warnings = Screen::Warnings {
                lines: vec![String::from("a plan")],
                warnings: vec![String::from("http only")],
            };
            match route(
                &warnings,
                KeyCode::Enter,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Table) => {}
                _ => panic!("Enter on Warnings Cancel must close to the table"),
            }
            assert_eq!(driver.prepares, 0, "Warnings Cancel built a plan");
            assert_eq!(driver.commits, 0, "Warnings Cancel wrote a plan");
            assert_eq!(driver.sudo_calls.get(), 0);
            assert_eq!(state.dialog_button, DialogButton::Ok);

            state.toggle(&model);
            let checked_before = state.checked.clone();
            let quit = Screen::Quit {
                lines: quit_lines(&model, &state),
            };
            state.dialog_button = DialogButton::Cancel;
            match route(
                &quit,
                KeyCode::Enter,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Table) => {}
                _ => panic!("Enter on Quit Cancel must return to the table"),
            }
            assert_eq!(state.checked, checked_before, "Quit Cancel changed a check");
            assert_eq!(state.dialog_button, DialogButton::Ok);

            // Cancel-focused, moved to OK with one key, then Enter: the run's own action.
            state.dialog_button = DialogButton::Cancel;
            match route(
                &confirm,
                KeyCode::Right,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Confirm { .. }) => {}
                _ => panic!("Right must toggle the focus and stay on the dialog"),
            }
            assert_eq!(state.dialog_button, DialogButton::Ok);
            match route(
                &confirm,
                KeyCode::Enter,
                false,
                &model,
                &mut state,
                &mut driver,
                SCREEN,
            ) {
                Route::Stay(Screen::Result { exit, .. }) => {
                    assert_eq!(exit, if root { 0 } else { 3 });
                }
                _ => panic!("Enter on OK must reach the result screen"),
            }
            if root {
                assert_eq!(driver.commits, 1, "root Enter on OK must write once");
                assert_eq!(driver.sudo_calls.get(), 0);
            } else {
                assert_eq!(
                    driver.commits, 0,
                    "a non-root run must never call the writer"
                );
                assert_eq!(
                    driver.sudo_calls.get(),
                    1,
                    "non-root Enter on OK prints the sudo line"
                );
            }

            // A Cancel-focused confirmation draws the cancel footer and no `sudo` line, root or not.
            state.dialog_button = DialogButton::Cancel;
            let text = frame_text(100, 40, &confirm, &model, &state);
            let rows = content_rows(&text, " Apply changes? ");
            assert_eq!(
                rows.last().map(String::as_str),
                Some(confirm_keys(root, DialogButton::Cancel))
            );
            assert!(
                !rows.concat().contains("sudo"),
                "a Cancel-focused confirmation drew a sudo line: {rows:?}"
            );
            assert!(!rows.concat().contains("write"), "{rows:?}");
        }
    }

    /// Every footer names the focused button's action, and the too-small footer wins whichever
    /// button is focused (docs/spec/tui.md, TUI-9 and TUI-14).
    #[test]
    fn every_dialog_footer_names_the_focused_button_action() {
        assert_eq!(
            confirm_keys(true, DialogButton::Ok),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter write \u{b7} Esc back"
        );
        assert_eq!(
            confirm_keys(false, DialogButton::Ok),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter print sudo line \u{b7} Esc back"
        );
        assert_eq!(
            confirm_keys(true, DialogButton::Cancel),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter cancel \u{b7} Esc back"
        );
        assert_eq!(
            warnings_keys(DialogButton::Ok),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter continue \u{b7} Esc back"
        );
        assert_eq!(
            warnings_keys(DialogButton::Cancel),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter cancel \u{b7} Esc back"
        );
        assert_eq!(
            quit_keys(DialogButton::Ok),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter quit \u{b7} Esc back"
        );
        assert_eq!(
            quit_keys(DialogButton::Cancel),
            "\u{2190}\u{2192}/Tab focus \u{b7} Enter cancel \u{b7} Esc back"
        );
        assert_eq!(
            HELP_KEYS,
            "Enter close \u{b7} Esc/? close \u{b7} Ctrl-C quit"
        );
        assert_eq!(
            RESULT_KEYS,
            "Enter close \u{b7} Esc/q quit \u{b7} Ctrl-C quit"
        );
        for footer in [
            confirm_keys(true, DialogButton::Ok),
            confirm_keys(false, DialogButton::Ok),
            confirm_keys(true, DialogButton::Cancel),
            warnings_keys(DialogButton::Ok),
            warnings_keys(DialogButton::Cancel),
            quit_keys(DialogButton::Ok),
            quit_keys(DialogButton::Cancel),
            HELP_KEYS,
            RESULT_KEYS,
        ] {
            assert!(!footer.contains('\n'), "the footer is one line: {footer}");
            assert!(!footer.contains('y'), "the footer names `y`: {footer}");
        }
        assert!(!confirm_keys(false, DialogButton::Ok).contains("write"));
        assert!(!confirm_keys(false, DialogButton::Cancel).contains("write"));

        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let lines = tall_plan();
        let needs = plan_rows(&lines, 80);
        let expected = too_small_footer(needs, 10);
        assert_eq!(
            expected,
            format!("too small: needs {needs} rows, has 10 \u{b7} Esc back")
        );
        for button in [DialogButton::Ok, DialogButton::Cancel] {
            let mut state = State::new(&model);
            state.dialog_button = button;
            let confirm = Screen::Confirm {
                lines: lines.clone(),
            };
            let text = frame_text(80, 10, &confirm, &model, &state);
            let footer = footer_of(&text, " Apply changes? ");
            assert_eq!(footer, expected, "confirm {button:?}: {text}");
            assert!(!footer.contains("\u{2190}\u{2192}/Tab focus"), "{footer}");
            assert!(!footer.contains("Enter write"), "{footer}");
            assert!(!footer.contains("Enter cancel"), "{footer}");
            let warnings = Screen::Warnings {
                lines: lines.clone(),
                warnings: vec![String::from("http only")],
            };
            let text = frame_text(80, 10, &warnings, &model, &state);
            let footer = footer_of(&text, " Before you confirm ");
            assert_eq!(footer, expected, "warnings {button:?}: {text}");
            assert!(!footer.contains("Enter continue"), "{footer}");
            assert!(!footer.contains("Enter cancel"), "{footer}");
        }
    }

    /// A wrapped key-map row keeps its 17-cell label column and hangs its continuation under the
    /// body; a box too narrow for that column falls back to flush wrapping, and plan and warning
    /// rows always wrap flush (docs/spec/tui.md, TUI-16).
    #[test]
    fn a_wrapped_keymap_row_keeps_its_label_column() {
        let hanging = " ".repeat(17);
        let line = "Left / Right     switch pocket, or move between dialog buttons";
        let rows = wrapped_keymap(line, 54);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0], &line[..47], "{rows:?}");
        assert_eq!(rows[1], format!("{hanging}dialog buttons"), "{rows:?}");
        assert_eq!(
            rows.join(" ").split_whitespace().collect::<Vec<_>>(),
            line.split_whitespace().collect::<Vec<_>>()
        );

        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let text = frame_text(80, 24, &Screen::Help, &model, &state);
        let drawn = content_rows(&text, " Help ");
        assert_eq!(drawn[1], &line[..47], "{text}");
        assert_eq!(drawn[2], format!("{hanging}dialog buttons"), "{text}");
        let body = drawn.concat();
        assert!(!body.contains('\u{2026}'), "the key map cut a row: {text}");

        let text = frame_text(120, 40, &Screen::Help, &model, &state);
        assert!(
            text.contains(line),
            "a 78-cell box wrapped a row that fits: {text}"
        );

        // A 24-column frame leaves 16 cells of content: too narrow for the 17-cell label column, so
        // the row wraps flush with no hanging indent and loses nothing.
        assert_eq!(box_content(24), 16);
        let flush = wrapped_keymap(line, 16);
        assert_eq!(flush, wrapped(line, 16));
        assert!(
            flush[1..].iter().all(|row| !row.starts_with(&hanging)),
            "a narrow box hung its continuation: {flush:?}"
        );
        assert!(!flush.iter().any(|row| row.contains('\u{2026}')));
        assert_eq!(
            flush.join(" ").split_whitespace().collect::<Vec<_>>(),
            line.split_whitespace().collect::<Vec<_>>()
        );

        // A 26-column frame leaves 18 cells: the label column plus one body cell, so the
        // continuation still hangs at content cell 17.
        assert_eq!(box_content(26), 18);
        let narrow = wrapped_keymap(line, 18);
        assert!(narrow.len() > 2, "{narrow:?}");
        assert!(narrow[1].starts_with(&hanging), "{narrow:?}");
        let carried: String = narrow[1..]
            .iter()
            .map(|row| row.strip_prefix(&hanging).expect("hanging indent"))
            .collect();
        assert_eq!(
            carried.split_whitespace().collect::<String>(),
            "switchpocket,ormovebetweendialogbuttons"
        );
        assert!(!carried.contains('\u{2026}'), "{narrow:?}");

        // A long warning wraps flush: continuation starts at content column 0, no ellipsis.
        let warning = "the mirror is near the lag limit ".repeat(4);
        let rows = wrapped(warning.trim_end(), 54);
        assert!(rows.len() >= 3, "{rows:?}");
        assert!(
            rows[1..].iter().all(|row| !row.starts_with(' ')),
            "{rows:?}"
        );
        assert!(!rows.iter().any(|row| row.contains('\u{2026}')));
        assert_eq!(
            rows.join(" ").split_whitespace().collect::<Vec<_>>(),
            warning.split_whitespace().collect::<Vec<_>>()
        );

        // A long plan line wraps flush and keeps its prefix's colour on every wrapped row.
        let added = format!(
            "+ deb https://b.example/ubuntu noble main {}",
            "a".repeat(70)
        );
        let removed = format!(
            "- deb http://a.example/ubuntu noble main {}",
            "a".repeat(70)
        );
        let lines = vec![added.clone(), removed.clone()];
        let confirm = Screen::Confirm { lines };
        let buffer = buffer_of(80, 20, &confirm, &model, &state, Palette::new(Depth::True));
        let text = frame_text(80, 20, &confirm, &model, &state);
        let (top, left, _) = dialog_box(&text, " Apply changes? ");
        let content = usize::from(box_content(80));
        let added_rows = wrapped(&visible(&added), content).len();
        let removed_rows = wrapped(&visible(&removed), content).len();
        assert!(added_rows > 1, "{added_rows}");
        let body = Token::Body.colour(Depth::True).expect("body");
        let error = Token::Error.colour(Depth::True).expect("error");
        for offset in 0..added_rows {
            let cell = &buffer[((left + 3) as u16, (top + 1 + offset) as u16)];
            assert_eq!(
                cell.fg, body,
                "an added row lost its Body colour at row {offset}"
            );
            assert_ne!(
                cell.symbol(),
                " ",
                "a continuation row did not start at content column 0"
            );
        }
        for offset in 0..removed_rows {
            let cell = &buffer[((left + 3) as u16, (top + 1 + added_rows + offset) as u16)];
            assert_eq!(
                cell.fg, error,
                "a removed row lost its Error colour at row {offset}"
            );
            assert_ne!(
                cell.symbol(),
                " ",
                "a continuation row did not start at content column 0"
            );
        }
    }

    /// The too-small confirmation keeps its button row, and `[ Cancel ]` and `Esc` still close it
    /// while `[ OK ]` is inert; the too-small footer wins in either focus state
    /// (docs/spec/tui.md, TUI-9 and TUI-14).
    #[test]
    fn the_too_small_confirmation_keeps_its_buttons_and_cancel_still_closes() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let mut state = State::new(&model);
        let mut driver = fake(false);
        let lines = tall_plan();
        let needs = plan_rows(&lines, 80);
        let expected = too_small_footer(needs, 10);
        assert!(needs > 10);
        assert!(!plan_fits(&lines, Rect::new(0, 0, 80, 24)));

        let screen = Screen::Confirm {
            lines: lines.clone(),
        };
        let text = frame_text(80, 10, &screen, &model, &state);
        let rows = content_rows(&text, " Apply changes? ");
        let buttons = &rows[rows.len() - 2];
        assert!(
            buttons.contains("[ OK ]") && buttons.contains("[ Cancel ]"),
            "{text}"
        );
        assert_eq!(rows.last().map(String::as_str), Some(expected.as_str()));
        assert!(!text.contains("Enter write"), "{text}");
        assert!(!text.contains("Enter cancel"), "{text}");

        // OK focused, too small: Enter is inert and nothing is written.
        let small = Rect::new(0, 0, 80, 10);
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            small,
        ) {
            Route::Stay(Screen::Confirm { lines: kept }) => assert_eq!(kept, lines),
            _ => panic!("Enter on OK must be inert while the plan does not fit"),
        }
        assert_eq!(driver.commits, 0);
        assert_eq!(state.dialog_button, DialogButton::Ok);

        // Move to Cancel: the redrawn footer is still the too-small one, and Enter closes.
        match route(
            &screen,
            KeyCode::Right,
            false,
            &model,
            &mut state,
            &mut driver,
            small,
        ) {
            Route::Stay(Screen::Confirm { .. }) => {}
            _ => panic!("Right must toggle the focus"),
        }
        assert_eq!(state.dialog_button, DialogButton::Cancel);
        let text = frame_text(80, 10, &screen, &model, &state);
        let rows = content_rows(&text, " Apply changes? ");
        assert_eq!(rows.last().map(String::as_str), Some(expected.as_str()));
        assert!(
            !rows.concat().contains("\u{2190}\u{2192}/Tab focus"),
            "an undersized Cancel-focused dialog drew its normal bar: {text}"
        );
        match route(
            &screen,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            small,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Enter on Cancel must close even when the dialog does not fit"),
        }
        assert_eq!(driver.commits, 0);
        assert_eq!(driver.sudo_calls.get(), 0);
        assert_eq!(state.dialog_button, DialogButton::Ok);

        // Esc also closes the undersized confirmation.
        match route(
            &screen,
            KeyCode::Esc,
            false,
            &model,
            &mut state,
            &mut driver,
            small,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Esc must close the confirmation"),
        }

        // The undersized warnings dialog draws the same too-small footer in both focus states.
        let warnings = Screen::Warnings {
            lines: lines.clone(),
            warnings: vec![String::from("http only")],
        };
        for button in [DialogButton::Ok, DialogButton::Cancel] {
            state.dialog_button = button;
            let text = frame_text(80, 10, &warnings, &model, &state);
            let footer = footer_of(&text, " Before you confirm ");
            assert_eq!(footer, expected, "warnings {button:?}: {text}");
        }
        state.dialog_button = DialogButton::Ok;

        // On a terminal that can hold the plan, Enter on OK writes once.
        let mut root_state = State::new(&model);
        let mut root_driver = fake(true);
        let printable = Screen::Confirm {
            lines: vec![String::from(
                "  sources.list  http://a.example  ->  https://b.example",
            )],
        };
        match route(
            &printable,
            KeyCode::Enter,
            false,
            &model,
            &mut root_state,
            &mut root_driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Result { exit, .. }) => assert_eq!(exit, 0),
            _ => panic!("Enter on OK must write once the plan fits"),
        }
        assert_eq!(root_driver.commits, 1);
    }

    /// The arming rules key on `Enter` alone and never on the focused button: an unarmed `Enter` is
    /// discarded whichever button is focused, a focus key changes no arming state, and the redraw a
    /// focus key causes arms only through the draw-and-drain rule
    /// (docs/spec/tui.md, TUI-9 and TUI-10).
    #[test]
    fn arming_still_keys_on_enter_alone_when_the_focus_moves() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: true,
        };
        let confirm = confirm_screen();
        for button in [DialogButton::Ok, DialogButton::Cancel] {
            let mut state = State::new(&model);
            let mut driver = fake(true);
            state.dialog_button = button;

            // An unarmed `Enter` is discarded whichever button is focused.
            assert!(
                unarmed_enter(&confirm, KeyCode::Enter, false),
                "an unarmed Enter was not discarded with {button:?} focused"
            );
            assert!(!unarmed_enter(&confirm, KeyCode::Right, false));

            // Moving the focus toggles, leaves the arming flag to its caller, and calls no driver.
            let mut area = SCREEN;
            let armed = false;
            match route(
                &confirm,
                KeyCode::Right,
                false,
                &model,
                &mut state,
                &mut driver,
                area,
            ) {
                Route::Stay(Screen::Confirm { .. }) => {}
                _ => panic!("Right must stay on the confirmation"),
            }
            assert_eq!(driver.commits, 0, "a focus key called the writer");
            assert_eq!(
                driver.sudo_calls.get(),
                0,
                "a focus key asked for the sudo line"
            );
            assert!(!armed, "a focus key armed the dialog by itself");

            // An empty drain arms the dialog, whichever button is focused.
            let mut armed_state = false;
            assert!(!post_draw_confirm(
                &confirm,
                &mut area,
                &mut armed_state,
                || Ok(false),
                || Err(std::io::Error::other("empty")),
                |_| Ok(()),
            ));
            assert!(
                armed_state,
                "an empty drain did not arm the dialog with {button:?} focused"
            );

            // A queued Enter is read and discarded by the drain, and the drained-to-empty queue
            // arms the redraw; it never reaches route (TUI-10).
            let queued = RefCell::new(VecDeque::from([press(KeyCode::Enter)]));
            let mut armed_state = false;
            assert!(!post_draw_confirm(
                &confirm,
                &mut area,
                &mut armed_state,
                || Ok(!queued.borrow().is_empty()),
                || next_event(&queued),
                |_| Ok(()),
            ));
            assert!(
                queued.borrow().is_empty(),
                "the drain left the Enter queued"
            );
            assert!(
                armed_state,
                "the drained-to-empty queue did not arm the dialog with {button:?} focused"
            );

            // A bounded drain fails closed: the dialog stays unarmed.
            let mut armed_state = false;
            assert!(!post_draw_confirm(
                &confirm,
                &mut area,
                &mut armed_state,
                || Ok(true),
                || Ok(press(KeyCode::Char('a'))),
                |_| Ok(()),
            ));
            assert!(
                !armed_state,
                "a bounded drain armed the dialog with {button:?} focused"
            );

            // A resize among the drained events is honoured and answers `true`, unarmed, so the loop
            // redraws before anything can arm.
            let mut armed_state = false;
            let mut resized = 0usize;
            let queued = RefCell::new(VecDeque::from([Event::Resize(80, 12)]));
            assert!(post_draw_confirm(
                &confirm,
                &mut area,
                &mut armed_state,
                || Ok(!queued.borrow().is_empty()),
                || next_event(&queued),
                |_| {
                    resized += 1;
                    Ok(())
                },
            ));
            assert_eq!(resized, 1, "the resize was not honoured");
            assert_eq!(area, Rect::new(0, 0, 80, 12));
            assert!(!armed_state, "a resize armed the dialog before the redraw");
        }

        // After arming, Enter with Cancel focused closes with no write; with OK focused it writes.
        let mut state = State::new(&model);
        let mut driver = fake(true);
        state.dialog_button = DialogButton::Cancel;
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Table) => {}
            _ => panic!("Enter on an armed Cancel must close the dialog"),
        }
        assert_eq!(driver.commits, 0);
        assert_eq!(driver.sudo_calls.get(), 0);
        state.dialog_button = DialogButton::Ok;
        match route(
            &confirm,
            KeyCode::Enter,
            false,
            &model,
            &mut state,
            &mut driver,
            SCREEN,
        ) {
            Route::Stay(Screen::Result { .. }) => {}
            _ => panic!("Enter on an armed OK must write"),
        }
        assert_eq!(driver.commits, 1);

        // Through the loop's own helper: Right then Enter closes with no write, two Rights and
        // Enter write once.
        let mut driver = fake(true);
        let queued = RefCell::new(VecDeque::new());
        let mut keys = VecDeque::from([press(KeyCode::Right), press(KeyCode::Enter)]);
        let (_drawn, _resized, _armed_at, commits, screen) = confirm_flow(
            true,
            confirm.clone(),
            SCREEN,
            true,
            &queued,
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(commits, 0, "Cancel Enter wrote through the loop");
        assert_eq!(screen_name(&screen), "the table");

        let mut driver = fake(true);
        let queued = RefCell::new(VecDeque::new());
        let mut keys = VecDeque::from([
            press(KeyCode::Right),
            press(KeyCode::Right),
            press(KeyCode::Enter),
        ]);
        let (_drawn, _resized, _armed_at, commits, screen) = confirm_flow(
            true,
            confirm.clone(),
            SCREEN,
            true,
            &queued,
            &mut keys,
            &mut driver,
            |_| Ok(()),
        );
        assert_eq!(commits, 1, "OK Enter did not write once through the loop");
        assert_eq!(screen_name(&screen), "the result");
    }

    /// The fixture confirmation the table opens fits an 80x24 frame with its button row, draws no
    /// ellipsis and shows its whole footer (docs/spec/tui.md, TUI-14 and TUI-16).
    #[test]
    fn the_fixture_plan_fits_the_80x24_frame_with_its_button_row() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let state = State::new(&model);
        let lines = fake(false).plan;
        assert!(
            plan_fits(&lines, Rect::new(0, 0, 80, 24)),
            "the fixture plan does not fit 80x24: {}",
            plan_rows(&lines, 80)
        );
        let screen = Screen::Confirm { lines };
        let text = frame_text(80, 24, &screen, &model, &state);
        assert!(!text.contains('\u{2026}'), "{text}");
        let rows = content_rows(&text, " Apply changes? ");
        assert_eq!(
            rows.last().map(String::as_str),
            Some(confirm_keys(false, DialogButton::Ok))
        );
        let buttons = &rows[rows.len() - 2];
        assert!(
            buttons.contains("\u{25b8} [ OK ]") && buttons.contains("  [ Cancel ]"),
            "{buttons:?}"
        );
    }

    /// `plan_rows` counts the same rows the box draws: five chrome rows plus the wrapped content at
    /// the padded content column, measured through `visible` exactly as the drawing wraps it
    /// (docs/spec/tui.md, TUI-14 and TUI-16).
    #[test]
    fn plan_rows_counts_the_same_rows_the_box_draws() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
            root: false,
        };
        let fixture_plan = fake(false).plan;
        let warnings = vec![String::from(
            "mirror.example is served over http only, which this run will not accept, and the warning is long enough to wrap at every width the box draws",
        )];
        let backup = vec![String::from(
            "  backup: /var/backups/apt-scout/2026-11-12T082900Z/a-long-backup-directory-name-that-wraps",
        )];
        let cases: Vec<Vec<String>> = vec![fixture_plan, tall_plan(), warnings, backup];
        for width in [30u16, 80, 120, 160] {
            for lines in &cases {
                let needs = plan_rows(lines, width);
                let screen = Screen::Confirm {
                    lines: lines.clone(),
                };
                // Measured uncapped: rendering at `needs` tall would clip an undercounted box to
                // the frame and hide the mismatch this loop is about.
                let tall = frame_text(width, 200, &screen, &model, &State::new(&model));
                let rows = dialog_rows(&tall, " Apply changes? ");
                assert_eq!(
                    rows.len() + 2,
                    usize::from(needs),
                    "the box at {width} is not plan_rows tall: {tall}"
                );
                let text = frame_text(width, needs, &screen, &model, &State::new(&model));
                let body = content_rows(&text, " Apply changes? ");
                assert_eq!(
                    body.len() - 3,
                    usize::from(needs) - 5,
                    "the content count at {width} is not needs - 5"
                );
                let content = usize::from(box_content(width));
                let expected_footer: String = confirm_keys(false, DialogButton::Ok)
                    .chars()
                    .take(content)
                    .collect::<String>()
                    .trim_end()
                    .to_string();
                assert_eq!(
                    body.last().map(String::as_str),
                    Some(expected_footer.as_str()),
                    "the last row at {width} is not the footer: {text}"
                );

                let mut state = State::new(&model);
                let short = Rect::new(0, 0, width, needs - 1);
                assert!(!plan_fits(lines, short), "needs - 1 fitted at {width}");
                assert!(
                    !plan_opens(lines, short, &mut state),
                    "needs - 1 opened at {width}"
                );
                assert_eq!(state.too_small.map(|notice| notice.needs), Some(needs));
            }
        }

        // Parity: an escape spelling of a control byte and the raw byte measure and draw the same
        // one-cell `\u{241b}`, so `plan_rows` counts what the box draws.
        let escaped = format!("  {}", "\\x1b".repeat(30));
        let raw = format!("  {}", "\u{1b}".repeat(30));
        for width in [30u16, 80, 120, 160] {
            let measured_escape = plan_rows(std::slice::from_ref(&escaped), width);
            let measured_raw = plan_rows(std::slice::from_ref(&raw), width);
            assert_eq!(
                measured_escape, measured_raw,
                "escape spelling and raw control byte measured differently at {width}"
            );
            let screen = Screen::Confirm {
                lines: vec![escaped.clone()],
            };
            let tall = frame_text(width, 200, &screen, &model, &State::new(&model));
            let measured = dialog_rows(&tall, " Apply changes? ");
            assert_eq!(
                measured.len() + 2,
                usize::from(measured_escape),
                "the escape box at {width} is not plan_rows tall: {tall}"
            );
            let text = frame_text(width, measured_escape, &screen, &model, &State::new(&model));
            let rows = content_rows(&text, " Apply changes? ");
            assert_eq!(
                rows.len() - 3,
                usize::from(measured_escape) - 5,
                "the escape line drew a different row count at {width}"
            );
            assert_eq!(
                rows.concat().matches('\u{241b}').count(),
                30,
                "the escape line did not draw 30 one-cell marks: {text}"
            );
            assert!(!rows.concat().contains("\\x1b"), "{text}");
        }
    }
}
