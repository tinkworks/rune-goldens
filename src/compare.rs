//! `compare <goldens> <actual>`: every scene of two folders, pictures and trees.
//!
//! Exit codes (also in the README): 0 everything matches, 1 something differs, 2 no answer. No answer is
//! a scene with no golden, a file that can't be read or is refused, an empty `actual` folder, or an output that
//! can't be written. It wins over 1, because a check that couldn't look at everything has not found only differences.
//! A golden that has no new file is a difference (1) and names the file.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::picture::{self, Picture};
use crate::scene::{self, Item, Kind, Unusable, escape};
use crate::tree;

/// The most tree differences printed for one file; all are counted.
const MAX_SHOWN: usize = 50;

pub(crate) const MATCH: u8 = 0;
pub(crate) const DIFFERENT: u8 = 1;
pub(crate) const NO_ANSWER: u8 = 2;

pub(crate) struct Options {
    /// Per color channel, in 8-bit steps.
    pub(crate) tolerance: u8,
    /// A picture fails when more pixels than this differ. Unset: not applied.
    pub(crate) max_pixels: Option<u64>,
    /// A picture fails when a larger share of its pixels (0 to 1) differ. Unset: not applied.
    pub(crate) max_share: Option<f64>,
    pub(crate) diff_dir: Option<PathBuf>,
}

impl Options {
    /// With neither limit given, no pixel may differ.
    fn exceeded(&self, differing: u32, total: u32) -> bool {
        let none = self.max_pixels.is_none() && self.max_share.is_none();
        (none && differing > 0)
            || self.max_pixels.is_some_and(|m| u64::from(differing) > m)
            || self.max_share.is_some_and(|s| f64::from(differing) > s * f64::from(total))
    }
}

/// What was found for one file.
enum Status {
    Match(Option<String>),
    Differs(Vec<String>),
    NoAnswer(Vec<String>),
}

pub(crate) struct Outcome {
    pub(crate) code: u8,
    pub(crate) text: String,
}

fn same_folder(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Shell-quotes a word, or gives `None` when it holds a control character, which is not printed.
fn quote(word: &str) -> Option<String> {
    if word.chars().any(char::is_control) {
        None
    } else if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_./-=+@%:,".contains(c)) {
        Some(word.to_owned())
    } else {
        Some(format!("'{}'", word.replace('\'', "'\\''")))
    }
}

pub(crate) fn run(goldens: &Path, actual: &Path, options: &Options) -> Outcome {
    let no_answer = |text: String| Outcome { code: NO_ANSWER, text: format!("no answer: {text}\n") };
    let (golden_items, actual_items) = match (scene::list(goldens), scene::list(actual)) {
        (Ok(g), Ok(a)) => (g, a),
        (Err(e), _) | (_, Err(e)) => return no_answer(e.to_string()),
    };
    if same_folder(goldens, actual) {
        return no_answer("the goldens and the new files are one folder; a folder always matches itself".to_owned());
    }
    if actual_items.is_empty() {
        return no_answer(format!("no pictures or trees in \"{}\", nothing to compare", escape(&actual.display().to_string())));
    }
    if let Some(dir) = &options.diff_dir {
        if same_folder(dir, goldens) || same_folder(dir, actual) {
            return no_answer("the folder for pictures of the difference is one of the two being compared".to_owned());
        }
        if let Err(e) = fs::create_dir_all(dir) {
            return no_answer(format!("can't make \"{}\": {e}", escape(&dir.display().to_string())));
        }
    }

    let items: BTreeSet<&Item> = golden_items.keys().chain(actual_items.keys()).collect();
    if let Some(dir) = &options.diff_dir {
        // A picture of the difference left by an earlier run would show one that may be gone. Every scene named in
        // either folder starts clean, whatever happens to it below.
        for item in items.iter().filter(|i| i.kind == Kind::Picture) {
            let name = format!("{}.diff.png", item.scene);
            match fs::remove_file(dir.join(&name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return no_answer(format!("can't remove an old {name}: {e}"));
                }
                _ => {}
            }
        }
    }
    let (mut matched, mut differ, mut unanswered) = (0usize, 0usize, 0usize);
    let mut text = String::new();
    let mut to_accept = BTreeSet::new();
    for item in items {
        let status = match (golden_items.get(item), actual_items.get(item)) {
            (Some(g), Some(a)) => pair(item, g, a, options),
            (Some(_), None) => Status::Differs(vec![format!("the golden has no new {}", noun(item.kind))]),
            (None, Some(_)) => Status::NoAnswer(vec![format!("no golden for this new {}", noun(item.kind))]),
            (None, None) => continue,
        };
        let (word, lines) = match status {
            Status::Match(note) => {
                matched += 1;
                if let Some(note) = note {
                    text.push_str(&format!("ok        {item}: {note}\n"));
                }
                continue;
            }
            Status::Differs(lines) => {
                differ += 1;
                ("differs", lines)
            }
            Status::NoAnswer(lines) => {
                unanswered += 1;
                ("no answer", lines)
            }
        };
        let mut lines = lines.into_iter();
        text.push_str(&format!("{word:<9} {item}: {}\n", lines.next().unwrap_or_default()));
        for line in lines {
            text.push_str(&format!("            {line}\n"));
        }
        if actual_items.contains_key(item) && (word == "differs" || !golden_items.contains_key(item)) {
            to_accept.insert(item.scene.as_str());
        }
    }
    if let (Some(g), Some(a)) = (quote(&goldens.display().to_string()), quote(&actual.display().to_string()))
        && !to_accept.is_empty()
    {
        let scenes: Vec<_> = to_accept.into_iter().collect();
        text.push_str(&format!("to accept the new ones: rune-goldens accept --goldens {g} --actual {a} -- {}\n", scenes.join(" ")));
    }
    let code = if unanswered > 0 {
        NO_ANSWER
    } else if differ > 0 {
        DIFFERENT
    } else {
        MATCH
    };
    text.push_str(&format!("{} files: {matched} match, {differ} differ, {unanswered} with no answer\n", matched + differ + unanswered));
    Outcome { code, text }
}

fn noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Picture => "picture",
        Kind::Tree => "tree",
    }
}

fn pair(item: &Item, golden: &Path, actual: &Path, options: &Options) -> Status {
    let read = |side: &str, path: &Path| scene::read_bounded(path, item.kind.max_bytes()).map_err(|Unusable(e)| format!("{side}: {e}"));
    let (g, a) = match (read("golden", golden), read("new", actual)) {
        (Ok(g), Ok(a)) => (g, a),
        (g, a) => return Status::NoAnswer([g.err(), a.err()].into_iter().flatten().collect()),
    };
    match item.kind {
        Kind::Picture => pictures(item, &g, &a, options),
        Kind::Tree => trees(&g, &a),
    }
}

fn pictures(item: &Item, golden: &[u8], actual: &[u8], options: &Options) -> Status {
    let decoded = |side: &str, bytes: &[u8]| picture::decode(bytes).map_err(|e| format!("{side} {e}"));
    let (g, a): (Picture, Picture) = match (decoded("golden", golden), decoded("new picture", actual)) {
        (Ok(g), Ok(a)) => (g, a),
        (g, a) => return Status::NoAnswer([g.err(), a.err()].into_iter().flatten().collect()),
    };
    if g.size() != a.size() {
        return Status::Differs(vec![format!(
            "size {} x {} -> {} x {}; pictures of different size are never scaled",
            g.size().0,
            g.size().1,
            a.size().0,
            a.size().1
        )]);
    }
    let d = picture::compare(&g, &a, options.tolerance, options.diff_dir.is_some());
    let mut where_ = String::new();
    if let Some(dir) = &options.diff_dir {
        let name = format!("{}.diff.png", item.scene);
        let written = match &d.image {
            Some(image) if d.differing > 0 => picture::encode_rgba8(g.size().0, g.size().1, image)
                .map_err(Unusable)
                .and_then(|png| scene::write_atomic(dir, &name, &png))
                .map(|()| format!("; difference: {}", escape(&dir.join(&name).display().to_string()))),
            _ => Ok(String::new()),
        };
        match written {
            Ok(s) => where_ = s,
            Err(e) => return Status::NoAnswer(vec![e.to_string()]),
        }
    }
    let share = f64::from(d.differing) / f64::from(d.total) * 100.0;
    let facts = format!("{} of {} pixels differ ({share:.3}%), largest channel difference {} of 255", d.differing, d.total, d.largest);
    if options.exceeded(d.differing, d.total) {
        Status::Differs(vec![format!("{facts}, over the limit{where_}")])
    } else if d.differing > 0 {
        Status::Match(Some(format!("{facts}, within the limit{where_}")))
    } else {
        Status::Match(None)
    }
}

fn trees(golden: &[u8], actual: &[u8]) -> Status {
    let parsed = |side: &str, bytes: &[u8]| tree::parse(bytes).map_err(|e| format!("{side} {e}"));
    let (g, a) = match (parsed("golden", golden), parsed("new tree", actual)) {
        (Ok(g), Ok(a)) => (g, a),
        (g, a) => return Status::NoAnswer([g.err(), a.err()].into_iter().flatten().collect()),
    };
    let diffs = tree::compare(&g, &a);
    if diffs.is_empty() {
        return Status::Match(None);
    }
    let mut lines = vec![format!("{} difference{}", diffs.len(), if diffs.len() == 1 { "" } else { "s" })];
    lines.extend(diffs.iter().take(MAX_SHOWN).map(|d| format!("{}: {}", d.path, d.what)));
    if diffs.len() > MAX_SHOWN {
        lines.push(format!("and {} more", diffs.len() - MAX_SHOWN));
    }
    Status::Differs(lines)
}
