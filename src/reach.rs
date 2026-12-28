//! What each scene reached when main drew it, saved as a map, and which scenes a change can reach.
//!
//! A scene's inputs are the code it ran with the constants in it (`crate::code`), and the files it looked at
//! (`crate::trace`). While all of them are what they were, the scene would be drawn as it was, so the golden answers
//! for it. Whatever can't be told is a reason to draw.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::code::Code;
use crate::compare::in_parallel;
use crate::scene::{self, Kind, escape, shown};
use crate::trace::{self, Look};

/// The largest map read or written.
const MAX_BYTES: u64 = 256 << 20;
const VERSION: u32 = 1;

/// What is the same for every scene of one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Run {
    /// The version of rune-goldens, which makes the environment the app runs in.
    pub(crate) tool: String,
    /// What `rustc -vV` says.
    pub(crate) toolchain: String,
    /// Of what runs before `main`.
    pub(crate) startup: String,
    /// Of the library that draws.
    pub(crate) library_sha256: String,
    /// The C libraries build scripts link, and the state of each.
    pub(crate) libraries: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Map {
    version: u32,
    run: Run,
    /// The name of the renderer.
    pub(crate) renderer: String,
    crates: Vec<String>,
    /// The number of its crate, its name, and its hash: empty when no object of the app has it.
    code: Vec<(usize, String, String)>,
    /// A path, how it was looked at, and what was there.
    files: Vec<(String, Look, String)>,
    /// What every scene reached.
    all: Uses,
    scenes: BTreeMap<String, Scene>,
}

/// Places in `Map::code` and `Map::files`.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Uses {
    code: BTreeSet<usize>,
    files: BTreeSet<usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    /// Of the two files that were drawn.
    picture_sha256: String,
    tree_sha256: String,
    /// What it reached that not every scene did.
    uses: Uses,
    /// Why it isn't known what it looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    unknown: Option<String>,
}

/// What was seen while one scene was drawn.
pub(crate) struct Seen {
    pub(crate) scene: String,
    pub(crate) ran: HashSet<u64>,
    pub(crate) paths: Result<BTreeMap<PathBuf, Look>, String>,
    pub(crate) picture: Vec<u8>,
    pub(crate) tree: Vec<u8>,
}

fn sha(bytes: &[u8]) -> String {
    trace::hex(&Sha256::digest(bytes))
}

/// Paths below the current folder are saved from there: another checkout can be somewhere else.
pub(crate) fn from_here(path: &Path, cwd: &Path) -> Result<String, String> {
    let short = path.strip_prefix(cwd).map_or_else(|_| path.to_owned(), |below| Path::new(".").join(below));
    short.into_os_string().into_string().map_err(|_| "it looked for a file whose name is not text".to_owned())
}

/// The map of a run in which every scene was drawn.
pub(crate) fn record(run: Run, renderer: String, code: &Code, seen: &[Seen], cwd: &Path, jobs: usize) -> Result<Map, String> {
    let reached = in_parallel(seen, jobs, |one| code.reached(&one.ran).map_err(|e| format!("scene {}: {e}", one.scene)));
    let reached = reached.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut names: BTreeMap<&str, usize> = reached.iter().flatten().map(|name| (*name, 0)).collect();
    let mut crates: Vec<String> = Vec::new();
    let mut items = Vec::new();
    for (i, (name, place)) in names.iter_mut().enumerate() {
        *place = i;
        let item = code.items.get(*name);
        let krate = item.map_or("", |i| &i.krate);
        let number = crates.iter().position(|c| c == krate).unwrap_or_else(|| {
            crates.push(krate.to_owned());
            crates.len() - 1
        });
        items.push((number, (*name).to_owned(), hash_now(code, name)));
    }

    let mut paths: BTreeMap<PathBuf, Look> = BTreeMap::new();
    for (path, look) in seen.iter().filter_map(|s| s.paths.as_ref().ok()).flatten() {
        let most = paths.entry(path.clone()).or_default();
        *most = (*most).max(*look);
    }
    let states = trace::states(&paths, jobs);
    let mut places: BTreeMap<&Path, usize> = BTreeMap::new();
    let mut files = Vec::new();
    for ((path, state), look) in states.into_iter().zip(paths.values()) {
        // One whose name can't be saved has no place, and its scenes are unknown.
        if let (Ok(name), Some((path, _))) = (from_here(&path, cwd), paths.get_key_value(&path)) {
            places.insert(path, files.len());
            files.push((name, *look, state));
        }
    }

    let mut scenes = BTreeMap::new();
    for (one, reached) in seen.iter().zip(&reached) {
        let mut unknown = one.paths.as_ref().err().cloned();
        let mut uses = Uses { code: reached.iter().filter_map(|n| names.get(n).copied()).collect(), files: BTreeSet::new() };
        for path in one.paths.iter().flat_map(BTreeMap::keys) {
            match places.get(path.as_path()) {
                Some(place) => drop(uses.files.insert(*place)),
                None => unknown = from_here(path, cwd).err(),
            }
        }
        scenes.insert(one.scene.clone(), Scene { picture_sha256: sha(&one.picture), tree_sha256: sha(&one.tree), uses, unknown });
    }
    let mut all = Uses { code: (0..items.len()).collect(), files: (0..files.len()).collect() };
    for scene in scenes.values() {
        all.code.retain(|i| scene.uses.code.contains(i));
        all.files.retain(|i| scene.uses.files.contains(i));
    }
    for scene in scenes.values_mut() {
        scene.uses.code.retain(|i| !all.code.contains(i));
        scene.uses.files.retain(|i| !all.files.contains(i));
    }
    Ok(Map { version: VERSION, run, renderer, crates, code: items, files, all, scenes })
}

fn hash_now(code: &Code, name: &str) -> String {
    code.items.get(name).map_or_else(String::new, |i| trace::hex(&i.hash))
}

impl Map {
    pub(crate) fn read(path: &Path) -> Result<Map, String> {
        let bytes = scene::read_bounded(path, MAX_BYTES).map_err(|e| e.0)?;
        Map::parse(&bytes).map_err(|e| format!("{} is not a map this version can read: {e}", shown(path)))
    }

    fn parse(bytes: &[u8]) -> Result<Map, String> {
        let map: Map = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if map.version != VERSION {
            return Err(format!("it has version {}, not {VERSION}", map.version));
        }
        let uses = map.scenes.values().map(|s| &s.uses).chain([&map.all]);
        let last = |set: &BTreeSet<usize>, len: usize| set.last().is_none_or(|i| *i < len);
        if !uses.into_iter().all(|u| last(&u.code, map.code.len()) && last(&u.files, map.files.len()))
            || !map.code.iter().all(|(krate, _, _)| *krate < map.crates.len())
        {
            return Err("it names something it doesn't hold".to_owned());
        }
        Ok(map)
    }

    pub(crate) fn write(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|e| format!("can't write the map: {e}"))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(format!("the map is {} bytes, more than the {MAX_BYTES} allowed", bytes.len()));
        }
        let (Some(name), Some(parent)) = (path.file_name().and_then(|n| n.to_str()), path.parent()) else {
            return Err(format!("{} is not a name for a file", shown(path)));
        };
        let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        scene::write_atomic(parent, name, &bytes).map_err(|e| e.0)
    }

    pub(crate) fn scenes(&self) -> usize {
        self.scenes.len()
    }

    /// Whether these are the two files that were drawn for a scene.
    pub(crate) fn drew(&self, scene: &str, picture: &[u8], tree: &[u8]) -> bool {
        self.scenes.get(scene).is_some_and(|s| s.picture_sha256 == sha(picture) && s.tree_sha256 == sha(tree))
    }

    /// For each scene, why it has to be drawn. `None`: nothing it reached has changed.
    pub(crate) fn why(&self, scenes: &[&String], run: &Run, code: &Code, cwd: &Path, jobs: usize) -> Vec<Option<String>> {
        if let Some(why) = self.why_all(run) {
            return vec![Some(why); scenes.len()];
        }
        let changed_code: Vec<bool> = self.code.iter().map(|(_, name, hash)| hash_now(code, name) != *hash).collect();
        let changed_files = in_parallel(&self.files, jobs, |(path, look, was)| trace::state(&cwd.join(path), *look) != *was);
        let why = |name: &str| {
            let Some(scene) = self.scenes.get(name) else { return Some("it is new".to_owned()) };
            if let Some(unknown) = &scene.unknown {
                return Some(unknown.clone());
            }
            let mut code = self.all.code.iter().chain(&scene.uses.code).filter(|i| changed_code[**i]);
            // Its own code first: that says more than a function every scene runs.
            if let Some((krate, name, _)) = code.next_back().map(|i| &self.code[*i]) {
                let krate = Some(&self.crates[*krate]).filter(|k| !k.is_empty()).map_or("the app", String::as_str);
                return Some(format!("code of {} changed: {}", escape(krate), escape(name)));
            }
            let mut files = self.all.files.iter().chain(&scene.uses.files).filter(|i| changed_files[**i]);
            files.next().map(|i| format!("\"{}\" changed", escape(&self.files[*i].0)))
        };
        scenes.iter().map(|scene| why(scene)).collect()
    }

    fn why_all(&self, now: &Run) -> Option<String> {
        let was = &self.run;
        let what = if was.tool != now.tool {
            "rune-goldens"
        } else if was.toolchain != now.toolchain {
            "the Rust compiler"
        } else if was.library_sha256 != now.library_sha256 {
            "the renderer"
        } else if was.libraries != now.libraries {
            "a C library"
        } else if was.startup != now.startup {
            "code that runs before main"
        } else {
            return None;
        };
        Some(format!("{what} is another one than the map's"))
    }
}

/// The two files of a scene in `goldens`, or `None` when one is missing or can't be read: `compare` says so.
pub(crate) fn golden(goldens: &Path, scene: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let read = |kind: Kind| scene::read_bounded(&goldens.join(kind.file_name(scene)), kind.max_bytes()).ok();
    Some((read(Kind::Picture)?, read(Kind::Tree)?))
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::fs;

    use super::*;
    use crate::code::tests::{APP, compile, ran};

    fn run() -> Run {
        let text = str::to_owned;
        Run { tool: text("1"), toolchain: text("rustc 1"), startup: text("s"), library_sha256: text("l"), libraries: BTreeMap::new() }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp/reach").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seen(scene: &str, functions: &[&str], paths: Result<Vec<PathBuf>, String>) -> Seen {
        let paths = paths.map(|p| p.into_iter().map(|p| (p, Look::Open)).collect());
        Seen { scene: scene.to_owned(), ran: ran(functions), paths, picture: scene.into(), tree: b"tree".to_vec() }
    }

    /// Three scenes: `a` runs `one` and reads a file, `b` runs `two`, and what `lost` read is not known.
    fn map(dir: &Path) -> Map {
        fs::write(dir.join("asset"), "1").unwrap();
        let seen = [
            seen("a", &["one", "text"], Ok(vec![dir.join("asset"), dir.join("none")])),
            seen("b", &["two", "text"], Ok(vec![])),
            seen("lost", &["text"], Err("no trace".to_owned())),
        ];
        let map = record(run(), "llvmpipe".to_owned(), &compile("map", APP), &seen, dir, 2).unwrap();
        // What is read back is what was written.
        map.write(&dir.join("map.json")).unwrap();
        let read = Map::read(&dir.join("map.json")).unwrap();
        assert_eq!(read, map);
        read
    }

    /// Why each of `a`, `b` and a scene that is new is drawn.
    fn why(map: &Map, run: &Run, code: &Code, dir: &Path) -> Vec<Option<String>> {
        let names = ["a", "b", "new"].map(str::to_owned);
        map.why(&names.iter().collect::<Vec<_>>(), run, code, dir, 2)
    }

    #[test]
    fn only_scenes_that_reach_a_change_are_drawn() {
        let dir = folder("why");
        let map = map(&dir);
        let same = compile("same", APP);
        let new = Some("it is new".to_owned());
        assert_eq!(why(&map, &run(), &same, &dir), [None, None, new.clone()]);
        let lost = "lost".to_owned();
        assert_eq!(map.why(&[&lost], &run(), &same, &dir, 1), [Some("no trace".to_owned())]);

        let with = |name: &str, from: &str, to: &str| why(&map, &run(), &compile(name, &APP.replacen(from, to, 1)), &dir);
        let [a, b, _] = &with("one_changed", "1.5", "2.5")[..] else { panic!() };
        assert_eq!((a.as_deref(), b), (Some("code of app changed: one"), &None));
        let [a, b, _] = &with("text_changed", "a text", "b text")[..] else { panic!() };
        assert!(a.is_some() && b.is_some(), "both run it");
        assert_eq!(with("unused_changed", "x ^ 3", "x ^ 9"), [None, None, new.clone()], "`shared` never ran");

        // A file that changes, and one that appears where a scene looked for it.
        fs::write(dir.join("asset"), "2").unwrap();
        assert_eq!(why(&map, &run(), &same, &dir), [Some("\"./asset\" changed".to_owned()), None, new.clone()]);
        fs::write(dir.join("asset"), "1").unwrap();
        fs::write(dir.join("none"), "").unwrap();
        assert_eq!(why(&map, &run(), &same, &dir), [Some("\"./none\" changed".to_owned()), None, new]);
    }

    #[test]
    fn another_compiler_renderer_or_library_draws_every_scene() {
        let dir = folder("all");
        let map = map(&dir);
        let code = compile("all", APP);
        let edits: [fn(&mut Run); 5] = [
            |r| r.tool.push('x'),
            |r| r.toolchain.push('x'),
            |r| r.startup.push('x'),
            |r| r.library_sha256.push('x'),
            |r| drop(r.libraries.insert("lib.a".to_owned(), "file".to_owned())),
        ];
        for edit in edits {
            let mut other = run();
            edit(&mut other);
            assert!(why(&map, &other, &code, &dir).iter().all(|w| w.as_ref().is_some_and(|w| w.ends_with("than the map's"))));
        }
    }

    #[test]
    fn a_golden_answers_only_when_it_is_what_was_drawn() {
        let map = map(&folder("golden"));
        assert!(map.drew("a", b"a", b"tree"));
        assert!(!map.drew("a", b"b", b"tree") && !map.drew("a", b"a", b"b") && !map.drew("new", b"a", b"tree"));
    }

    #[test]
    fn a_damaged_map_is_refused() {
        let map = map(&folder("damaged"));
        let good = serde_json::to_value(&map).unwrap();
        let parse = |v: &serde_json::Value| Map::parse(v.to_string().as_bytes());
        assert_eq!(parse(&good).unwrap(), map);
        let past = map.code.len();
        for (at, value) in [
            ("/version", serde_json::json!(2)),
            ("/all/code", serde_json::json!([past])),
            ("/scenes/a/uses/files", serde_json::json!([99])),
            ("/code/0/0", serde_json::json!(99)),
            ("/scenes/a", serde_json::json!({})),
        ] {
            let mut bad = good.clone();
            *bad.pointer_mut(at).unwrap() = value;
            assert!(parse(&bad).is_err(), "{at}");
        }
    }
}
