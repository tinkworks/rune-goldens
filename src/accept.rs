//! `accept --goldens <dir> --actual <dir> <scene>...`: makes the new files of the scenes named the goldens.
//!
//! - Exactly the scenes named are touched: for each, its picture and its tree, whichever the `actual` folder has.
//!   Beside them only the two records of what drew the pictures (`renderer.json`) are read, so the work grows with the
//!   names given, not with the size of the folders.
//! - Goldens are never a mix of two renderers. When the records differ, or the goldens have none, the names in the
//!   goldens folder are listed: if every golden is replaced, the new record goes with them, else nothing is accepted.
//!   The old record is removed first and the new one written last, so goldens left half replaced have none, and
//!   `compare` refuses them.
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
use crate::record;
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
    // Without a problem so far only: with one, it could blame the record for a file that was refused above.
    let new_record = if problems.is_empty() {
        new_record(goldens, actual, &files).unwrap_or_else(|e| {
            problems.push(e);
            None
        })
    } else {
        None
    };
    if !problems.is_empty() {
        return refuse(problems);
    }
    if let Some(bytes) = new_record {
        match fs::remove_file(goldens.join(record::FILE)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return refuse(vec![format!("can't remove the old {}: {e}", record::FILE)]),
            _ => files.push((record::FILE.to_owned(), bytes)),
        }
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

/// The record to write after `files`, or `None` when the goldens have the same one already.
fn new_record(goldens: &Path, actual: &Path, files: &[(String, Vec<u8>)]) -> Result<Option<Vec<u8>>, String> {
    let new = record::read(actual)?;
    let why = match record::read(goldens) {
        Ok(old) => {
            let differences = old.differences(&new);
            if differences.is_empty() {
                return Ok(None);
            }
            format!("the goldens were drawn with another renderer or fonts: {}", differences.join(", "))
        }
        Err(e) => e,
    };
    let replaced: BTreeSet<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    let listed = scene::list(goldens).map_err(|e| e.0)?;
    let mut stay = listed.keys().map(ToString::to_string).filter(|name| !replaced.contains(name.as_str()));
    match stay.next() {
        None => new.to_bytes().map(Some),
        Some(first) => {
            let count = 1 + stay.count();
            Err(format!(
                "{why}\n  accept every scene at once, or remove the goldens that would stay as they are: {count}, the first is {first}"
            ))
        }
    }
}
