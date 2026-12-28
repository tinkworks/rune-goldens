//! The compiled code of an app, function by function: a hash of each function and of what it refers to.
//!
//! It is read from the objects rustc made, not from the program: in an object every function and every constant has a
//! section of its own, with a list of the places that hold the address of another one. Those places are zero in the
//! section, so a function's bytes don't change when something else moves.
//!
//! - A thing with a name (a function, a `static`) is referred to by its name. A constant without one, such as a text or
//!   the bytes of `include_bytes!`, is part of every function that refers to it.
//! - `reached` follows the names from the functions that ran. It stops at a function that has a counter and didn't
//!   run. Anything with no counter (a `static`, assembly, C) counts as used by whatever refers to it.
//! - So when none of the things a scene reached has changed, the scene runs the same instructions on the same data. The
//!   first instruction that differs would be in one of them. This holds for a changed constant, an inlined function and
//!   a trait method that is chosen differently, none of which a list of changed source files shows.
//! - `__start_X` and `__stop_X` are the linker's: the ends of what it gathers from all sections named `X`, for code that
//!   walks over them. No object defines them, so each stands here for all those sections.
//! - Any other name that no object defines comes from Rust's own libraries or the system's. The version of the compiler stands
//!   for the first, the files a scene opens for the second.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use object::read::archive::ArchiveFile;
use object::{Object, ObjectSection, ObjectSymbol, RelocationTarget, SectionIndex, SectionKind, SymbolIndex, SymbolKind};
use sha2::{Digest, Sha256};

use crate::compare::in_parallel;
use crate::trace::Look;
use crate::{profile, scene};

/// The largest object or archive read.
const MAX_BYTES: u64 = 2 << 30;
/// Longer than any chain of constants that refer to constants. A longer one is an error, not a full stack.
const MAX_DEPTH: usize = 200;

type Hash = [u8; 32];

/// A thing with a name, and the hash of everything in it that has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) krate: String,
    pub(crate) hash: Hash,
    /// The names it refers to.
    refs: BTreeSet<String>,
    /// Whether the profile says if it ran.
    counted: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Code {
    pub(crate) items: HashMap<String, Item>,
    /// The names of functions, by their name in a profile.
    counters: HashMap<u64, String>,
    /// What runs before `main`, as one hash, and the names it refers to.
    pub(crate) startup: Hash,
    startup_refs: BTreeSet<String>,
}

/// What one object holds, before those of all objects are put together.
#[derive(Debug, Default)]
struct Part {
    items: Vec<(String, Item)>,
    counters: Vec<(u64, String)>,
    startup: Vec<(Hash, BTreeSet<String>)>,
    /// What this object adds to each section the linker gathers, by the section's name.
    gathered: BTreeMap<String, Item>,
}

/// Reads the objects and archives, each with the name of its crate.
pub(crate) fn read(files: &[(String, PathBuf)], jobs: usize) -> Result<Code, String> {
    let parts = in_parallel(files, jobs, |(krate, path)| {
        let bytes = scene::read_bounded(path, MAX_BYTES).map_err(|e| e.0)?;
        parts(krate, &bytes).map_err(|e| format!("can't read the code in \"{}\": {e}", scene::escape(&path.display().to_string())))
    });
    let mut all = Vec::new();
    for part in parts {
        all.extend(part?);
    }
    Ok(join(all))
}

fn parts(krate: &str, bytes: &[u8]) -> Result<Vec<Part>, String> {
    if !bytes.starts_with(&object::archive::MAGIC) {
        return Ok(vec![part(krate, bytes)?]);
    }
    let archive = ArchiveFile::parse(bytes).map_err(|e| e.to_string())?;
    let mut parts = Vec::new();
    for member in archive.members() {
        let member = member.map_err(|e| e.to_string())?;
        let data = member.data(bytes).map_err(|e| e.to_string())?;
        // Beside objects, an `.rlib` holds rustc's own description of the crate.
        if member.name().ends_with(b".rmeta") || member.name().ends_with(b".rmeta-link") {
            continue;
        }
        parts.push(part(krate, data).map_err(|e| format!("{}: {e}", scene::escape(&String::from_utf8_lossy(member.name()))))?);
    }
    Ok(parts)
}

/// Several objects can define one name: the same function made for several of them, of which the linker takes one. Any
/// of them counts.
fn join(parts: Vec<Part>) -> Code {
    let mut code = Code::default();
    let mut found: HashMap<String, (Item, BTreeSet<Hash>)> = HashMap::new();
    let mut startup = BTreeSet::new();
    let mut gathered: BTreeMap<String, (Item, Vec<Hash>)> = BTreeMap::new();
    for part in parts {
        for (section, item) in part.gathered {
            let (known, hashes) = gathered.entry(section).or_insert_with(|| (item.clone(), Vec::new()));
            hashes.push(item.hash);
            known.refs.extend(item.refs);
        }
        code.counters.extend(part.counters);
        for (name, item) in part.items {
            match found.get_mut(&name) {
                None => {
                    let hashes = BTreeSet::from([item.hash]);
                    found.insert(name, (item, hashes));
                }
                Some((known, hashes)) => {
                    hashes.insert(item.hash);
                    known.refs.extend(item.refs);
                    known.counted &= item.counted;
                }
            }
        }
        for (hash, refs) in part.startup {
            startup.insert(hash);
            code.startup_refs.extend(refs);
        }
    }
    let one = |hashes: &BTreeSet<Hash>| hashes.iter().fold(Sha256::new(), Digest::chain_update).finalize().into();
    code.startup = one(&startup);
    code.items = found.into_iter().map(|(name, (item, hashes))| (name, Item { hash: one(&hashes), ..item })).collect();
    for (section, (item, mut hashes)) in gathered {
        // cargo names the crates in the order they were built, which differs from run to run. Not a set: two objects can
        // add the same bytes, and then there are two entries.
        hashes.sort_unstable();
        let hash = hashes.iter().fold(Sha256::new(), Digest::chain_update).finalize().into();
        for end in ["__start_", "__stop_"] {
            // The linker makes the name only when no object defines it.
            code.items.entry(format!("{end}{section}")).or_insert_with(|| Item { hash, ..item.clone() });
        }
    }
    code
}

impl Code {
    /// The names of everything used by a program in which the functions `ran` (by their names in a profile) ran.
    pub(crate) fn reached(&self, ran: &HashSet<u64>) -> Result<BTreeSet<&str>, String> {
        let mut entered: HashSet<&str> = HashSet::new();
        for id in ran {
            // A function that was put into all its callers has a counter and no code of its own: it is in their code.
            entered.insert(self.counters.get(id).ok_or("a function ran whose code was not found")?);
        }
        let mut next: Vec<&str> = entered.iter().copied().filter(|name| self.items.contains_key(*name)).collect();
        if next.is_empty() {
            return Err("none of the functions that ran has code".to_owned());
        }
        next.extend(self.startup_refs.iter().map(String::as_str));
        let mut reached = BTreeSet::new();
        while let Some(name) = next.pop() {
            let item = self.items.get(name);
            if item.is_some_and(|i| i.counted && !entered.contains(name)) || !reached.insert(name) {
                continue;
            }
            next.extend(item.iter().flat_map(|i| i.refs.iter().map(String::as_str)));
        }
        Ok(reached)
    }
}

struct Reader<'d, 'f> {
    file: &'f object::File<'d>,
    /// The things with a name that each section holds, with the place of each.
    names: HashMap<SectionIndex, Vec<(String, u64)>>,
    /// Sections without a name that were read.
    done: HashMap<SectionIndex, (Hash, BTreeSet<String>)>,
}

/// LLVM's counters and what belongs to them. The place of a function's counter changes with the functions before it.
fn of_the_profile(name: &str) -> bool {
    name.starts_with("__llvm_prf") || name.starts_with("__prof")
}

/// LLVM's own names of constants that have none in the source. They hold a number that changes with the constants before
/// them, so what they stand for is read instead. Only names other objects can't see: an exported `alloc_page` is a
/// function like any other, and other objects refer to it by that name.
fn numbered<'d>(symbol: &impl ObjectSymbol<'d>, name: &str) -> bool {
    symbol.is_local() && [".L", "anon.", "alloc_", "vtable.", "switch.table"].iter().any(|start| name.starts_with(start))
}

/// Whether the linker makes `__start_<name>` and `__stop_<name>` for a section: when its name could be one in C.
fn gathers(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn part(krate: &str, bytes: &[u8]) -> Result<Part, String> {
    let file = object::File::parse(bytes).map_err(|e| format!("not an object ({e}); link-time optimization has to be off"))?;
    let text = |e: object::Error| e.to_string();
    let mut part = Part::default();
    let mut counted = HashSet::new();
    let mut names: HashMap<SectionIndex, Vec<(String, u64)>> = HashMap::new();
    let mut functions = HashSet::new();
    for symbol in file.symbols() {
        let Some(section) = symbol.section_index() else { continue };
        if matches!(symbol.kind(), SymbolKind::Section | SymbolKind::File) {
            continue;
        }
        let name = symbol.name().map_err(text)?;
        if name.is_empty() || of_the_profile(name) || numbered(&symbol, name) {
            continue;
        }
        if symbol.kind() == SymbolKind::Text {
            functions.insert(name.to_owned());
        }
        names.entry(section).or_default().push((name.to_owned(), symbol.address()));
    }
    for section in file.sections() {
        if section.name().map_err(text)? == "__llvm_prf_names" {
            for (id, name) in profile_names(section.data().map_err(text)?)? {
                counted.insert(name.clone());
                part.counters.push((id, name));
            }
        }
    }
    let mut reader = Reader { file: &file, names, done: HashMap::new() };
    let sections: Vec<(SectionIndex, Vec<(String, u64)>)> = reader.names.iter().map(|(i, n)| (*i, n.clone())).collect();
    for (index, names) in sections {
        let (hash, refs) = reader.content(index, 0)?;
        for (name, at) in names {
            let hash = Sha256::new().chain_update(hash).chain_update(at.to_le_bytes()).finalize().into();
            let item =
                Item { krate: krate.to_owned(), hash, refs: refs.clone(), counted: functions.contains(&name) && counted.contains(&name) };
            part.items.push((name, item));
        }
    }
    for section in file.sections() {
        let name = section.name().map_err(text)?;
        if name.starts_with(".init_array") || name.starts_with(".ctors") || name.starts_with(".preinit_array") {
            part.startup.push(reader.content(section.index(), 0)?);
        }
        if gathers(name) && !of_the_profile(name) {
            let (hash, refs) = reader.content(section.index(), 0)?;
            let item = Item { krate: krate.to_owned(), hash, refs: BTreeSet::new(), counted: false };
            // An object can hold several of one name: the linker keeps their order.
            let known = part.gathered.entry(name.to_owned()).or_insert(Item { hash: Hash::default(), ..item });
            known.hash = Sha256::new().chain_update(known.hash).chain_update(hash).finalize().into();
            known.refs.extend(refs);
        }
    }
    Ok(part)
}

/// The names of the functions with a counter, from `__llvm_prf_names`: the size, a 0 for "not compressed", and the names
/// with a byte 1 between them. That of a function other objects can't see has the object's name and a `;` before it.
fn profile_names(mut bytes: &[u8]) -> Result<Vec<(u64, String)>, String> {
    let mut names = Vec::new();
    while let Some(first) = bytes.iter().position(|b| *b != 0) {
        bytes = &bytes[first..];
        let mut size = 0usize;
        let mut digits = 0;
        loop {
            let (byte, rest) = bytes.split_first().ok_or("its list of functions is cut off")?;
            bytes = rest;
            if digits > 4 {
                return Err("its list of functions can't be read".to_owned());
            }
            size |= usize::from(byte & 0x7f) << (7 * digits);
            digits += 1;
            if byte & 0x80 == 0 {
                break;
            }
        }
        let Some((0, rest)) = bytes.split_first().map(|(b, rest)| (*b, rest)) else {
            return Err("its list of functions is compressed".to_owned());
        };
        let (list, rest) = rest.split_at_checked(size).ok_or("its list of functions is cut off")?;
        bytes = rest;
        for full in list.split(|b| *b == 1) {
            let text = std::str::from_utf8(full).map_err(|_| "the name of a function is not text".to_owned())?;
            let name = text.rsplit_once(';').map_or(text, |(_, name)| name);
            names.push((profile::id(full), name.to_owned()));
        }
    }
    Ok(names)
}

impl Reader<'_, '_> {
    /// The hash of a section, with that of every section without a name it refers to, and the names both refer to.
    fn content(&mut self, index: SectionIndex, depth: usize) -> Result<(Hash, BTreeSet<String>), String> {
        if let Some(done) = self.done.get(&index) {
            return Ok(done.clone());
        }
        if depth > MAX_DEPTH {
            return Err("constants that refer to each other in a circle".to_owned());
        }
        let text = |e: object::Error| e.to_string();
        let section = self.file.section_by_index(index).map_err(text)?;
        let mut hash = Sha256::new();
        // Memory that starts as zeros has a size and no bytes.
        hash.update([u8::from(section.kind() == SectionKind::Text)]);
        hash.update(section.size().to_le_bytes());
        hash.update(section.data().map_err(text)?);
        let mut refs = BTreeSet::new();
        for (at, relocation) in section.relocations() {
            hash.update(at.to_le_bytes());
            hash.update(format!("{:?}", relocation.flags()));
            let target = match relocation.target() {
                RelocationTarget::Symbol(symbol) => self.target(symbol, relocation.addend(), depth, &mut refs)?,
                RelocationTarget::Section(section) => self.section(section, relocation.addend(), depth, &mut refs)?,
                other => Target::Known(format!("{other:?}")),
            };
            let (what, addend) = match target {
                Target::Known(what) => (what, relocation.addend()),
                // The addend says where in the pool the entry is.
                Target::Entry(what) => (what, 0),
                Target::Counter => continue,
            };
            hash.update(addend.to_le_bytes());
            hash.update((what.len() as u64).to_le_bytes());
            hash.update(what);
        }
        let found = (hash.finalize().into(), refs);
        self.done.insert(index, found.clone());
        Ok(found)
    }

    fn target(&mut self, symbol: SymbolIndex, addend: i64, depth: usize, refs: &mut BTreeSet<String>) -> Result<Target, String> {
        let text = |e: object::Error| e.to_string();
        let symbol = self.file.symbol_by_index(symbol).map_err(text)?;
        if let (SymbolKind::Section, Some(section)) = (symbol.kind(), symbol.section_index()) {
            return self.section(section, addend, depth, refs);
        }
        let name = symbol.name().map_err(text)?;
        if of_the_profile(name) {
            return Ok(Target::Counter);
        }
        if let (true, Some(section)) = (name.is_empty() || numbered(&symbol, name), symbol.section_index()) {
            let place = symbol.address();
            return Ok(match self.section(section, place.cast_signed(), depth, refs)? {
                Target::Known(what) => Target::Known(format!("{what}+{place}")),
                // The entry is the one the name stands at, and the addend counts from there.
                Target::Entry(what) => Target::Known(what),
                Target::Counter => Target::Counter,
            });
        }
        refs.insert(name.to_owned());
        Ok(Target::Known(name.to_owned()))
    }

    /// What is at `place` in a section: all of the section, unless it is a pool.
    fn section(&mut self, index: SectionIndex, place: i64, depth: usize, refs: &mut BTreeSet<String>) -> Result<Target, String> {
        let text = |e: object::Error| e.to_string();
        let section = self.file.section_by_index(index).map_err(text)?;
        let name = section.name().map_err(text)?;
        if of_the_profile(name) {
            return Ok(Target::Counter);
        }
        if section.relocations().next().is_none()
            && let Some(entry) = usize::try_from(place).ok().and_then(|place| pooled(name, section.data().ok()?, place))
        {
            return Ok(Target::Entry(crate::trace::hex(entry)));
        }
        if let Some(names) = self.names.get(&index) {
            refs.extend(names.iter().map(|(name, _)| name.clone()));
            return Ok(Target::Known(names.iter().fold(String::new(), |all, (name, at)| all + &format!("{name}+{at} "))));
        }
        let (hash, more) = self.content(index, depth + 1)?;
        refs.extend(more);
        Ok(Target::Known(crate::trace::hex(&hash)))
    }
}

/// The one entry at `place` of a section in which LLVM keeps constants of many functions: numbers of one size
/// (`.rodata.cst16`), or texts that end with a zero (`.rodata.str1.1`). `None` when it isn't such a section or place.
fn pooled<'d>(name: &str, data: &'d [u8], place: usize) -> Option<&'d [u8]> {
    if name.starts_with(".rodata.str1.") {
        let rest = data.get(place..)?;
        return rest.get(..=rest.iter().position(|b| *b == 0)?);
    }
    let size: usize = name.strip_prefix(".rodata.cst")?.parse().ok()?;
    if size == 0 || !place.is_multiple_of(size) {
        return None;
    }
    data.get(place..place.checked_add(size)?)
}

enum Target {
    /// A name, or the hash of something without one.
    Known(String),
    /// The bytes of one constant of a pool.
    Entry(String),
    /// A counter: which one doesn't matter.
    Counter,
}

/// The files of the C libraries a build script links that are not in an `.rlib`: `lib<name>.a` or `.so` in `folders`.
pub(crate) fn libraries(names: &BTreeSet<String>, folders: &BTreeSet<PathBuf>) -> BTreeMap<PathBuf, Look> {
    let plain = |name: &str| name.rsplit_once('=').map_or(name, |(_, name)| name).to_owned();
    let folder = |folder: &Path| PathBuf::from(plain(&folder.to_string_lossy()));
    names
        .iter()
        .flat_map(|name| [format!("lib{}.a", plain(name)), format!("lib{}.so", plain(name))])
        .flat_map(|file| folders.iter().map(move |f| folder(f).join(&file)))
        .filter(|path| path.is_file())
        .map(|path| (path, Look::Open))
        .collect()
}

/// On objects rustc makes here, which are ELF on Linux only.
#[cfg(test)]
#[cfg(target_os = "linux")]
pub(crate) mod tests {
    use std::process::Command;

    use super::*;

    /// The object of a small crate, compiled as `cargo::build_counted` does.
    fn object(name: &str, source: &str) -> Vec<u8> {
        // Each test is a process of its own, and several use one name.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("target/tmp/code_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lib.rs"), source).unwrap();
        // From its own folder: the path of the source is in the code, for the messages of panics.
        let out = Command::new("rustc")
            .current_dir(&dir)
            .args(["--edition=2024", "--crate-type=lib", "--crate-name=app", "-Ccodegen-units=1", "--emit=obj"])
            .args(profile::FLAGS)
            .args(["-o", "lib.o", "lib.rs"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let bytes = std::fs::read(dir.join("lib.o")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        bytes
    }

    pub(crate) fn compile(name: &str, source: &str) -> Code {
        join(parts("app", &object(name, source)).unwrap())
    }

    pub(crate) fn ran(names: &[&str]) -> HashSet<u64> {
        names.iter().map(|n| profile::id(n.as_bytes())).collect()
    }

    /// Two functions that nothing calls from here, and one that both can call.
    pub(crate) const APP: &str = r#"
const SIZE: f64 = 1.5;
static TABLE: [fn(u32) -> u32; 2] = [far, far];
#[unsafe(no_mangle)] pub fn one(x: f64) -> f64 { x * SIZE }
#[unsafe(no_mangle)] pub fn two(x: u32) -> u32 { if x > 5 { shared(x) } else { TABLE[(x % 2) as usize](x) } }
#[unsafe(no_mangle)] pub fn text() -> &'static str { "a text" }
#[unsafe(no_mangle)] pub fn other(x: f64) -> f64 { x * 7.25 }
#[unsafe(no_mangle)] #[inline(never)] pub fn shared(x: u32) -> u32 { x ^ 3 }
#[unsafe(no_mangle)] #[inline(never)] pub fn far(x: u32) -> u32 { x ^ 4 }
"#;

    /// The functions of `APP` whose hash is another one after a change.
    fn changed(name: &str, from: &str, to: &str) -> Vec<&'static str> {
        assert!(APP.contains(from));
        let (old, new) = (compile(&format!("{name}_old"), APP), compile(&format!("{name}_new"), &APP.replacen(from, to, 1)));
        let names = ["far", "one", "other", "shared", "text", "two"];
        names.into_iter().filter(|n| old.items[*n].hash != new.items[*n].hash).collect()
    }

    #[test]
    fn a_change_shows_in_the_functions_that_hold_it_and_no_others() {
        assert_eq!(changed("constant", "1.5", "2.5"), ["one"]);
        assert_eq!(changed("text", "a text", "b text"), ["text"]);
        assert_eq!(changed("body", "x ^ 3", "x ^ 9"), ["shared"]);
        // The constants and counters of the functions after it move.
        let more = "const SIZE: f64 = 1.5; #[unsafe(no_mangle)] pub fn a(x: f64) -> f64 { println!(\"new\"); x * 3.25 }";
        assert_eq!(changed("added", "const SIZE: f64 = 1.5;", more), [""; 0]);
        // `two` can panic, and the message has its line.
        assert_eq!(changed("line", "const SIZE", "\nconst SIZE"), ["two"]);
    }

    /// The code of several objects, one for each source.
    fn link(name: &str, sources: &[&str]) -> Code {
        let objects = sources.iter().enumerate().map(|(i, source)| object(&format!("{name}_{i}"), source));
        join(objects.flat_map(|bytes| parts("app", &bytes).unwrap()).collect())
    }

    /// Regression: an exported function was taken for a constant of LLVM's because of its name, and had no hash.
    #[test]
    fn an_exported_function_named_like_a_constant_is_seen() {
        for name in ["alloc_page", "vtable.page", "anon.page", "switch.table.page"] {
            let caller = format!(
                r#"unsafe extern "C" {{ #[link_name = "{name}"] safe fn page(x: u32) -> u32; }}
                #[unsafe(no_mangle)] pub fn caller(x: u32) -> u32 {{ page(x) }}"#
            );
            let hash = |number: u32| {
                let page = format!(r#"#[unsafe(export_name = "{name}")] pub extern "C" fn page(x: u32) -> u32 {{ x ^ {number} }}"#);
                let code = link(&format!("exported_{number}"), &[&caller, &page]);
                assert!(code.reached(&ran(&["caller", name])).unwrap().contains(name), "{name}");
                code.items[name].hash
            };
            assert_ne!(hash(3), hash(9), "{name}");
            assert_eq!(hash(3), hash(3), "{name}");
        }
    }

    /// Regression: code that walks over a section refers only to its ends, which no object defines.
    #[test]
    fn an_entry_added_to_a_section_the_linker_gathers_is_seen() {
        let walk = r#"
unsafe extern "C" { #[link_name = "__start_pages"] static START: usize; #[link_name = "__stop_pages"] static STOP: usize; }
#[unsafe(no_mangle)] pub fn walk() -> usize { (&raw const STOP as usize) - (&raw const START as usize) }
"#;
        let entry = |name: &str, body: &str| {
            format!(
                r#"#[used] #[unsafe(link_section = "pages")] static {name}: fn() -> u32 = {{
                #[unsafe(export_name = "page_{name}")] fn page() -> u32 {{ {body} }} page }};"#
            )
        };
        let (a, b) = (entry("A", "1"), entry("B", "2"));
        let number = r#"#[used] #[unsafe(link_section = "pages")] static N: u32 = 7;"#;
        let ends = |code: &Code| ["__start_pages", "__stop_pages"].map(|end| code.items[end].hash);
        let old = link("gathered_old", &[walk, &a, number]);
        for (what, new) in [
            ("in an object that has one", link("gathered_same", &[walk, &format!("{a}{b}"), number])),
            ("in another object", link("gathered_other", &[walk, &a, number, &b])),
            ("with the bytes of one that is there", link("gathered_equal", &[walk, &a, number, number])),
        ] {
            let (was, is) = (ends(&old), ends(&new));
            assert!(was[0] != is[0] && was[1] != is[1], "{what}");
        }
        assert_eq!(ends(&old), ends(&link("gathered_order", &[number, &a, walk])), "cargo's order of the crates doesn't count");

        // An entry's function counts when it ran, and only then.
        let reached = old.reached(&ran(&["walk"])).unwrap();
        assert!(reached.contains("__start_pages") && !reached.contains("page_A"));
        assert!(old.reached(&ran(&["walk", "page_A"])).unwrap().contains("page_A"));
    }

    #[test]
    fn sections_the_linker_gathers_have_names_of_c() {
        assert!(["pages", "_p1", "linkme_PAGES"].into_iter().all(gathers));
        assert!(!["", ".text", ".data.pages", "1p", "a.b", "a-b"].into_iter().any(gathers));
    }

    #[test]
    fn what_ran_reaches_what_it_uses_but_not_functions_that_did_not_run() {
        let code = compile("reached", APP);
        let reached = |names: &[&str]| -> Vec<String> {
            let all = code.reached(&ran(names)).unwrap();
            ["far", "one", "shared", "two"].iter().filter(|n| all.contains(**n)).map(|n| (*n).to_owned()).collect()
        };
        assert_eq!(reached(&["one"]), ["one"]);
        assert_eq!(reached(&["two"]), ["two"]);
        assert_eq!(reached(&["two", "far"]), ["far", "two"]);
        let table = |names: &[&str]| code.reached(&ran(names)).unwrap().iter().any(|n| n.contains("TABLE"));
        assert!(table(&["two"]) && !table(&["one"]), "a static has no counter: it counts where it is used");
        assert!(code.reached(&ran(&["one", "from elsewhere"])).unwrap_err().contains("was not found"));
        assert!(code.reached(&ran(&[])).is_err());
    }

    #[test]
    fn what_runs_before_main_has_a_hash_of_its_own() {
        let start = r#"#[used] #[unsafe(link_section = ".init_array")] static START: extern "C" fn() = { extern "C" fn f() {} f };"#;
        assert_ne!(compile("startup", &format!("{APP}{start}")).startup, compile("no_startup", APP).startup);
    }

    #[test]
    fn a_damaged_object_is_an_error_not_a_panic() {
        let bytes = object("damaged", APP);
        assert!(part("app", b"BC\xC0\xDE").unwrap_err().contains("link-time optimization"));
        for end in (0..bytes.len()).step_by(97) {
            assert!(part("app", &bytes[..end]).is_err(), "{end}");
        }
        for at in (0..bytes.len()).step_by(61) {
            let mut bad = bytes.clone();
            bad[at] ^= 0xff;
            let _ = part("app", &bad);
        }
    }

    #[test]
    fn one_entry_of_a_pool_is_read() {
        assert_eq!(pooled(".rodata.cst4", b"aaaabbbb", 4), Some(&b"bbbb"[..]));
        assert_eq!(pooled(".rodata.str1.1", b"one\0two\0", 4), Some(&b"two\0"[..]));
        for (name, place) in [(".rodata.cst4", 2), (".rodata.cst4", 8), (".rodata.str1.1", 9), (".rodata.cst0", 0), (".rodata.f", 0)] {
            assert_eq!(pooled(name, b"aaaabbbb", place), None, "{name} {place}");
        }
    }

    #[test]
    fn lists_of_function_names() {
        let names = profile_names(b"\x07\0a\x01x.0;b\0\0\x01\0c\0").unwrap();
        assert_eq!(names.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(names[1].0, profile::id(b"x.0;b"));
        for bad in [&b"\x05"[..], b"\x05\0ab", b"\x05\x03abcde", b"\xff\xff\xff\xff\xff\xff"] {
            assert!(profile_names(bad).is_err(), "{bad:?}");
        }
    }
}
