//! Builds an app with its own lock file and toolchain: as it is, or so that it says what each scene ran.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::profile;
use crate::scene::{escape, shown};

/// What a build that can be looked into is made of.
pub(crate) struct Built {
    pub(crate) program: PathBuf,
    /// The objects and `.rlib` archives that hold the app's code, each with the name of its crate.
    pub(crate) code: Vec<(String, PathBuf)>,
    /// What `rustc -vV` says: the version stands for the code of Rust's own libraries.
    pub(crate) toolchain: String,
    /// The C libraries build scripts link, and the folders those are looked for in.
    pub(crate) libraries: BTreeSet<String>,
    pub(crate) folders: BTreeSet<PathBuf>,
}

/// A line of cargo's JSON messages: the fields used of all kinds of them.
#[derive(Deserialize)]
struct Message {
    executable: Option<PathBuf>,
    target: Option<Target>,
    #[serde(default)]
    filenames: Vec<PathBuf>,
    #[serde(default)]
    linked_libs: Vec<String>,
    #[serde(default)]
    linked_paths: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
}

fn messages(text: &str) -> impl Iterator<Item = Message> {
    text.lines().filter_map(|line| serde_json::from_str(line).ok())
}

/// The path of the manifest, and cargo or rustc started in its folder: rustup and cargo look for their files from there.
fn start(manifest: &Path, program: &str) -> Result<(PathBuf, Command), String> {
    let manifest = fs::canonicalize(manifest).map_err(|e| format!("can't find {}: {e}", shown(manifest)))?;
    if !manifest.is_file() {
        return Err(format!("{} is not a Cargo.toml", shown(&manifest)));
    }
    let mut command = Command::new(program);
    if let Some(dir) = manifest.parent() {
        command.current_dir(dir);
    }
    command.stdin(Stdio::null()).stderr(Stdio::inherit());
    Ok((manifest, command))
}

fn run(mut cargo: Command, subcommand: &str, manifest: &Path) -> Result<String, String> {
    // Its messages go straight to the terminal: a build can take minutes.
    let out = cargo.output().map_err(|e| format!("cargo can't be started: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo {subcommand} failed ({}) for {}", out.status, shown(manifest)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Builds the app and gives the one program that was built.
pub(crate) fn build(manifest: &Path, bin: Option<&str>) -> Result<PathBuf, String> {
    let (manifest, mut cargo) = start(manifest, "cargo")?;
    cargo.args(["build", "--locked", "--message-format=json-render-diagnostics", "--manifest-path"]).arg(&manifest);
    match bin {
        Some(name) => cargo.args(["--bin", name]),
        None => cargo.arg("--bins"),
    };
    program(&run(cargo, "build", &manifest)?).map_err(|e| format!("{}: {e}", shown(&manifest)))
}

/// Builds the app with a counter in every function (`profile::FLAGS`), and keeps the object of the program itself,
/// which cargo otherwise removes. It is given a target, so that build scripts and macros get no counters.
pub(crate) fn build_counted(manifest: &Path, bin: Option<&str>) -> Result<Built, String> {
    let (manifest, mut rustc) = start(manifest, "rustc")?;
    let out = rustc.arg("-vV").output().map_err(|e| format!("rustc can't be started: {e}"))?;
    let toolchain = String::from_utf8_lossy(&out.stdout).into_owned();
    let host = toolchain.lines().find_map(|l| l.strip_prefix("host: ")).ok_or("rustc doesn't say which target it builds for")?;

    let (manifest, mut cargo) = start(&manifest, "cargo")?;
    cargo.args(["rustc", "--locked", "--message-format=json-render-diagnostics", "--target", host, "--manifest-path"]).arg(&manifest);
    match bin {
        Some(name) => cargo.args(["--bin", name]),
        None => cargo.arg("--bins"),
    };
    // cargo takes flags from one place only: the caller's variable, when there is one, before the app's configuration.
    let given = std::env::var_os("CARGO_ENCODED_RUSTFLAGS").or_else(|| {
        let flags = std::env::var("RUSTFLAGS").ok()?;
        Some(flags.split_whitespace().collect::<Vec<_>>().join("\u{1f}").into())
    });
    if let Some(mut flags) = given.filter(|f| !f.is_empty()) {
        flags.push("\u{1f}");
        flags.push(profile::FLAGS.join("\u{1f}"));
        cargo.env("CARGO_ENCODED_RUSTFLAGS", flags);
    } else {
        cargo.env_remove("CARGO_ENCODED_RUSTFLAGS").env_remove("RUSTFLAGS");
        cargo.arg("--config").arg(format!("build.rustflags={:?}", profile::FLAGS));
    }
    cargo.args(["--", "-Ccodegen-units=1", "--emit=obj"]);
    let text = run(cargo, "rustc", &manifest)?;
    let program = program(&text).map_err(|e| format!("{}: {e}", shown(&manifest)))?;

    let mut built = Built { code: Vec::new(), toolchain: toolchain.clone(), libraries: BTreeSet::new(), folders: BTreeSet::new(), program };
    let mut roots = BTreeSet::from([built.program.parent().unwrap_or(Path::new("/")).to_owned()]);
    for message in messages(&text) {
        built.libraries.extend(message.linked_libs);
        built.folders.extend(message.linked_paths);
        let Some(target) = message.target else { continue };
        for file in message.filenames.into_iter().filter(|f| f.extension().is_some_and(|e| e == "rlib")) {
            roots.extend(file.ancestors().find(|a| a.ends_with("deps") || a.ends_with("build")).and_then(Path::parent).map(Path::to_owned));
            built.code.push((target.name.clone(), file));
        }
    }
    let object = object_of(&built.program, &roots)
        .ok_or_else(|| format!("can't find the object of {}: cargo keeps its files in a way that is not known", shown(&built.program)))?;
    let name = built.program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    built.code.push((name, object));
    Ok(built)
}

/// The object beside the program rustc made, of which `program` is another name (a hard link, or a copy with the same
/// file name). cargo keeps it in `deps`, or since 1.101 in `build/<package>/<hash>/out`.
fn object_of(program: &Path, roots: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    let same = |path: &Path| match (fs::metadata(path), fs::metadata(program)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    };
    let inside = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    roots
        .iter()
        .flat_map(|root| inside(root.join("build")).flat_map(inside).map(|unit| unit.join("out")).chain([root.join("deps")]))
        .flat_map(inside)
        .filter(|path| same(path))
        .map(|path| {
            let mut object: OsString = path.into_os_string();
            object.push(".o");
            PathBuf::from(object)
        })
        .find(|object| object.is_file())
}

/// The one program in cargo's JSON messages.
fn program(text: &str) -> Result<PathBuf, String> {
    let programs: BTreeSet<PathBuf> = messages(text).filter_map(|m| m.executable).collect();
    let mut found = programs.iter();
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one.clone()),
        (None, _) => Err("cargo built no program".to_owned()),
        _ => {
            let names: Vec<String> = programs.iter().filter_map(|p| p.file_name()).map(|n| escape(&n.to_string_lossy())).collect();
            Err(format!("cargo built more than one program, name one with --bin: {}", names.join(", ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_one_program_cargo_built() {
        let lib = r#"{"reason":"compiler-artifact","executable":null}"#;
        let bin = |p: &str| format!(r#"{{"reason":"compiler-artifact","executable":"{p}"}}"#);
        let end = r#"{"reason":"build-finished","success":true}"#;
        assert_eq!(program(&[lib, &bin("/t/app"), end].join("\n")).unwrap(), Path::new("/t/app"));
        assert!(program(&[lib, end].join("\n")).unwrap_err().contains("no program"));
        let two = program(&[bin("/t/app"), bin("/t/tool"), end.to_owned()].join("\n")).unwrap_err();
        assert!(two.contains("--bin: app, tool"), "{two}");
    }
}
