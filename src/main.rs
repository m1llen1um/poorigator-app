use std::process::ExitCode;

use clap::{Parser, Subcommand};
use poorigator::{daemon, gui};

/// A poor man's Navigator for the ZSA Voyager, powered by a Logitech M575.
/// With no subcommand, opens the window.
#[derive(Parser)]
#[command(version, propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the background part that owns the Voyager, the M575 and the virtual scroll device.
    /// Started at login by the systemd user service.
    Daemon,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        None => {
            if let Err(e) = gui::run() {
                eprintln!("poorigator: {e}");
                return ExitCode::FAILURE;
            }
        }
        Some(Command::Daemon) => {
            if let Err(e) = daemon::Paths::from_env().and_then(|paths| daemon::run(&paths)) {
                eprintln!("poorigator daemon: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
