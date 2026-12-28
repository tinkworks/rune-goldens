//! `renderer.json`, the record beside a folder's pictures of what drew them: the renderer and the fonts.
//!
//! `draw` writes it, `compare` refuses two folders whose records differ, and `accept` keeps the goldens' one true.
//! It is read as untrusted: bounded, no links, version 1, and nothing in it that isn't known.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::scene::{self, escape};

/// The file's name.
pub(crate) const FILE: &str = "renderer.json";
/// The largest one read.
const MAX_BYTES: u64 = 64 << 10;

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    version: u32,
    renderer: Renderer,
    fonts: Fonts,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Renderer {
    /// As the driver names itself.
    name: String,
    /// Of the driver's library.
    library_sha256: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Fonts {
    /// Whether the app could read the machine's fonts. `draw` always writes false: it has only its own.
    system: bool,
}

impl Record {
    /// For pictures drawn without the machine's fonts.
    pub(crate) fn new(name: String, library_sha256: String) -> Record {
        Record { version: 1, renderer: Renderer { name, library_sha256 }, fonts: Fonts { system: false } }
    }

    pub(crate) fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|e| format!("can't write {FILE}: {e}"))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Record, String> {
        let record: Record = serde_json::from_slice(bytes).map_err(|e| escape(&e.to_string()))?;
        if record.version != 1 {
            return Err(format!("version {} is not known, only 1", record.version));
        }
        Ok(record)
    }

    /// What differs from this record, the goldens', to `new`. Empty when their pictures can be compared.
    pub(crate) fn differences(&self, new: &Record) -> Vec<String> {
        let (old, new_renderer) = (&self.renderer, &new.renderer);
        let mut found = Vec::new();
        if old.name != new_renderer.name {
            found.push(format!("renderer \"{}\" -> \"{}\"", escape(&old.name), escape(&new_renderer.name)));
        }
        if old.library_sha256 != new_renderer.library_sha256 {
            let (old, new) = (escape(&old.library_sha256), escape(&new_renderer.library_sha256));
            found.push(format!("SHA-256 of the driver's library \"{old}\" -> \"{new}\""));
        }
        if self.fonts != new.fonts {
            found.push(format!("system fonts {} -> {}", self.fonts.system, new.fonts.system));
        }
        found
    }
}

/// The record of the pictures in `dir`. A folder without one is an error: nobody knows what drew them.
pub(crate) fn read(dir: &Path) -> Result<Record, String> {
    let shown = escape(&dir.display().to_string());
    let path = dir.join(FILE);
    if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Err(format!("\"{shown}\" has no {FILE}, the record `draw` writes of the renderer and fonts"));
    }
    let bytes = scene::read_bounded(&path, MAX_BYTES).map_err(|e| e.0)?;
    Record::parse(&bytes).map_err(|e| format!("{FILE} in \"{shown}\" is not a record of a renderer and fonts: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_written_is_read_back_equal() {
        let record = Record::new("llvmpipe".to_owned(), "ab".to_owned());
        assert_eq!(Record::parse(&record.to_bytes().unwrap()).unwrap(), record);
        assert_eq!(record.differences(&record), [""; 0]);
    }

    #[test]
    fn every_field_that_differs_is_named() {
        let old = Record::new("one".to_owned(), "ab".to_owned());
        let mut new = Record::new("two\n".to_owned(), "cd".to_owned());
        new.fonts.system = true;
        assert_eq!(
            old.differences(&new),
            ["renderer \"one\" -> \"two\\u{a}\"", "SHA-256 of the driver's library \"ab\" -> \"cd\"", "system fonts false -> true"]
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let good = r#"{"version":1,"renderer":{"name":"a","library_sha256":"b"},"fonts":{"system":false}}"#;
        assert!(Record::parse(good.as_bytes()).is_ok());
        for (from, to) in [
            (good, ""),
            (good, "{}"),
            ("\"version\":1", "\"version\":2"),
            ("\"system\":false", "\"system\":false,\"more\":1"),
            ("\"system\":false", "\"system\":\"no\""),
            ("\"name\":\"a\",", ""),
            ("}}", "}} x"),
        ] {
            let bad = good.replace(from, to);
            assert!(Record::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
