//! The read-only TUI: one frame of the ranked table, a footer of keys, and `q` or `Esc` to leave.
//!
//! Nothing here decides anything and nothing here writes: the entries are what the pipeline already
//! ranked, and this module only shows them. The confirmation and the write are TUI-10's, and they
//! reach the writer through the same plan the default run builds.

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
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};
use ratatui::{Frame, Terminal};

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
const FOOTER: &str = "q / Esc quit  ·  ↑ ↓ move  ·  read only: this run changes nothing";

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

fn rows(entries: &[Entry]) -> Vec<Row<'static>> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let mark = if entry.recommended { "[x]" } else { "[ ]" };
            let host = if entry.verified {
                entry.host.clone()
            } else {
                format!("{} ?", entry.host)
            };
            Row::new(vec![
                Cell::from(mark),
                Cell::from((index + 1).to_string()),
                Cell::from(host),
                Cell::from(entry.country.clone()),
                Cell::from(format!("{} ms", entry.latency_ms)),
                Cell::from(throughput_cell(entry.throughput_bps)),
                Cell::from(lag_cell(entry.lag_secs)),
            ])
        })
        .collect()
}

/// Draw one frame. Separate from [`run`] so a `TestBackend` can render it without a terminal.
pub fn draw(frame: &mut Frame, entries: &[Entry], selected: Option<usize>) {
    let areas = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).split(frame.area());
    let widths = [
        Constraint::Length(3),
        Constraint::Length(4),
        Constraint::Percentage(40),
        Constraint::Length(8),
        Constraint::Length(10),
        Constraint::Length(12),
        Constraint::Length(6),
    ];
    let table = Table::new(rows(entries), widths)
        .header(Row::new(HEADERS).style(Style::default().add_modifier(Modifier::BOLD)))
        .block(Block::bordered())
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = TableState::default();
    state.select(selected);
    frame.render_stateful_widget(table, areas[0], &mut state);
    frame.render_widget(Paragraph::new(FOOTER), areas[1]);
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

/// Run until the user leaves. The terminal is restored on every exit path: `q`, `Esc`, Ctrl-C, a read
/// or draw error, and a panic (the hook restores before it chains to the previous one).
pub fn run(entries: &[Entry]) -> io::Result<()> {
    let mut session = Session::start()?;
    let hooks = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
        let _ = execute!(io::stdout(), ratatui::crossterm::cursor::Show);
        hooks(info);
    }));
    let mut selected = if entries.is_empty() { None } else { Some(0) };
    let outcome = loop {
        if let Err(error) = session
            .terminal
            .draw(|frame| draw(frame, entries, selected))
        {
            break Err(error);
        }
        match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break Ok(()),
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(index) = selected {
                        selected = Some((index + 1).min(entries.len().saturating_sub(1)));
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(index) = selected {
                        selected = Some(index.saturating_sub(1));
                    }
                }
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
    use super::{Entry, FALLBACK_AREA, area_of, draw};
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

    fn render(entries: &[Entry], selected: Option<usize>) -> String {
        let backend = TestBackend::new(92, 8);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, entries, selected))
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
        let text = render(&entries(), Some(0));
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
    fn the_recommended_mirror_is_checked_and_an_unverified_one_is_marked() {
        let text = render(&entries(), Some(0));
        assert!(text.contains("[x]"), "{text}");
        assert!(text.contains("[ ]"), "{text}");
        assert!(text.contains("slow.example ?"), "{text}");
    }

    #[test]
    fn the_footer_says_how_to_leave_and_that_the_run_is_read_only() {
        let text = render(&entries(), None);
        assert!(text.contains("q / Esc quit"), "{text}");
        assert!(text.contains("read only"), "{text}");
    }

    #[test]
    fn an_empty_ranking_still_draws_its_header_and_footer() {
        let text = render(&[], None);
        assert!(text.contains("host"), "{text}");
        assert!(text.contains("q / Esc quit"), "{text}");
    }
}
