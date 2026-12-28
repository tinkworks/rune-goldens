//! Scenes on disk: which files a folder holds, and reading them without trusting them.
//!
//! A scene is a name made of `A-Z a-z 0-9 _ -`, at most 100 characters. Its picture is `<scene>.png` and its
//! accessibility tree is `<scene>.a11y.json`. Folders are read flat, never recursively. A file that looks like one
//! of these but has another name or an ending in capitals, is a link, or is not a regular file is an error: it is
//! never skipped, because skipping it would let a check pass over something nobody looked at.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The most scenes one folder may hold.
pub(crate) const MAX_SCENES: usize = 10_000;
/// The longest scene name.
const MAX_NAME: usize = 100;
/// The largest picture file read.
pub(crate) const MAX_PICTURE_BYTES: u64 = 64 << 20;
/// The largest tree file read.
pub(crate) const MAX_TREE_BYTES: u64 = 8 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Picture,
    Tree,
}

impl Kind {
    pub(crate) const ALL: [Kind; 2] = [Kind::Picture, Kind::Tree];

    fn suffix(self) -> &'static str {
        match self {
            Kind::Picture => ".png",
            Kind::Tree => ".a11y.json",
        }
    }

    /// Whether a file name ends as this kind's do, in small or capital letters.
    fn is_ending_of(self, file_name: &str) -> bool {
        let (name, suffix) = (file_name.as_bytes(), self.suffix().as_bytes());
        name.len().checked_sub(suffix.len()).is_some_and(|at| name[at..].eq_ignore_ascii_case(suffix))
    }

    pub(crate) fn max_bytes(self) -> u64 {
        match self {
            Kind::Picture => MAX_PICTURE_BYTES,
            Kind::Tree => MAX_TREE_BYTES,
        }
    }

    pub(crate) fn file_name(self, scene: &str) -> String {
        format!("{scene}{}", self.suffix())
    }
}

/// A file of one scene.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Item {
    pub(crate) scene: String,
    pub(crate) kind: Kind,
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.kind.file_name(&self.scene))
    }
}

/// Why a file or folder can't be used. Always "no answer".
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unusable(pub(crate) String);

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Shows text safely in one line of output: control characters, line and paragraph separators, and characters that
/// reorder or hide text are written as `\u{..}`; the result is cut after 200 characters.
pub(crate) fn escape(text: &str) -> String {
    const LIMIT: usize = 200;
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == LIMIT {
            out.push('…');
            break;
        }
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control()
                || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}') =>
            {
                out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

/// A path in quotes, for one line of output.
pub(crate) fn shown(path: &Path) -> String {
    format!("\"{}\"", escape(&path.display().to_string()))
}

/// The scene files of one folder, with the path of each.
pub(crate) fn list(dir: &Path) -> Result<BTreeMap<Item, PathBuf>, Unusable> {
    let shown = escape(&dir.display().to_string());
    let entries = fs::read_dir(dir).map_err(|e| Unusable(format!("can't read folder \"{shown}\": {e}")))?;
    let mut items = BTreeMap::new();
    let mut scenes = 0;
    for entry in entries {
        let entry = entry.map_err(|e| Unusable(format!("can't read folder \"{shown}\": {e}")))?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            // A name that isn't text can't be one of ours unless it ends in one of our suffixes.
            let raw = entry.file_name().to_string_lossy().into_owned();
            if Kind::ALL.iter().any(|k| k.is_ending_of(&raw)) {
                return Err(Unusable(format!("\"{}\" in \"{shown}\": the name is not text", escape(&raw))));
            }
            continue;
        };
        let Some((kind, scene)) = Kind::ALL.iter().find_map(|k| file_name.strip_suffix(k.suffix()).map(|s| (*k, s))) else {
            if let Some(kind) = Kind::ALL.iter().find(|k| k.is_ending_of(file_name)) {
                let (name, suffix) = (escape(file_name), kind.suffix());
                return Err(Unusable(format!("\"{name}\" in \"{shown}\": the ending must be {suffix}, in small letters")));
            }
            continue;
        };
        let item_name = escape(file_name);
        if !valid_name(scene) {
            return Err(Unusable(format!("\"{item_name}\" in \"{shown}\": a scene name is 1 to {MAX_NAME} characters of A-Z a-z 0-9 _ -")));
        }
        let file_type = entry.file_type().map_err(|e| Unusable(format!("\"{item_name}\" in \"{shown}\": {e}")))?;
        if !file_type.is_file() {
            let what = if file_type.is_symlink() { "a link, which is refused" } else { "not a regular file" };
            return Err(Unusable(format!("\"{item_name}\" in \"{shown}\" is {what}")));
        }
        // A scene has a file of each kind: it counts once, or `draw` could make a folder that is refused here.
        if !Kind::ALL.iter().any(|k| items.contains_key(&Item { scene: scene.to_owned(), kind: *k })) {
            scenes += 1;
        }
        items.insert(Item { scene: scene.to_owned(), kind }, entry.path());
        if scenes > MAX_SCENES {
            return Err(Unusable(format!("\"{shown}\" holds more than {MAX_SCENES} scenes")));
        }
    }
    Ok(items)
}

/// Reads a regular file that is at most `max` bytes. It checks the size again on what it read.
pub(crate) fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, Unusable> {
    let shown = escape(&path.display().to_string());
    let fail = |why: &dyn fmt::Display| Unusable(format!("can't read \"{shown}\": {why}"));
    let link = fs::symlink_metadata(path).map_err(|e| fail(&e))?;
    if !link.is_file() {
        return Err(fail(&"not a regular file"));
    }
    let file = File::open(path).map_err(|e| fail(&e))?;
    let meta = file.metadata().map_err(|e| fail(&e))?;
    if !meta.is_file() {
        return Err(fail(&"not a regular file"));
    }
    if meta.len() > max {
        return Err(fail(&format_args!("{} bytes, more than the {max} allowed", meta.len())));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(|e| fail(&e))?;
    if bytes.len() as u64 > max {
        return Err(fail(&format_args!("more than the {max} bytes allowed")));
    }
    Ok(bytes)
}

/// Writes `dir/file_name` through a temporary file in the same folder and a rename, so a reader sees the old file or
/// the whole new one. If `file_name` is a link, the link is replaced, not what it points to.
pub(crate) fn write_atomic(dir: &Path, file_name: &str, bytes: &[u8]) -> Result<(), Unusable> {
    let temp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let target = dir.join(file_name);
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, &target)
    })();
    result.map_err(|e| {
        let _ = fs::remove_file(&temp);
        Unusable(format!("can't write \"{}\": {e}", escape(&target.display().to_string())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("home-2_x"));
        for bad in ["", "a.b", "a/b", "..", "a b", "é", &"x".repeat(101)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn escapes_what_could_hide_or_reorder_output() {
        assert_eq!(escape("a\nb\u{202E}c\"\\"), "a\\u{a}b\\u{202e}c\\\"\\\\");
        assert_eq!(escape("日本"), "日本");
        assert_eq!(escape(&"x".repeat(300)).chars().count(), 201);
    }
}
