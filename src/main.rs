//! Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

mod accept;
mod cargo;
mod code;
mod compare;
mod draw;
mod picture;
mod process;
mod profile;
mod reach;
mod record;
mod rune;
mod scene;
mod trace;
mod tree;

use std::io::Write;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "rune-goldens", version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Draws an app's scenes without a screen: `<scene>.png` and `<scene>.a11y.json` for each, and `renderer.json`.
    ///
    /// The app is a Rune app built with Rune's `tooling`. Exit code 0: every scene is drawn. 2: none is kept.
    #[command(group = clap::ArgGroup::new("source").required(true).args(["app", "manifest"]))]
    Draw {
        /// The app, built.
        #[arg(long)]
        app: Option<PathBuf>,
        /// The app's Cargo.toml: it is built first, with `cargo build --locked`.
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// The program to build, when the package has several.
        #[arg(long, requires = "manifest")]
        bin: Option<String>,
        /// The folder to make. It may exist if it is empty.
        #[arg(long)]
        out: PathBuf,
        /// The Vulkan manifest of llvmpipe, such as `/usr/share/vulkan/icd.d/lvp_icd.json`, the default.
        #[arg(long)]
        driver: Option<PathBuf>,
        /// How many scenes to draw at once. By default as many as the machine has cores.
        #[arg(long)]
        jobs: Option<NonZeroUsize>,
        /// The most seconds one scene may take.
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=3600))]
        timeout: u64,
        /// Saves what each scene reaches, its code and the files it reads, to this file. For main. Needs strace.
        #[arg(long, value_name = "FILE", requires = "manifest", conflicts_with_all = ["app", "scenes", "reach"])]
        map: Option<PathBuf>,
        /// Draws only the scenes that a change since this map reaches, and takes the others from `--goldens`.
        #[arg(long, value_name = "FILE", requires_all = ["manifest", "goldens"], conflicts_with = "app")]
        reach: Option<PathBuf>,
        /// With `--reach`: the folder of saved pictures and trees.
        #[arg(long, value_name = "DIR", requires = "reach")]
        goldens: Option<PathBuf>,
        /// The scenes to draw. By default all the app lists.
        scenes: Vec<String>,
    },
    /// Compares the pictures (`<scene>.png`) and trees (`<scene>.a11y.json`) of two folders.
    ///
    /// Exit code 0: all match. 1: something differs, or a golden has no new file. 2: no answer, for example a scene
    /// with no golden, an empty ACTUAL, a file that can't be read, or folders drawn with another renderer or fonts, as
    /// their `renderer.json` says.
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
    /// Exit code 0: accepted. 2: not, and nothing was changed: an unknown scene, a file that can't be read, or new files
    /// drawn with another renderer or fonts than goldens that would stay.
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
        Command::Draw { app, manifest, bin, out, driver, jobs, timeout, map, reach, goldens, scenes } => {
            let app = match (app, manifest) {
                (Some(program), _) => draw::App::Program(program),
                (None, manifest) => draw::App::Build { manifest: manifest.unwrap_or_default(), bin },
            };
            let jobs = jobs.or_else(|| std::thread::available_parallelism().ok()).map_or(1, NonZeroUsize::get);
            let reach = match (map, reach) {
                (Some(map), _) => draw::Reach::Record(map),
                (None, Some(map)) => draw::Reach::Use { map, goldens: goldens.unwrap_or_default() },
                (None, None) => draw::Reach::Off,
            };
            draw::run(&draw::Options { app, out, driver, jobs, timeout: Duration::from_secs(timeout), scenes, reach })
        }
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
