//! `accept --goldens <dir> --actual <dir> <scene>...`: makes the new files of the scenes named the goldens.
//!
//! - Exactly the scenes named are touched: for each, its picture and its tree, whichever the `actual` folder has.
//!   Nothing else is read or written, so the work grows with the names given, not with the size of the folders.
//! - A name that is not a scene name, or a scene with neither file in `actual`, is an error (exit 2), and nothing is
//!   changed. So is a file that is a link, not regular, too large, or not a readable picture or tree: a golden is never
//!   made from something `compare` would refuse. A scene with no golden yet is accepted: that is how one is made.
//! - The `goldens` folder must exist. Each file is written to a temporary file next to its target, then renamed over
//!   it, so a golden is never half written. Several files can't be one atomic step; if one fails, the files already
//!   renamed are listed and the exit code is 2.
//! - Exit codes: 0 accepted, 2 not.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::compare::{MATCH, NO_ANSWER, Outcome};
use crate::picture;
use crate::scene::{self, Kind, escape};
use crate::tree;

pub(crate) fn run(goldens: &Path, actual: &Path, scenes: &[String]) -> Outcome {
    let refuse = |lines: Vec<String>| Outcome {
        code: NO_ANSWER,
        text: lines.iter().fold("no answer: nothing was accepted\n".to_owned(), |text, line| text + "  " + line + "\n"),
    };
    let scenes: BTreeSet<&String> = scenes.iter().collect();
    let mut problems = Vec::new();
    if !goldens.is_dir() {
        problems.push(format!("\"{}\" is not a folder", escape(&goldens.display().to_string())));
    } else if fs::canonicalize(goldens).is_ok_and(|g| fs::canonicalize(actual).ok() == Some(g)) {
        problems.push("the goldens and the new files are one folder".to_owned());
    }
    let mut files = Vec::new();
    for scene in scenes {
        if !scene::valid_name(scene) {
            problems.push(format!("\"{}\" is not a scene name: 1 to 100 characters of A-Z a-z 0-9 _ -", escape(scene)));
            continue;
        }
        let mut found = false;
        for kind in Kind::ALL {
            let name = kind.file_name(scene);
            let path = actual.join(&name);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                _ => found = true,
            }
            let checked = scene::read_bounded(&path, kind.max_bytes()).map_err(|e| e.0).and_then(|bytes| {
                match kind {
                    Kind::Picture => picture::decode(&bytes).map(drop),
                    Kind::Tree => tree::parse(&bytes).map(drop),
                }
                .map(|()| bytes)
                .map_err(|e| format!("\"{name}\" {e}"))
            });
            match checked {
                Ok(bytes) => files.push((name, bytes)),
                Err(e) => problems.push(e),
            }
        }
        if !found {
            problems.push(format!(
                "unknown scene \"{scene}\": the new files have neither {} nor {}",
                Kind::Picture.file_name(scene),
                Kind::Tree.file_name(scene)
            ));
        }
    }
    if !problems.is_empty() {
        return refuse(problems);
    }
    let mut text = String::new();
    for (name, bytes) in &files {
        if let Err(e) = scene::write_atomic(goldens, name, bytes) {
            text.push_str(&format!("no answer: {e}; not accepted: the rest\n"));
            return Outcome { code: NO_ANSWER, text };
        }
        text.push_str(&format!("accepted  {name}\n"));
    }
    text.push_str(&format!("{} files accepted\n", files.len()));
    Outcome { code: MATCH, text }
}
