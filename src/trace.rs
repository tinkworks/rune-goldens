//! Which files a program looked at, from strace, and what each of them was.
//!
//! A path counts whether it was there or not: a file that appears where a program looked for one changes what it does.
//! The kernel's own folders (`/proc`, `/sys`, `/dev`) don't count, nor do the folders `draw` makes for each start.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How a program looked at a path. Only what that could tell it is saved, and the most it did counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Look {
    /// Whether it is a link, and where to: the system does this to every folder of the program's own path.
    #[default]
    Link,
    /// Whether it is there, its kind and its size. Not its times, which differ from checkout to checkout.
    Stat,
    /// What is in it.
    Open,
}

/// The largest trace read.
pub(crate) const MAX_BYTES: u64 = 256 << 20;

/// `program`, traced into the file `log`. It ends with strace, also when strace is killed.
pub(crate) fn command(program: &Path, log: &Path) -> Command {
    let mut command = Command::new("strace");
    // `-xx`: every text in hexadecimal, so that no name can look like something else. `-y`: the folder a path starts from.
    command.args([
        "-f",
        "--kill-on-exit",
        "--seccomp-bpf",
        "-qq",
        "-xx",
        "-y",
        "-s",
        "65536",
        "-e",
        "trace=%file",
        "-e",
        "signal=none",
        "-o",
    ]);
    command.arg(log).arg("--").arg(program);
    command
}

/// The paths in a trace, absolute, without those in `own` and the kernel's, and how it looked at each. An error is a call that can't be read:
/// then what the program looked at is not known.
pub(crate) fn paths(log: &[u8], cwd: &Path, own: &Path) -> Result<BTreeMap<PathBuf, Look>, String> {
    let text = std::str::from_utf8(log).map_err(|_| "its trace is not text".to_owned())?;
    let mut paths = BTreeMap::new();
    let mut moved = false;
    let mut started = false;
    for line in text.lines() {
        // `123 openat(AT_FDCWD<\x2f>, "\x61", O_RDONLY) = 3<...>`. The second half of a call that was interrupted by
        // another thread's, `<... openat resumed>`, has no path that the first half doesn't.
        let call = line.split_once(' ').map_or(line, |(_, rest)| rest.trim_start());
        if call.starts_with("<...") || call.starts_with("+++") || call.starts_with("---") {
            continue;
        }
        let unknown = || format!("its trace has a line that can't be read: {}", crate::scene::escape(line));
        let (name, rest) = call.split_once('(').ok_or_else(unknown)?;
        if name == "chdir" || name == "fchdir" {
            moved = true;
        }
        // The first call starts the app itself, whose code is looked at function by function.
        if name == "execve" && !std::mem::replace(&mut started, true) {
            continue;
        }
        let Some((before, quoted)) = rest.split_once('"') else {
            // `NULL`, an address that can't be read, or a call on an open file: no path.
            continue;
        };
        let path = PathBuf::from(unhex(quoted.split_once('"').ok_or_else(unknown)?.0).ok_or_else(unknown)?);
        if path.as_os_str().is_empty() {
            continue;
        }
        let full = if path.is_absolute() {
            path
        } else if let Some((folder, _)) = before.split_once('<').and_then(|(_, folder)| folder.split_once('>')) {
            PathBuf::from(unhex(folder).ok_or_else(unknown)?).join(path)
        } else if moved {
            return Err("it changed its folder and then looked for a file from there".to_owned());
        } else {
            cwd.join(path)
        };
        let full = plain(&full);
        let look = match name {
            "readlink" | "readlinkat" => Look::Link,
            "mkdir" | "mkdirat" | "chdir" => Look::Stat,
            _ if name.contains("stat") || name.contains("access") => Look::Stat,
            _ => Look::Open,
        };
        // A folder above `own` is there because `own` is, wherever that is in another run.
        let above = own.starts_with(&full) && look < Look::Open;
        if !above && !full.starts_with(own) && !["/proc", "/sys", "/dev"].iter().any(|kernel| full.starts_with(kernel)) {
            let most: &mut Look = paths.entry(full).or_default();
            *most = look.max(*most);
        }
    }
    if started { Ok(paths) } else { Err("its trace is empty".to_owned()) }
}

/// Without `.`. A `..` stays: it means another folder when the one before it is a link.
fn plain(path: &Path) -> PathBuf {
    path.components().filter(|c| *c != Component::CurDir).collect()
}

/// `\x2f\x61` is `/a`.
fn unhex(text: &str) -> Option<OsString> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [b'\\', b'x', high, low, more @ ..] = rest {
        let digit = |d: u8| char::from(d).to_digit(16).and_then(|d| u8::try_from(d).ok());
        bytes.push(digit(*high)? * 16 + digit(*low)?);
        rest = more;
    }
    rest.is_empty().then(|| OsString::from_vec(bytes))
}

/// What a look at a path gives: nothing there, a file with its size or hash, a folder with the names in it, or something
/// else. Links are followed, and where the last one leads counts too.
pub(crate) fn state(path: &Path, look: Look) -> String {
    let link = match fs::read_link(path) {
        Ok(to) => format!("link {} ", hex(&Sha256::digest(to.as_os_str().as_bytes()))),
        Err(_) => String::new(),
    };
    let unreadable = |e: std::io::Error| format!("unreadable ({:?})", e.kind());
    let what = match fs::metadata(path) {
        Err(e) => format!("none ({:?})", e.kind()),
        Ok(_) if look == Look::Link => "there".to_owned(),
        Ok(meta) if meta.is_file() && look == Look::Stat => format!("file of {} bytes", meta.len()),
        Ok(meta) if meta.is_file() => file(path).map_or_else(unreadable, |hash| format!("file {hash}")),
        Ok(meta) if meta.is_dir() && look == Look::Stat => "folder".to_owned(),
        Ok(meta) if meta.is_dir() => folder(path).map_or_else(unreadable, |hash| format!("folder {hash}")),
        Ok(_) => "other".to_owned(),
    };
    link + &what
}

fn file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut part = vec![0; 1 << 16];
    loop {
        match file.read(&mut part)? {
            0 => return Ok(hex(&hash.finalize())),
            n => hash.update(&part[..n]),
        }
    }
}

fn folder(path: &Path) -> std::io::Result<String> {
    let names: BTreeSet<OsString> = fs::read_dir(path)?.map(|e| e.map(|e| e.file_name())).collect::<Result<_, _>>()?;
    let mut hash = Sha256::new();
    for name in names {
        hash.update(OsStr::as_bytes(&name));
        hash.update([0]);
    }
    Ok(hex(&hash.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |hex, b| hex + &format!("{b:02x}"))
}

/// The state of each path, found on several threads.
pub(crate) fn states(paths: &BTreeMap<PathBuf, Look>, jobs: usize) -> BTreeMap<PathBuf, String> {
    let list: Vec<(&PathBuf, &Look)> = paths.iter().collect();
    let states = crate::compare::in_parallel(&list, jobs, |(path, look)| state(path, **look));
    paths.keys().cloned().zip(states).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x(text: &str) -> String {
        text.bytes().fold(String::new(), |all, b| all + &format!("\\x{b:02x}"))
    }

    fn read(lines: &[String]) -> Result<Vec<String>, String> {
        let log = format!("1 execve(\"{}\", [], 0x1 /* 2 vars */) = 0\n{}\n", x("/t/app"), lines.join("\n"));
        paths(log.as_bytes(), Path::new("/cwd"), Path::new("/o/wn"))
            .map(|p| p.iter().map(|(p, look)| format!("{} {look:?}", p.display())).collect())
    }

    #[test]
    fn finds_the_paths_a_program_looked_at() {
        let lines = [
            format!("1 openat(AT_FDCWD<{}>, \"{}\", O_RDONLY) = 3<{}>", x("/cwd"), x("a b/\"<x>"), x("/cwd/a")),
            format!("12  access(\"{}\", F_OK) = -1 ENOENT (No such file or directory)", x("/none")),
            format!("1 newfstatat(4<{}>, \"{}\", {{st_mode=S_IFREG}}, 0) = 0", x("/dir"), x("./in")),
            "1 newfstatat(3</x>, \"\", {st_mode=S_IFREG}, AT_EMPTY_PATH) = 0".to_owned(),
            format!("1 readlink(\"{}\",  <unfinished ...>", x("rel")),
            format!("1 <... readlink resumed>\"{}\", 4096) = 5", x("/not/this")),
            format!("1 execve(\"{}\", [\"{}\"], 0x1) = 0", x("/bin/child"), x("arg")),
            format!("1 open(\"{}\", O_RDONLY) = 3", x("/o/wn/start/file")),
            format!("1 open(\"{}\", O_RDONLY) = 3", x("/proc/self/maps")),
            format!("1 mkdir(\"{}\", 0777) = -1 EEXIST (File exists)", x("/o")),
            "1 +++ exited with 0 +++".to_owned(),
        ];
        assert_eq!(read(&lines).unwrap(), ["/bin/child Open", "/cwd/a b/\"<x> Open", "/cwd/rel Link", "/dir/in Stat", "/none Stat"]);
    }

    #[test]
    fn what_cant_be_read_is_an_error() {
        let chdir = format!("1 chdir(\"{}\") = 0", x("/else"));
        assert!(read(&[chdir.clone(), format!("1 open(\"{}\", O_RDONLY) = 3", x("rel"))]).unwrap_err().contains("changed its folder"));
        let known = format!("1 openat(AT_FDCWD<{}>, \"{}\", O_RDONLY) = 3", x("/else"), x("rel"));
        assert_eq!(read(&[chdir, known]).unwrap(), ["/else Stat", "/else/rel Open"]);
        assert!(read(&["1 open(\"plain\", O_RDONLY) = 3".to_owned()]).is_err());
        assert!(read(&["nonsense".to_owned()]).is_err());
        assert!(paths(b"", Path::new("/"), Path::new("/own")).is_err());
    }

    #[test]
    fn the_state_of_a_path_changes_with_what_is_there() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp/trace_state");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("folder")).unwrap();
        let path = dir.join("f");
        let mut seen = BTreeSet::from([state(&path, Look::Open)]);
        fs::write(&path, "1").unwrap();
        assert!(seen.insert(state(&path, Look::Open)));
        let looked = (state(&path, Look::Link), state(&path, Look::Stat));
        fs::write(&path, "2").unwrap();
        assert!(seen.insert(state(&path, Look::Open)));
        assert_eq!((state(&path, Look::Link), state(&path, Look::Stat)), looked);
        fs::write(&path, "longer").unwrap();
        assert_eq!(state(&path, Look::Link), looked.0);
        assert_ne!(state(&path, Look::Stat), looked.1);
        assert!(seen.insert(state(&dir.join("folder"), Look::Open)));
        let closed = state(&dir.join("folder"), Look::Stat);
        fs::write(dir.join("folder/new"), "").unwrap();
        assert!(seen.insert(state(&dir.join("folder"), Look::Open)));
        assert_eq!(state(&dir.join("folder"), Look::Stat), closed);
        std::os::unix::fs::symlink("f", dir.join("link")).unwrap();
        assert!(seen.insert(state(&dir.join("link"), Look::Open)));
    }
}

#[cfg(test)]
mod props {
    use tear_pbt::prelude::*;

    use super::*;

    const SEED: u64 = 0x5EED;
    /// Failures are printed, not saved: tests leave nothing in the repository.
    const NOT_SAVED: &str = "none";

    /// A name can hold anything but a zero, such as the quotes and brackets of the trace itself.
    #[test]
    fn any_path_is_read_back() {
        let part = gens::vec(gens::u32_range(1..=255), 1..=12);
        property((part, gens::constant_from([true, false])), |cx, (name, half): (Vec<u32>, bool)| {
            let mut bytes = b"/d/".to_vec();
            bytes.extend(name.iter().filter_map(|b| u8::try_from(*b).ok()));
            let path = PathBuf::from(OsString::from_vec(bytes.clone()));
            let hexed = bytes.iter().fold(String::new(), |all, b| all + &format!("\\x{b:02x}"));
            let end = if half { ", O_RDONLY <unfinished ...>" } else { ", O_RDONLY) = 3" };
            cx.collect(if half { "interrupted" } else { "whole" });
            let log = format!("7 execve(\"\\x2f\", [], 0x1) = 0\n7 openat(AT_FDCWD<\\x2f>, \"{hexed}\"{end}\n");
            let found = paths(log.as_bytes(), Path::new("/"), Path::new("/own"));
            prop_assert_eq!(found, Ok(BTreeMap::from([(plain(&path), Look::Open)])));
        })
        .cover("interrupted", 20.0)
        .cover("whole", 20.0)
        .seed(SEED)
        .runs(500)
        .failure_dir(NOT_SAVED)
        .check();
    }
}
