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
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::crossterm::terminal::{WindowSize, window_size};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};
use ratatui::{Frame, Terminal};

use crate::DetailFacts;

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

const HEADERS: [&str; 7] = [
    "",
    "rank",
    "host",
    "country",
    "latency",
    "throughput",
    "lag",
];
const FOOTER: &str =
    "q / Esc quit  ·  ↑ ↓ move  ·  Space toggle  ·  read only: this run changes nothing";

fn lag_cell(secs: i64) -> String {
    if secs < 0 {
        return "ahead".to_string();
    }
    let hours = secs / 3600;
    if hours < 48 {
        format!("{hours}h")
    } else {
        format!("{}d", hours / 24)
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
}

impl Model<'_> {
    /// Accepted mirrors first, in rank order, then the refused ones.
    fn len(&self) -> usize {
        self.entries.len() + self.rejected.len()
    }

    /// The key a row is remembered by: its URL, already escaped where the facts were built.
    ///
    /// A row is not keyed by its position: a refused row joining the table would move every
    /// position below it and print one mirror's facts beside another mirror's checkbox.
    fn key_of(&self, row: usize) -> Option<&str> {
        self.facts.get(row).map(|facts| facts.url.as_str())
    }
}

/// What the keys have changed so far: where the cursor is, and which mirrors are checked.
pub struct State {
    pub cursor: Option<usize>,
    /// The checked mirrors by URL, so the set cannot hold one mirror twice.
    pub checked: BTreeSet<String>,
}

impl State {
    /// The first row, with the recommended mirror checked: TUI-4's default.
    fn new(model: &Model<'_>) -> Self {
        let cursor = if model.len() == 0 { None } else { Some(0) };
        let mut checked = BTreeSet::new();
        if let Some(first) = model.entries.first()
            && first.recommended
            && let Some(key) = model.key_of(0)
        {
            checked.insert(key.to_string());
        }
        Self { cursor, checked }
    }

    /// The row under the cursor when it is an accepted mirror, `None` on a refused one.
    fn accepted(&self, model: &Model<'_>) -> Option<usize> {
        self.cursor.filter(|row| *row < model.entries.len())
    }

    fn is_checked(&self, model: &Model<'_>, row: usize) -> bool {
        model
            .key_of(row)
            .is_some_and(|key| self.checked.contains(key))
    }

    /// `Space` on a refused row changes nothing: TUI-4 says such a row is not checkable.
    fn toggle(&mut self, model: &Model<'_>) {
        let Some(row) = self.accepted(model) else {
            return;
        };
        let Some(key) = model.key_of(row) else {
            return;
        };
        if !self.checked.remove(key) {
            self.checked.insert(key.to_string());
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
fn table_rows(model: &Model<'_>, state: &State) -> Vec<Row<'static>> {
    let mut out: Vec<Row<'static>> = model
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let mark = if state.is_checked(model, index) {
                "[x]"
            } else {
                "[ ]"
            };
            Row::new(vec![
                Cell::from(mark),
                Cell::from((index + 1).to_string()),
                Cell::from(host_cell(entry)),
                Cell::from(entry.country.clone()),
                Cell::from(format!("{} ms", entry.latency_ms)),
                Cell::from(throughput_cell(entry.throughput_bps)),
                Cell::from(lag_cell(entry.lag_secs)),
            ])
        })
        .collect();
    for rejected in model.rejected {
        out.push(
            Row::new(vec![
                Cell::from(""),
                Cell::from(""),
                Cell::from(rejected.host.clone()),
                Cell::from(""),
                Cell::from("—"),
                Cell::from("—"),
                Cell::from(rejected.kind.clone()),
            ])
            .style(Style::default().add_modifier(Modifier::DIM)),
        );
    }
    out
}

/// One frame: the ranked table, the refused rows after it, the panel of the highlighted row, and
/// the footer of keys. Separate from [`run`] so a `TestBackend` can render it without a terminal.
pub fn draw(frame: &mut Frame, model: &Model<'_>, state: &State, list_source: &str) {
    let area = frame.area();
    // The panel's own width, minus the two border cells, is what a fact has to fit in.
    let inner = usize::from(area.width.saturating_sub(2));
    let lines = panel_lines(model, state, list_source, inner);
    // The panel keeps at most half the screen: a small terminal must still show a table.
    let panel_height = (lines.len() as u16 + 2)
        .min(area.height / 2)
        .min(area.height.saturating_sub(4));
    let areas = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(panel_height),
        Constraint::Length(1),
    ])
    .split(area);
    let widths = [
        Constraint::Length(3),
        Constraint::Length(4),
        Constraint::Percentage(40),
        Constraint::Length(8),
        Constraint::Length(10),
        Constraint::Length(12),
        Constraint::Length(12),
    ];
    let table = Table::new(table_rows(model, state), widths)
        .header(Row::new(HEADERS).style(Style::default().add_modifier(Modifier::BOLD)))
        .block(Block::bordered())
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut table_state = TableState::default();
    table_state.select(state.cursor);
    frame.render_stateful_widget(table, areas[0], &mut table_state);
    let body: Vec<Line> = lines.into_iter().map(Line::from).collect();
    frame.render_widget(
        Paragraph::new(body).block(Block::bordered().title(" Detail ")),
        areas[1],
    );
    frame.render_widget(Paragraph::new(FOOTER), areas[2]);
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
    out.push(clip(&format!("signature: {}", facts.signature_text), width));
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

/// Run until the user leaves. The terminal is restored on every exit path: `q`, `Esc`, Ctrl-C, a
/// read or draw error, and a panic (the hook restores before it chains to the previous one).
pub fn run(model: &Model<'_>, list_source: &str) -> io::Result<()> {
    let mut session = Session::start()?;
    let hooks = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
        let _ = execute!(io::stdout(), ratatui::crossterm::cursor::Show);
        hooks(info);
    }));
    let mut state = State::new(model);
    let outcome = loop {
        if let Err(error) = session
            .terminal
            .draw(|frame| draw(frame, model, &state, list_source))
        {
            break Err(error);
        }
        match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break Ok(()),
                KeyCode::Down | KeyCode::Char('j') => state.move_by(model, 1),
                KeyCode::Up | KeyCode::Char('k') => state.move_by(model, -1),
                KeyCode::Char(' ') => state.toggle(model),
                _ => {}
            },
            Ok(Event::Resize(width, height)) => {
                session.terminal.resize(Rect::new(0, 0, width, height)).ok();
            }
            Ok(_) => {}
            Err(error) => break Err(error),
        }
    };
    session.restore();
    outcome
}

#[cfg(test)]
mod tests {
    use super::{
        Entry, FALLBACK_AREA, Model, RejectedRow, State, area_of, clip, draw,
        primary_and_alternatives, scheme_of,
    };
    use crate::DetailFacts;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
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
            .draw(|frame| draw(frame, model, state, LIST))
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
        };
        let state = State::new(&model);
        let text = render(&model, &state);
        assert!(text.contains("q / Esc quit"), "{text}");
        assert!(text.contains("Space toggle"), "{text}");
        assert!(text.contains("read only"), "{text}");
    }

    #[test]
    fn an_empty_ranking_still_draws_its_header_and_footer() {
        let model = Model {
            entries: &[],
            facts: &[],
            rejected: &[],
        };
        let state = State::new(&model);
        let text = render(&model, &state);
        assert!(text.contains("host"), "{text}");
        assert!(text.contains("q / Esc quit"), "{text}");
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
        };
        let state = State::new(&model);
        let text = render(&model, &state);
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
        };
        let mut state = State::new(&model);
        state.move_by(&model, 1);
        state.toggle(&model);
        let (primary, alternatives) = primary_and_alternatives(&model, &state);
        assert_eq!(primary, Some(0));
        assert_eq!(alternatives, vec![1]);
        let text = render(&model, &state);
        assert!(text.contains("selected: primary mirror.example"), "{text}");
        assert!(text.contains("1 alternative"), "{text}");
    }

    #[test]
    fn checking_the_same_mirror_twice_unchecks_it() {
        let (entries, facts, rejected) = fixture();
        let model = Model {
            entries: &entries,
            facts: &facts,
            rejected: &rejected,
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
}
