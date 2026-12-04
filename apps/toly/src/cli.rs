use crate::commands::Command;
use clap::Parser;

/// Multi-account session and cooldown manager for subscription-authenticated AI CLIs.
#[derive(Debug, Parser)]
#[command(name = "toly", version = env!("TOLY_DISPLAY_VERSION"), about)]
pub struct Cli {
    /// Without one, opens the dashboard in a terminal and runs `ls` otherwise.
    #[command(subcommand)]
    pub command: Option<Command>,
}
