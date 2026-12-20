//! Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

use std::process::ExitCode;

use clap::Parser;

/// No answer: nothing was done.
const NO_ANSWER: u8 = 2;

#[derive(Parser)]
#[command(name = "rune-goldens", version, about)]
struct Cli {}

fn main() -> ExitCode {
    let Cli {} = Cli::parse();
    eprintln!("rune-goldens: nothing is built yet, so nothing was done");
    ExitCode::from(NO_ANSWER)
}
