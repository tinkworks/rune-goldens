//! Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

mod accept;
mod compare;
mod picture;
mod scene;
mod tree;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "rune-goldens", version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compares the pictures (`<scene>.png`) and trees (`<scene>.a11y.json`) of two folders.
    ///
    /// Exit code 0: all match. 1: something differs, or a golden has no new file. 2: no answer, for example a scene
    /// with no golden, an empty ACTUAL, or a file that can't be read.
    Compare {
        /// The folder of saved pictures and trees.
        goldens: PathBuf,
        /// The folder of new ones.
        actual: PathBuf,
        /// The most a color channel (0 to 255, also for alpha) may differ and still be equal.
        #[arg(long, default_value_t = 0)]
        tolerance: u8,
        /// The most pixels that may differ in one picture. With no limit given, none may.
        #[arg(long)]
        max_diff_pixels: Option<u64>,
        /// The largest share of pixels, from 0 to 1, that may differ in one picture.
        #[arg(long, value_parser = share)]
        max_diff_share: Option<f64>,
        /// A folder to write a picture of each difference in, as `<scene>.diff.png`. It is made if it is missing.
        #[arg(long)]
        diff_dir: Option<PathBuf>,
    },
    /// Makes the new files of exactly the scenes named the goldens.
    ///
    /// Exit code 0: accepted. 2: not, and nothing was changed: an unknown scene, or a file that can't be read.
    Accept {
        /// The folder of saved pictures and trees. It must exist.
        #[arg(long)]
        goldens: PathBuf,
        /// The folder of new ones.
        #[arg(long)]
        actual: PathBuf,
        /// Scene names, such as `home`: files `home.png` and `home.a11y.json`.
        #[arg(required = true)]
        scenes: Vec<String>,
    },
}

fn share(text: &str) -> Result<f64, String> {
    let value: f64 = text.parse().map_err(|e| format!("{e}"))?;
    if (0.0..=1.0).contains(&value) { Ok(value) } else { Err("must be from 0 to 1".to_owned()) }
}

fn main() -> ExitCode {
    let outcome = match Cli::parse().command {
        Command::Compare { goldens, actual, tolerance, max_diff_pixels, max_diff_share, diff_dir } => {
            let options = compare::Options { tolerance, max_pixels: max_diff_pixels, max_share: max_diff_share, diff_dir };
            compare::run(&goldens, &actual, &options)
        }
        Command::Accept { goldens, actual, scenes } => accept::run(&goldens, &actual, &scenes),
    };
    // A closed output must not change the answer, which is the exit code.
    let _ = std::io::stdout().write_all(outcome.text.as_bytes());
    ExitCode::from(outcome.code)
}
