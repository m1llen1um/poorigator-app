use clap::{Parser, Subcommand};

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

fn main() {
    match Cli::parse().command {
        None => println!("poorigator: the window is not built yet"),
        Some(Command::Daemon) => {
            println!("poorigator daemon: the background mode is not built yet")
        }
    }
}
