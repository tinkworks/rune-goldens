//! `draw --out <dir> (--app <program> | --manifest <Cargo.toml>) [<scene>...]`: draws an app's scenes without a screen.
//!
//! - The capture program is the Rune app itself, built with Rune's `tooling`: `--list-scenes --json` names its scenes,
//!   and `--scene S --settle --snap P --tree T` draws one. It is built once at most, asked for its scenes once, and then
//!   started once per scene, on several processes at a time.
//! - Every process gets an environment made here and nothing of the caller's: one Vulkan driver, llvmpipe, through a
//!   manifest that names the library that was hashed; no system fonts; empty home, temp and data folders of its own; one
//!   time zone and language. Only compiled shaders pass from one to the next. A process that says it drew with anything else, or doesn't say, is an error.
//! - All or nothing. The scenes are drawn in a folder next to `out`, which becomes `out` when every one of them is
//!   there and readable. `out` must be missing or empty, so that no picture of an earlier run is taken for a new one.
//! - `--map` saves what each scene reached beside drawing it (`crate::reach`). `--reach` draws only the scenes a change
//!   reaches, and takes the golden of every other one, but only when it is, byte for byte, what was drawn for the map.
//!   So `out` holds what drawing every scene would have given, and `compare` gives the same answer.
//! - Exit codes: 0 drawn, 2 not, and then `out` is as it was.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::code::Code;
use crate::compare::{MATCH, NO_ANSWER, Outcome, in_parallel};
use crate::reach::{Map, Run, Seen};
use crate::scene::{self, Kind, escape, shown};
use crate::{cargo, code, picture, process, profile, reach, rune, trace};

/// The file beside the pictures that says what drew them.
pub(crate) const RECORD: &str = "renderer.json";
/// The largest driver library read, to hash it.
const MAX_LIBRARY_BYTES: u64 = 256 << 20;
/// The largest file `--tree` writes that is read. It holds every element, not only the accessibility tree.
const MAX_DUMP_BYTES: u64 = 64 << 20;
/// For fontconfig, which Rune finds system fonts with: a configuration that names no folder. Without it, it reads the
/// machine's, whose folders are absolute paths.
const NO_FONTS: &str = "<?xml version=\"1.0\"?>\n<fontconfig></fontconfig>\n";
/// The largest driver manifest read.
const MAX_MANIFEST_BYTES: u64 = 64 << 10;

pub(crate) struct Options {
    pub(crate) app: App,
    pub(crate) out: PathBuf,
    /// The Vulkan manifest of Mesa's llvmpipe. Unset: looked for where Linux distributions put it.
    pub(crate) driver: Option<PathBuf>,
    /// How many scenes are drawn at once.
    pub(crate) jobs: usize,
    /// For each start of the app.
    pub(crate) timeout: Duration,
    /// The scenes to draw. None: all.
    pub(crate) scenes: Vec<String>,
    /// What to do with the map of what each scene reaches.
    pub(crate) reach: Reach,
}

pub(crate) enum Reach {
    /// Nothing: draw all scenes wanted.
    Off,
    /// Save it here.
    Record(PathBuf),
    /// Draw only scenes that reach something that is not as in the map; take the others from `goldens`.
    Use { map: PathBuf, goldens: PathBuf },
}

pub(crate) enum App {
    Program(PathBuf),
    Build { manifest: PathBuf, bin: Option<String> },
}

#[derive(Serialize)]
struct Record<'a> {
    version: u32,
    renderer: Renderer<'a>,
    fonts: Fonts,
}

#[derive(Serialize)]
struct Renderer<'a> {
    /// As the driver names itself.
    name: &'a str,
    /// Of the driver's library.
    library_sha256: &'a str,
}

#[derive(Serialize)]
struct Fonts {
    /// Whether the app could read the machine's fonts. Always false: it has only its own.
    system: bool,
}

pub(crate) fn run(options: &Options) -> Outcome {
    match draw(options) {
        Ok(text) => Outcome { code: MATCH, text },
        Err(problems) => Outcome {
            code: NO_ANSWER,
            text: problems.iter().fold("no answer: nothing was drawn\n".to_owned(), |text, p| text + "  " + p + "\n"),
        },
    }
}

/// The folder the scenes are drawn in, next to `out`. It is removed with everything left in it when this is dropped.
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The folders of one start of the app, all empty: what one start writes, no other finds, or a picture would depend on
/// which scene was drawn first. They are removed when this is dropped.
struct Start(PathBuf);

impl Drop for Start {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Start {
    fn new(work: &Work, name: &str) -> Result<Start, String> {
        let start = Start(work.starts().join(name));
        [start.0.clone(), start.home(), start.temp(), start.data(), start.system_data()]
            .iter()
            .try_for_each(fs::create_dir)
            .map_err(|e| format!("can't make its folders: {e}"))?;
        Ok(start)
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    fn temp(&self) -> PathBuf {
        self.0.join("temp")
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    /// In place of the machine's folders that fonts, dictionaries and Vulkan layers are looked for in.
    fn system_data(&self) -> PathBuf {
        self.0.join("system-data")
    }
}

impl Work {
    fn new(out: &Path) -> Result<Work, String> {
        let Some(name) = out.file_name() else { return Err(format!("{} is not a name for a new folder", shown(out))) };
        match fs::symlink_metadata(out) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("can't read {}: {e}", shown(out))),
            Ok(meta) if !meta.is_dir() => return Err(format!("{} is not a folder", shown(out))),
            Ok(_) => {
                let mut entries = fs::read_dir(out).map_err(|e| format!("can't read folder {}: {e}", shown(out)))?;
                if entries.next().is_some() {
                    return Err(format!("{} is not empty: draw into a new folder", shown(out)));
                }
            }
        }
        let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let make = || {
            fs::create_dir_all(parent)?;
            let mut hidden = OsString::from(".");
            hidden.push(name);
            hidden.push(format!(".{}.drawing", std::process::id()));
            let work = fs::canonicalize(parent)?.join(hidden);
            fs::create_dir(&work)?;
            let work = Work(work);
            for dir in [work.scenes(), work.dumps(), work.starts(), work.shaders(), work.seen()] {
                fs::create_dir(dir)?;
            }
            fs::write(work.fonts(), NO_FONTS)?;
            Ok(work)
        };
        make().map_err(|e: std::io::Error| format!("can't make a folder next to {}: {e}", shown(out)))
    }

    /// Becomes `out`.
    fn scenes(&self) -> PathBuf {
        self.0.join("scenes")
    }

    fn dumps(&self) -> PathBuf {
        self.0.join("dumps")
    }

    /// Holds the folders of each start of the app.
    fn starts(&self) -> PathBuf {
        self.0.join("starts")
    }

    /// Mesa keeps compiled shaders here, so the first scene saves the others that time. The one folder they share.
    fn shaders(&self) -> PathBuf {
        self.0.join("shaders")
    }

    fn fonts(&self) -> PathBuf {
        self.0.join("fonts.conf")
    }

    /// Holds the profile and the trace of each scene.
    fn seen(&self) -> PathBuf {
        self.0.join("seen")
    }

    fn driver(&self) -> PathBuf {
        self.0.join("driver.json")
    }
}

fn draw(options: &Options) -> Result<String, Vec<String>> {
    let one = |e: String| vec![e];
    // What can be wrong without the app comes first: a build can take minutes.
    let work = Work::new(&options.out).map_err(one)?;
    let library = driver_library(options.driver.as_deref()).map_err(one)?;
    let digest = sha256(&library).map_err(one)?;
    // Our own manifest, so that the library loaded is the one hashed.
    let manifest = serde_json::json!({
        "file_format_version": "1.0.1",
        "ICD": { "library_path": library.to_str().ok_or_else(|| one(format!("{}: the path is not text", shown(&library))))?, "api_version": "1.1.0" },
    });
    fs::write(work.driver(), manifest.to_string()).map_err(|e| one(format!("can't write the driver's manifest: {e}")))?;

    let map = match &options.reach {
        Reach::Use { map, goldens } => Some((Map::read(map).map_err(one)?, goldens)),
        Reach::Off | Reach::Record(_) => None,
    };
    let cwd = std::env::current_dir().map_err(|e| one(format!("can't tell the current folder: {e}")))?;
    if let Reach::Record(_) = options.reach {
        tracer(&work).map_err(one)?;
    }

    let mut looked_into = None;
    let app = match (&options.app, &options.reach) {
        (App::Program(path), _) => fs::canonicalize(path).map_err(|e| one(format!("can't find the app {}: {e}", shown(path))))?,
        (App::Build { manifest, bin }, Reach::Off) => cargo::build(manifest, bin.as_deref()).map_err(one)?,
        (App::Build { manifest, bin }, Reach::Record(_) | Reach::Use { .. }) => {
            let (program, run, code) = look_into(manifest, bin.as_deref(), &cwd, &digest, options.jobs).map_err(one)?;
            looked_into = Some((run, code));
            program
        }
    };
    // A scene's name has no dot, so this one is free.
    let listed = Start::new(&work, "list.scenes")
        .and_then(|start| process::run(command(&app, &work, &start, None).args(["--list-scenes", "--json"]), options.timeout))
        .and_then(|ran| rune::scenes(&ran.stdout))
        .map_err(|e| one(format!("{} --list-scenes: {e}", shown(&app))))?;
    let wanted: BTreeSet<&String> = options.scenes.iter().collect();
    let unknown: Vec<String> = wanted
        .iter()
        .filter(|s| !listed.contains(**s))
        .map(|s| format!("unknown scene \"{}\": the app doesn't list it", escape(s)))
        .collect();
    if !unknown.is_empty() {
        return Err(unknown);
    }
    let scenes: Vec<&String> = if wanted.is_empty() { listed.iter().collect() } else { wanted.into_iter().collect() };

    let mut text = String::new();
    let record = matches!(options.reach, Reach::Record(_));
    let mut drawn = Drawn::default();
    let mut reached = scenes.clone();
    let mut kept = Vec::new();
    if let (Some((map, goldens)), Some((run, code))) = (&map, &looked_into) {
        reached.clear();
        for (scene, why) in scenes.iter().copied().zip(map.why(&scenes, run, code, &cwd, options.jobs)) {
            let why = match (why, reach::golden(goldens, scene)) {
                (Some(why), _) => why,
                (None, Some((picture, tree))) if map.drew(scene, &picture, &tree) => {
                    kept.push((scene, picture, tree));
                    continue;
                }
                (None, _) => "its golden is not what was drawn for the map".to_owned(),
            };
            text.push_str(&format!("draw      {scene}: {why}\n"));
            reached.push(scene);
        }
    }
    drawn.add(&reached, &app, &work, options, record)?;
    // The goldens answer for a scene only when this machine would have drawn it with the same renderer.
    if let Some((map, _)) = &map
        && !kept.is_empty()
        && drawn.renderers.iter().any(|name| *name != map.renderer)
    {
        text.push_str(&format!("draw      the other {}: the renderer is another one than the map's\n", kept.len()));
        let rest: Vec<&String> = kept.drain(..).map(|(scene, _, _)| scene).collect();
        drawn.add(&rest, &app, &work, options, record)?;
        reached.extend(rest);
    }
    for (scene, picture, tree) in &kept {
        for (kind, bytes) in [(Kind::Picture, picture), (Kind::Tree, tree)] {
            scene::write_atomic(&work.scenes(), &kind.file_name(scene), bytes).map_err(|e| one(e.0))?;
        }
    }
    if let (true, Some((map, _))) = (reached.is_empty(), &map) {
        drawn.renderers.insert(map.renderer.clone());
    }
    let mut renderers = drawn.renderers.into_iter();
    let (Some(name), None) = (renderers.next(), renderers.next()) else {
        return Err(one("the scenes were not all drawn with one renderer".to_owned()));
    };
    write_record(&work, &name, &digest).map_err(one)?;
    text.push_str(&format!("{} scenes drawn in {} with {}\n", reached.len(), shown(&options.out), escape(&name)));
    if map.is_some() {
        text.push_str(&format!("{} scenes taken from the goldens: nothing they reach has changed\n", kept.len()));
    }
    if let (Reach::Record(path), Some((run, code))) = (&options.reach, looked_into) {
        let map = reach::record(run, name, &code, &drawn.seen, &cwd, options.jobs).map_err(one)?;
        map.write(path).map_err(one)?;
        text.push_str(&format!("what {} scenes reach is in {}\n", map.scenes(), shown(path)));
    }
    // An empty folder is replaced, one that isn't empty any more is not.
    fs::rename(work.scenes(), &options.out).map_err(|e| one(format!("can't make {}: {e}", shown(&options.out))))?;
    Ok(text)
}

/// Builds the app so that it can say what it ran, and reads its code.
fn look_into(manifest: &Path, bin: Option<&str>, cwd: &Path, digest: &str, jobs: usize) -> Result<(PathBuf, Run, Code), String> {
    let built = cargo::build_counted(manifest, bin)?;
    let code = code::read(&built.code, jobs)?;
    let mut libraries = BTreeMap::new();
    for (path, state) in trace::states(&code::libraries(&built.libraries, &built.folders), jobs) {
        libraries.insert(reach::from_here(&path, cwd)?, state);
    }
    let run = Run {
        tool: env!("CARGO_PKG_VERSION").to_owned(),
        toolchain: built.toolchain,
        startup: trace::hex(&code.startup),
        library_sha256: digest.to_owned(),
        libraries,
    };
    Ok((built.program, run, code))
}

fn write_record(work: &Work, name: &str, digest: &str) -> Result<(), String> {
    let record = Record { version: 1, renderer: Renderer { name, library_sha256: digest }, fonts: Fonts { system: false } };
    let mut bytes = serde_json::to_vec_pretty(&record).map_err(|e| format!("can't write {RECORD}: {e}"))?;
    bytes.push(b'\n');
    scene::write_atomic(&work.scenes(), RECORD, &bytes).map_err(|e| e.0)
}

/// Fails when strace can't trace a program here.
fn tracer(work: &Work) -> Result<(), String> {
    let start = Start::new(work, "strace.check")?;
    process::run(&mut command(Path::new("/bin/true"), work, &start, Some(&work.seen().join("check"))), Duration::from_secs(10))
        .map(drop)
        .map_err(|e| format!("--map needs strace 6.6 or later (Debian, Ubuntu: strace) to see which files a scene reads: {e}"))
}

/// What came of the scenes drawn so far.
#[derive(Default)]
struct Drawn {
    renderers: BTreeSet<String>,
    seen: Vec<Seen>,
}

impl Drawn {
    fn add(&mut self, scenes: &[&String], app: &Path, work: &Work, options: &Options, record: bool) -> Result<(), Vec<String>> {
        let drawn = in_parallel(scenes, options.jobs, |scene| draw_one(app, scene, work, options.timeout, record));
        let mut problems = Vec::new();
        for (scene, result) in scenes.iter().zip(drawn) {
            match result {
                Ok((name, seen)) => {
                    self.renderers.insert(name);
                    self.seen.extend(seen);
                }
                Err(e) => problems.push(format!("scene {scene}: {e}")),
            }
        }
        if problems.is_empty() { Ok(()) } else { Err(problems) }
    }
}

/// Draws one scene and gives the renderer's name and, with `record`, what the scene reached.
fn draw_one(app: &Path, scene: &str, work: &Work, timeout: Duration, record: bool) -> Result<(String, Option<Seen>), String> {
    let picture = work.scenes().join(Kind::Picture.file_name(scene));
    let dump = work.dumps().join(format!("{scene}.json"));
    let start = Start::new(work, scene)?;
    let log = work.seen().join(format!("{scene}.trace"));
    let profiles = work.seen().join(scene);
    let mut command = command(app, work, &start, record.then_some(log.as_path()));
    if record {
        // One for each process: the app may start itself again.
        command.env("LLVM_PROFILE_FILE", profiles.join("%p"));
    }
    command.args(["--scene", scene, "--settle", "--snap"]).arg(&picture).arg("--tree").arg(&dump);
    let ran = process::run(&mut command, timeout)?;
    let renderer = rune::renderer(&ran.stderr)?;
    let bytes = scene::read_bounded(&picture, Kind::Picture.max_bytes()).map_err(|e| e.0)?;
    picture::check(&bytes).map_err(|e| format!("its picture is {e}"))?;
    let tree = rune::tree(&scene::read_bounded(&dump, MAX_DUMP_BYTES).map_err(|e| e.0)?)?;
    scene::write_atomic(&work.scenes(), &Kind::Tree.file_name(scene), &tree).map_err(|e| e.0)?;
    let seen = if record { Some(seen(scene, &log, &profiles, work, bytes, tree)?) } else { None };
    Ok((renderer, seen))
}

/// What strace and the app's counters say. Both files are removed: a profile is 85 MB for a small app.
fn seen(scene: &str, log: &Path, profiles: &Path, work: &Work, picture: Vec<u8>, tree: Vec<u8>) -> Result<Seen, String> {
    let mut ran = HashSet::new();
    let written = fs::read_dir(profiles).map_err(|_| {
        "it wrote no profile: does the app's cargo configuration set `target.*.rustflags`? Then set them in RUSTFLAGS instead".to_owned()
    })?;
    for file in written {
        let file = file.map_err(|e| format!("can't read its profile: {e}"))?;
        ran.extend(profile::ran(&scene::read_bounded(&file.path(), profile::MAX_BYTES).map_err(|e| e.0)?)?);
    }
    let _ = fs::remove_dir_all(profiles);
    let cwd = std::env::current_dir().map_err(|e| format!("can't tell the current folder: {e}"))?;
    let trace = scene::read_bounded(log, trace::MAX_BYTES).map_err(|e| e.0)?;
    let _ = fs::remove_file(log);
    Ok(Seen { scene: scene.to_owned(), ran, paths: trace::paths(&trace, &cwd, &work.0), picture, tree })
}

/// The app with the environment every scene is drawn in, and nothing else in it. With `log`, strace writes there which
/// files it looks at.
fn command(app: &Path, work: &Work, start: &Start, log: Option<&Path>) -> Command {
    let mut command = log.map_or_else(|| Command::new(app), |log| trace::command(app, log));
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", start.home())
        .env("TMPDIR", start.temp())
        .env("LC_ALL", "C.UTF-8")
        .env("TZ", "UTC")
        // Fonts: off, and no folder to find one in should the app turn them on again.
        .env("RUNE_SYSTEM_FONTS", "off")
        .env("FONTCONFIG_FILE", work.fonts())
        .env("XDG_DATA_HOME", start.data())
        .env("XDG_DATA_DIRS", start.system_data())
        .env("MESA_SHADER_CACHE_DIR", work.shaders())
        // The renderer: one driver, named; Rune fails when it isn't there. No layers of the machine.
        .env("VK_DRIVER_FILES", work.driver())
        .env("VK_LOADER_LAYERS_DISABLE", "~implicit~")
        .env("WGPU_BACKEND", "vulkan")
        .env("WGPU_ADAPTER_NAME", "llvmpipe")
        // The processes share the cores, not each one's threads.
        .env("LP_NUM_THREADS", "1")
        .env("RUNE_GPU_LOG", "1")
        // Read only by an app that counts what it runs. Without it, that app says that it can't write.
        .env("LLVM_PROFILE_FILE", "/dev/null");
    command
}

#[derive(Deserialize)]
struct DriverManifest {
    #[serde(rename = "ICD")]
    icd: Icd,
}

#[derive(Deserialize)]
struct Icd {
    library_path: PathBuf,
}

/// The library of the driver whose Vulkan manifest is `given`, or of the machine's llvmpipe.
fn driver_library(given: Option<&Path>) -> Result<PathBuf, String> {
    let manifest = match given {
        Some(path) => path.to_owned(),
        None => find_driver(&["/etc/vulkan/icd.d", "/usr/local/share/vulkan/icd.d", "/usr/share/vulkan/icd.d"])?,
    };
    let manifest = fs::canonicalize(&manifest).map_err(|e| format!("can't find the driver {}: {e}", shown(&manifest)))?;
    let bytes = scene::read_bounded(&manifest, MAX_MANIFEST_BYTES).map_err(|e| e.0)?;
    let parsed: DriverManifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("{} is not a Vulkan driver manifest: {e}", shown(&manifest)))?;
    let named = parsed.icd.library_path;
    // As the Vulkan loader reads it: a path from the manifest's folder, or a bare name for the system to find.
    let candidates: Vec<PathBuf> = if named.components().count() > 1 {
        vec![manifest.parent().unwrap_or(Path::new("/")).join(&named)]
    } else {
        let multiarch = format!("/usr/lib/{}-linux-gnu", std::env::consts::ARCH);
        [multiarch.as_str(), "/usr/lib64", "/usr/lib", "/usr/local/lib"].iter().map(|dir| Path::new(dir).join(&named)).collect()
    };
    candidates
        .iter()
        .find_map(|c| fs::canonicalize(c).ok())
        .ok_or_else(|| format!("can't find the library {} that the driver {} names", shown(&named), shown(&manifest)))
}

/// Mesa's manifest of llvmpipe: `lvp_icd.json`, or `lvp_icd.x86_64.json`.
fn find_driver(dirs: &[&str]) -> Result<PathBuf, String> {
    let names = ["lvp_icd.json".to_owned(), format!("lvp_icd.{}.json", std::env::consts::ARCH)];
    dirs.iter()
        .flat_map(|dir| names.iter().map(move |name| Path::new(dir).join(name)))
        .find(|path| path.is_file())
        .ok_or_else(|| "no llvmpipe, Mesa's software Vulkan driver: install it (Debian, Ubuntu: mesa-vulkan-drivers) or name its manifest with --driver".to_owned())
}

fn sha256(path: &Path) -> Result<String, String> {
    let bytes = scene::read_bounded(path, MAX_LIBRARY_BYTES).map_err(|e| e.0)?;
    Ok(Sha256::digest(&bytes).iter().fold(String::new(), |hex, b| hex + &format!("{b:02x}")))
}
