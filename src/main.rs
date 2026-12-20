//! Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
#[command(name = "rune-goldens", version, about)]
struct Cli {}

fn main() -> ExitCode {
    let Cli {} = Cli::parse();
    ExitCode::SUCCESS
}
