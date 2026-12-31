mod cli;
mod commands;
mod tui;

use std::io;
use std::process::ExitCode as ProcessExitCode;

use clap::Parser;
use windust_catalog::{Catalog, CatalogSyncConfig};
use windust_core::WinDustPaths;
use windust_winops::RealSystemBackend;

use crate::cli::Cli;
use crate::commands::{CliError, ExitCode, execute_command_with_lang};

fn main() -> ProcessExitCode {
    match run() {
        Ok(()) => ProcessExitCode::from(ExitCode::Success as u8),
        Err(err) => {
            let mut stderr = io::stderr().lock();
            err.write_stderr(&mut stderr);
            ProcessExitCode::from(err.code.as_i32() as u8)
        }
    }
}

fn run() -> Result<(), CliError> {
    let cli = Cli::parse();
    let lang = cli.resolved_lang();
    let paths = WinDustPaths::resolve()?;
    let backend = RealSystemBackend::new()?;

    match cli.command {
        None => {
            let loaded = Catalog::load_best(&paths.cache, &CatalogSyncConfig::default());
            tui::run_tui(&backend, &loaded.catalog, paths, loaded.trust, lang)
        }
        Some(ref command) => {
            let mut stdout = io::stdout().lock();
            let mut stdin = io::stdin().lock();
            execute_command_with_lang(command, lang, &backend, paths, &mut stdout, &mut stdin)
        }
    }
}
