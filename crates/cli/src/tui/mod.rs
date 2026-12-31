pub mod app;
pub mod ui;

use std::io::{self, Stdout};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use windust_catalog::{Catalog, CatalogTrustState};
use windust_core::WinDustPaths;
use windust_core::i18n::Lang;
use windust_winops::SystemBackend;

use crate::commands::{CliError, ExitCode};
use crate::tui::app::TuiApp;

/// Restores terminal state cleanly (raw mode off, alternate screen exited, cursor visible).
fn restore_terminal_state() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
    let _ = execute!(io::stdout(), crossterm::cursor::Show);
}

/// RAII guard ensuring the terminal is ALWAYS restored when leaving TUI scope.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = match Terminal::new(backend) {
            Ok(term) => term,
            Err(err) => {
                restore_terminal_state();
                return Err(err);
            }
        };
        if let Err(err) = terminal.clear() {
            restore_terminal_state();
            return Err(err);
        }
        Ok(Self { terminal })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.terminal.show_cursor();
        restore_terminal_state();
    }
}

/// Launches the interactive 4-tab `ratatui` TUI with panic-safe terminal restoration.
pub fn run_tui(
    backend: &dyn SystemBackend,
    catalog: &Catalog,
    paths: WinDustPaths,
    catalog_trust: CatalogTrustState,
    lang: Lang,
) -> Result<(), CliError> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal_state();
        prev_hook(panic_info);
    }));

    let mut guard = TerminalGuard::enter().map_err(|e| {
        CliError::new(
            ExitCode::GeneralError,
            format!("Failed to initialize terminal UI: {e}"),
        )
    })?;

    let mut app = TuiApp::with_context(backend, catalog, paths, catalog_trust, lang);
    let result = event_loop(&mut guard.terminal, &mut app);
    drop(guard);

    result.map_err(|e| CliError::new(ExitCode::GeneralError, format!("TUI error: {e}")))
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut TuiApp<'_>,
) -> io::Result<()> {
    loop {
        terminal.draw(|frame| ui::draw(frame, app))?;

        if app.should_quit {
            return Ok(());
        }

        if event::poll(Duration::from_millis(120))?
            && let Event::Key(key) = event::read()?
        {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                app.should_quit = true;
                return Ok(());
            }
            app.handle_key(key.code);
        }
    }
}
