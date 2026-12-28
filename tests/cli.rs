//! Runs the built binary the way CI does.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh, empty folder under the target's temporary folder.
fn dir(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli").join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// The record `draw` writes beside the pictures.
const RECORD: &str =
    r#"{"version":1,"renderer":{"name":"llvmpipe (LLVM 20.1.2, 256 bits)","library_sha256":"ab"},"fonts":{"system":false}}"#;

/// A fresh folder with nothing but a record.
fn drawn(name: &str) -> PathBuf {
    let path = dir(name);
    put(&path, "renderer.json", RECORD.as_bytes());
    path
}

fn run(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rune-goldens")).args(args.iter().map(AsRef::as_ref)).output().expect("run rune-goldens")
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("exit code")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn png_bytes(width: u32, height: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(depth);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(data).unwrap();
    writer.finish().unwrap();
    out
}

/// A `width` x `height` picture of one color.
fn flat(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let data: Vec<u8> = (0..width * height).flat_map(|_| rgba).collect();
    png_bytes(width, height, png::ColorType::Rgba, png::BitDepth::Eight, &data)
}

fn put(folder: &Path, file: &str, bytes: &[u8]) {
    fs::write(folder.join(file), bytes).unwrap();
}

fn tree(name: &str) -> String {
    format!(r#"{{"version":1,"root":{{"role":"window","children":[{{"role":"button","key":"ok","name":{name}}}]}}}}"#)
}

#[test]
fn prints_its_version() {
    let out = run(&[&"--version"]);
    assert!(out.status.success());
    assert_eq!(stdout(&out).trim(), concat!("rune-goldens ", env!("CARGO_PKG_VERSION")));
}

#[test]
fn doing_nothing_is_not_a_pass() {
    assert_eq!(code(&run(&[])), 2);
    assert_eq!(code(&run(&[&"compare"])), 2);
    assert_eq!(code(&run(&[&"accept", &"--goldens", &"x", &"--actual", &"y"])), 2);
}

#[test]
fn equal_pictures_match() {
    let (g, a) = (drawn("equal_g"), drawn("equal_a"));
    put(&g, "home.png", &flat(8, 8, [1, 2, 3, 255]));
    put(&a, "home.png", &flat(8, 8, [1, 2, 3, 255]));
    let out = run(&[&"compare", &g, &a]);
    assert_eq!(code(&out), 0, "{}", stdout(&out));
    assert!(stdout(&out).contains("1 files: 1 match, 0 differ, 0 with no answer"));
}

#[test]
fn a_difference_fails_names_the_scene_and_writes_a_picture_of_it() {
    let (g, a, out_dir) = (drawn("diff_g"), drawn("diff_a"), dir("diff_out").join("pics"));
    put(&g, "home.png", &flat(4, 4, [10, 10, 10, 255]));
    put(&a, "home.png", &flat(4, 4, [10, 10, 40, 255]));
    put(&g, "same.png", &flat(4, 4, [0, 0, 0, 255]));
    put(&a, "same.png", &flat(4, 4, [0, 0, 0, 255]));
    let out = run(&[&"compare", &g, &a, &"--diff-dir", &out_dir]);
    assert_eq!(code(&out), 1);
    let text = stdout(&out);
    assert!(text.contains("home.png: 16 of 16 pixels differ"), "{text}");
    assert!(text.contains("accept --goldens"), "{text}");
    assert!(!text.contains("same.png"), "{text}");
    let image = png::Decoder::new(std::io::Cursor::new(fs::read(out_dir.join("home.diff.png")).unwrap()));
    let mut reader = image.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf).unwrap();
    assert_eq!(&buf[..4], &[255, 0, 0, 255]);
    assert!(!out_dir.join("same.diff.png").exists());
}

#[test]
fn tolerance_and_limits_let_small_differences_pass() {
    let (g, a) = (drawn("tol_g"), drawn("tol_a"));
    put(&g, "s.png", &flat(10, 10, [10, 10, 10, 255]));
    let mut data: Vec<u8> = (0..100).flat_map(|_| [10, 10, 10, 255]).collect();
    data[0] = 14;
    data[4] = 14;
    put(&a, "s.png", &png_bytes(10, 10, png::ColorType::Rgba, png::BitDepth::Eight, &data));
    assert_eq!(code(&run(&[&"compare", &g, &a])), 1);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--tolerance", &"4"])), 0);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--tolerance", &"3"])), 1);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-pixels", &"2"])), 0);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-pixels", &"1"])), 1);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-share", &"0.02"])), 0);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-share", &"0.019"])), 1);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-share", &"2"])), 2);
}

#[test]
fn a_share_that_is_exactly_the_limit_passes() {
    let (g, a) = (drawn("share_g"), drawn("share_a"));
    let picture = |differing: usize| {
        let data: Vec<u8> = (0..100).flat_map(|i| if i < differing { [200, 10, 10, 255] } else { [10, 10, 10, 255] }).collect();
        png_bytes(10, 10, png::ColorType::Rgba, png::BitDepth::Eight, &data)
    };
    put(&g, "s.png", &picture(0));
    // 0.29 * 100 is 28.999999999999996 in floating point.
    put(&a, "s.png", &picture(29));
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-share", &"0.29"])), 0);
    put(&a, "s.png", &picture(30));
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--max-diff-share", &"0.29"])), 1);
}

#[test]
fn pictures_of_different_size_differ_and_are_not_scaled() {
    let (g, a) = (drawn("size_g"), drawn("size_a"));
    put(&g, "s.png", &flat(4, 4, [0, 0, 0, 255]));
    put(&a, "s.png", &flat(4, 5, [0, 0, 0, 255]));
    let out = run(&[&"compare", &g, &a, &"--max-diff-share", &"1"]);
    assert_eq!(code(&out), 1);
    assert!(stdout(&out).contains("size 4 x 4 -> 4 x 5"), "{}", stdout(&out));
}

#[test]
fn a_missing_golden_is_no_answer_and_a_golden_without_a_new_picture_fails() {
    let (g, a) = (drawn("miss_g"), drawn("miss_a"));
    put(&g, "old.png", &flat(2, 2, [0; 4]));
    put(&g, "both.png", &flat(2, 2, [0; 4]));
    put(&a, "both.png", &flat(2, 2, [0; 4]));
    let out = run(&[&"compare", &g, &a]);
    assert_eq!(code(&out), 1);
    assert!(stdout(&out).contains("old.png: the golden has no new picture"), "{}", stdout(&out));
    put(&a, "new.png", &flat(2, 2, [0; 4]));
    let out = run(&[&"compare", &g, &a]);
    assert_eq!(code(&out), 2, "no answer wins over a difference");
    assert!(stdout(&out).contains("new.png: no golden"), "{}", stdout(&out));
}

#[test]
fn no_pictures_or_a_missing_folder_is_no_answer() {
    let (g, a) = (drawn("none_g"), drawn("none_a"));
    put(&g, "old.png", &flat(2, 2, [0; 4]));
    fs::write(a.join("readme.txt"), "not a picture").unwrap();
    assert_eq!(code(&run(&[&"compare", &g, &a])), 2);
    assert_eq!(code(&run(&[&"compare", &g, &g.join("nope")])), 2);
    assert_eq!(code(&run(&[&"compare", &g.join("nope"), &a])), 2);
}

#[test]
fn hostile_pictures_are_refused() {
    let (g, a) = (drawn("bad_g"), drawn("bad_a"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", b"not a png at all");
    assert_eq!(code(&run(&[&"compare", &g, &a])), 2);
    // Claims 60000 x 60000 and holds nothing.
    let mut bytes = png_bytes(1, 1, png::ColorType::Rgba, png::BitDepth::Eight, &[0; 4]);
    bytes[16..20].copy_from_slice(&60000u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&60000u32.to_be_bytes());
    put(&a, "s.png", &bytes);
    let out = run(&[&"compare", &g, &a]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    // Refused for its size, before anything is decoded: the decoder would name the header's checksum, now wrong.
    assert!(stdout(&out).contains("claims 60000 x 60000 pixels"), "{}", stdout(&out));
    // A truncated picture.
    let whole = flat(8, 8, [1; 4]);
    put(&a, "s.png", &whole[..whole.len() - 20]);
    assert_eq!(code(&run(&[&"compare", &g, &a])), 2);
}

#[test]
fn unsafe_names_and_links_are_refused() {
    let (g, a) = (drawn("link_g"), drawn("link_a"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "a b.png", &flat(2, 2, [0; 4]));
    assert_eq!(code(&run(&[&"compare", &g, &a])), 2);
    fs::remove_file(a.join("a b.png")).unwrap();
    let outside = dir("link_outside");
    put(&outside, "secret.png", &flat(2, 2, [0; 4]));
    fs::remove_file(a.join("s.png")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.png"), a.join("s.png")).unwrap();
        let out = run(&[&"compare", &g, &a]);
        assert_eq!(code(&out), 2);
        assert!(stdout(&out).contains("link"), "{}", stdout(&out));
        let out = run(&[&"accept", &"--goldens", &g, &"--actual", &a, &"s"]);
        assert_eq!(code(&out), 2);
    }
}

#[test]
fn an_ending_in_capitals_is_refused_not_skipped() {
    let (g, a) = (drawn("capital_g"), drawn("capital_a"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [0; 4]));
    for name in ["t.PNG", "t.Png", "t.A11Y.JSON", "t.a11y.Json"] {
        for folder in [&g, &a] {
            put(folder, name, b"anything");
            let out = run(&[&"compare", &g, &a]);
            assert_eq!(code(&out), 2, "{name}: {}", stdout(&out));
            assert!(stdout(&out).contains(&format!("\"{name}\"")), "{name}: {}", stdout(&out));
            fs::remove_file(folder.join(name)).unwrap();
        }
    }
    put(&a, "NOTES.JSON", b"another file, ignored");
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0);
}

#[test]
fn the_folder_for_differences_may_not_be_a_folder_compared() {
    let (g, a) = (drawn("same_g"), drawn("same_a"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [9; 4]));
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--diff-dir", &g])), 2);
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--diff-dir", &a])), 2);
    assert_eq!(names(&g), ["renderer.json", "s.png"]);
}

#[test]
fn trees_are_compared_by_structure_and_reported_by_path() {
    let (g, a) = (drawn("tree_g"), drawn("tree_a"));
    put(&g, "s.a11y.json", tree(r#""Save""#).as_bytes());
    put(&a, "s.a11y.json", tree(r#""Save""#).as_bytes());
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0);
    put(&a, "s.a11y.json", tree("null").as_bytes());
    let out = run(&[&"compare", &g, &a]);
    assert_eq!(code(&out), 1);
    assert!(stdout(&out).contains("/window/button[ok]: name \"Save\" -> (none)"), "{}", stdout(&out));
    // A hostile name is shown escaped.
    put(&a, "s.a11y.json", tree(r#""\u001b[2J\u202e""#).as_bytes());
    let text = stdout(&run(&[&"compare", &g, &a]));
    assert!(!text.contains('\u{1b}') && !text.contains('\u{202e}'), "{text:?}");
    assert!(text.contains("\\u{1b}"), "{text}");
}

#[test]
fn broken_trees_and_unknown_fields_are_no_answer() {
    let (g, a) = (drawn("badtree_g"), drawn("badtree_a"));
    put(&g, "s.a11y.json", tree(r#""x""#).as_bytes());
    for bad in ["{", "", r#"{"version":1,"root":{"role":"w","shade":"red"}}"#, r#"{"version":9,"root":{"role":"w"}}"#] {
        put(&a, "s.a11y.json", bad.as_bytes());
        assert_eq!(code(&run(&[&"compare", &g, &a])), 2, "{bad}");
    }
}

#[test]
fn accept_rewrites_exactly_the_scenes_named() {
    let (g, a) = (drawn("acc_g"), drawn("acc_a"));
    for scene in ["one", "two", "three"] {
        put(&g, &format!("{scene}.png"), &flat(2, 2, [0; 4]));
        put(&a, &format!("{scene}.png"), &flat(2, 2, [200; 4]));
    }
    put(&g, "two.a11y.json", tree(r#""old""#).as_bytes());
    put(&a, "two.a11y.json", tree(r#""new""#).as_bytes());
    let before = fs::read(g.join("three.png")).unwrap();
    let out = run(&[&"accept", &"--goldens", &g, &"--actual", &a, &"one", &"two"]);
    assert_eq!(code(&out), 0, "{}", stdout(&out));
    assert_eq!(fs::read(g.join("one.png")).unwrap(), fs::read(a.join("one.png")).unwrap());
    assert_eq!(fs::read(g.join("two.png")).unwrap(), fs::read(a.join("two.png")).unwrap());
    assert_eq!(fs::read(g.join("two.a11y.json")).unwrap(), fs::read(a.join("two.a11y.json")).unwrap());
    assert_eq!(fs::read(g.join("three.png")).unwrap(), before);
    assert!(stdout(&out).contains("3 files accepted"));
    assert_eq!(names(&g), ["one.png", "renderer.json", "three.png", "two.a11y.json", "two.png"], "no temporary file is left");
}

#[test]
fn accept_with_an_unknown_name_changes_nothing() {
    let (g, a) = (drawn("unk_g"), drawn("unk_a"));
    put(&g, "one.png", &flat(2, 2, [0; 4]));
    put(&a, "one.png", &flat(2, 2, [200; 4]));
    let before = fs::read(g.join("one.png")).unwrap();
    for names in [&["one", "ghost"][..], &["one", "../x"], &["one", "a b"], &["one", ""]] {
        let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"accept", &"--goldens", &g, &"--actual", &a];
        args.extend(names.iter().map(|n| n as &dyn AsRef<std::ffi::OsStr>));
        let out = run(&args);
        assert_eq!(code(&out), 2, "{names:?}");
        assert_eq!(fs::read(g.join("one.png")).unwrap(), before, "{names:?}");
    }
    // A broken new file is not made a golden, and a missing goldens folder is not made.
    put(&a, "bad.png", b"junk");
    assert_eq!(code(&run(&[&"accept", &"--goldens", &g, &"--actual", &a, &"bad"])), 2);
    assert!(!g.join("bad.png").exists());
    assert_eq!(code(&run(&[&"accept", &"--goldens", &g.join("nope"), &"--actual", &a, &"one"])), 2);
}

#[test]
fn accept_can_make_a_first_golden() {
    let (g, a) = (dir("first_g"), drawn("first_a"));
    put(&a, "new.png", &flat(2, 2, [5; 4]));
    assert_eq!(code(&run(&[&"compare", &g, &a])), 2);
    assert_eq!(code(&run(&[&"accept", &"--goldens", &g, &"--actual", &a, &"new"])), 0);
    assert_eq!(names(&g), ["new.png", "renderer.json"], "the record comes with the first golden");
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0);
}

/// A seeded generator, enough for properties.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 % u64::from(n)).unwrap()
    }

    fn picture(&mut self) -> Vec<u8> {
        let (width, height) = (1 + self.below(12), 1 + self.below(12));
        let data: Vec<u8> = (0..width * height * 4).map(|_| u8::try_from(self.below(256)).unwrap()).collect();
        png_bytes(width, height, png::ColorType::Rgba, png::BitDepth::Eight, &data)
    }
}

#[test]
fn a_folder_compared_with_a_copy_never_differs() {
    let mut rng = Rng(7);
    let (g, a) = (drawn("self_g"), drawn("self_a"));
    for round in 0..10 {
        let bytes = rng.picture();
        put(&g, &format!("s{round}.png"), &bytes);
        put(&a, &format!("s{round}.png"), &bytes);
    }
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0);
}

#[test]
fn comparing_either_way_round_gives_the_same_answer() {
    let mut rng = Rng(99);
    let (g, a) = (drawn("sym_g"), drawn("sym_a"));
    for round in 0..25 {
        put(&g, "s.png", &rng.picture());
        // Same size half of the time, so that both the size path and the pixel path run.
        let bytes = if round % 2 == 0 { flat(2, 2, [1, 2, 3, 4]) } else { rng.picture() };
        put(&a, "s.png", &bytes);
        let tolerance = rng.below(256).to_string();
        let forward = run(&[&"compare", &g, &a, &"--tolerance", &tolerance]);
        let backward = run(&[&"compare", &a, &g, &"--tolerance", &tolerance]);
        assert_eq!(code(&forward), code(&backward), "round {round}");
    }
}

#[test]
fn accepting_then_comparing_passes() {
    let mut rng = Rng(2024);
    for round in 0..15 {
        let (g, a) = (drawn(&format!("prop_g{round}")), drawn(&format!("prop_a{round}")));
        let scenes = 1 + rng.below(3);
        for scene in 0..scenes {
            put(&g, &format!("s{scene}.png"), &rng.picture());
            put(&a, &format!("s{scene}.png"), &rng.picture());
        }
        let names: Vec<String> = (0..scenes).map(|s| format!("s{s}")).collect();
        let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"accept", &"--goldens", &g, &"--actual", &a];
        args.extend(names.iter().map(|n| n as &dyn AsRef<std::ffi::OsStr>));
        assert_eq!(code(&run(&args)), 0);
        assert_eq!(code(&run(&[&"compare", &g, &a])), 0, "round {round}");
    }
}

#[test]
fn a_folder_compared_with_itself_or_a_link_to_it_is_refused() {
    let g = drawn("selfsame_g");
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    let out = run(&[&"compare", &g, &g]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    assert!(stdout(&out).contains("one folder"), "{}", stdout(&out));
    let link = dir("selfsame_link").join("l");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&g, &link).unwrap();
    assert_eq!(code(&run(&[&"compare", &g, &link])), 2);
}

#[test]
fn a_stale_picture_of_the_difference_is_removed_whatever_happens_to_the_scene() {
    let (g, a, out_dir) = (drawn("stale_g"), drawn("stale_a"), dir("stale_out"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&g, "gone.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [9; 4]));
    put(&a, "gone.png", &flat(2, 2, [9; 4]));
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--diff-dir", &out_dir])), 1);
    assert!(out_dir.join("s.diff.png").exists() && out_dir.join("gone.diff.png").exists());
    // Now the size differs, and the other scene has no new picture.
    put(&a, "s.png", &flat(3, 3, [9; 4]));
    fs::remove_file(a.join("gone.png")).unwrap();
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--diff-dir", &out_dir])), 1);
    assert!(!out_dir.join("s.diff.png").exists() && !out_dir.join("gone.diff.png").exists());
}

#[test]
fn a_stale_picture_of_the_difference_is_removed_when_there_are_no_new_files() {
    let (g, a, out_dir) = (drawn("stale_empty_g"), drawn("stale_empty_a"), dir("stale_empty_out"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [9; 4]));
    assert_eq!(code(&run(&[&"compare", &g, &a, &"--diff-dir", &out_dir])), 1);
    assert!(out_dir.join("s.diff.png").exists());
    put(&out_dir, "other.diff.png", b"of no scene here");
    fs::remove_file(a.join("s.png")).unwrap();
    let out = run(&[&"compare", &g, &a, &"--diff-dir", &out_dir]);
    assert_eq!(code(&out), 2);
    assert!(stdout(&out).contains("nothing to compare"), "{}", stdout(&out));
    assert!(!out_dir.join("s.diff.png").exists());
    assert!(out_dir.join("other.diff.png").exists(), "only the scenes of the two folders are cleaned");
}

#[test]
fn the_accept_command_is_printed_with_the_end_of_options_marker() {
    let (g, a) = (drawn("marker_g"), drawn("marker_a"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [9; 4]));
    let text = stdout(&run(&[&"compare", &g, &a]));
    assert!(text.contains(" -- s\n"), "{text}");
}

#[test]
fn trees_with_children_in_another_order_differ() {
    let (g, a) = (drawn("order_g"), drawn("order_a"));
    let tree = |kids: &str| format!(r#"{{"version":1,"root":{{"role":"w","children":[{kids}]}}}}"#);
    let ok = r#"{"role":"button","key":"ok","name":"OK"}"#;
    let warning = r#"{"role":"text","name":"Warning"}"#;
    put(&g, "s.a11y.json", tree(&format!("{ok},{warning}")).as_bytes());
    put(&a, "s.a11y.json", tree(&format!("{warning},{ok}")).as_bytes());
    let out = run(&[&"compare", &g, &a]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(stdout(&out).contains("/w: children are in another order"), "{}", stdout(&out));
}

#[test]
fn the_same_damaged_file_on_both_sides_is_no_answer() {
    let whole = flat(8, 8, [1, 2, 3, 255]);
    let mut wrong_sum = whole.clone();
    let at = wrong_sum.len() - 13; // the checksum of the chunk before IEND
    wrong_sum[at] ^= 1;
    for (name, bytes) in [("cut", &whole[..whole.len() - 20]), ("sum", &wrong_sum[..])] {
        let (g, a) = (drawn(&format!("damaged_g_{name}")), drawn(&format!("damaged_a_{name}")));
        put(&g, "s.png", bytes);
        put(&a, "s.png", bytes);
        let out = run(&[&"compare", &g, &a]);
        assert_eq!(code(&out), 2, "{name}: {}", stdout(&out));
        assert!(stdout(&out).contains("golden not a readable PNG"), "{name}: {}", stdout(&out));
    }
}

#[test]
fn many_scenes_are_reported_in_order_every_time() {
    let (g, a) = (drawn("many_g"), drawn("many_a"));
    let broken = &flat(3, 3, [5; 4])[..40];
    for i in 0..40 {
        let scene = format!("s{i:02}");
        match i % 5 {
            0 => {
                put(&g, &format!("{scene}.png"), &flat(4, 4, [1, 2, 3, 255]));
                put(&a, &format!("{scene}.png"), &flat(4, 4, [1, 2, 3, 255]));
            }
            1 => {
                put(&g, &format!("{scene}.png"), &flat(4, 4, [1, 2, 3, 255]));
                put(&a, &format!("{scene}.png"), &flat(4, 4, [9, 2, 3, 255]));
            }
            2 => {
                put(&g, &format!("{scene}.png"), broken);
                put(&a, &format!("{scene}.png"), broken);
            }
            3 => {
                put(&g, &format!("{scene}.a11y.json"), tree(r#""Save""#).as_bytes());
                put(&a, &format!("{scene}.a11y.json"), tree(r#""Store""#).as_bytes());
            }
            _ => put(&a, &format!("{scene}.png"), &flat(2, 2, [0; 4])),
        }
    }
    let first = run(&[&"compare", &g, &a]);
    assert_eq!(code(&first), 2);
    let text = stdout(&first);
    // The first line of each file that differs or has no answer names it.
    let named: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("differs").or_else(|| l.strip_prefix("no answer")))
        .filter_map(|rest| rest.trim_start().split_once(": ").map(|(file, _)| file))
        .collect();
    let mut sorted = named.clone();
    sorted.sort_unstable();
    assert_eq!(named, sorted, "{text}");
    assert_eq!(named.len(), 32, "{text}");
    assert!(text.ends_with("40 files: 8 match, 16 differ, 16 with no answer\n"), "{text}");
    for _ in 0..5 {
        let again = run(&[&"compare", &g, &a]);
        assert_eq!((code(&again), stdout(&again)), (2, text.clone()));
    }
}

/// `draw` writes two files for a scene, so the limit is one of scenes: what it draws, `compare` takes.
#[test]
fn a_folder_may_hold_both_files_of_10000_scenes() {
    let (goldens, actual) = (drawn("limit_goldens"), drawn("limit_actual"));
    for i in 0..10_000 {
        put(&goldens, &format!("{i}.png"), b"");
        put(&goldens, &format!("{i}.a11y.json"), b"");
    }
    for folder in [&goldens, &actual] {
        put(folder, "0.png", &flat(4, 4, [1, 2, 3, 255]));
    }
    let ran = run(&[&"compare", &goldens, &actual]);
    assert_eq!(code(&ran), 1, "all but one have no new file: {}", stdout(&ran).lines().last().unwrap_or_default());
    put(&goldens, "more.png", b"");
    let ran = run(&[&"compare", &goldens, &actual]);
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("holds more than 10000 scenes"), "{}", stdout(&ran));
    fs::remove_dir_all(&goldens).unwrap();
}

#[test]
fn folders_drawn_with_another_renderer_or_fonts_are_not_compared() {
    let (g, a) = (drawn("record_g"), drawn("record_a"));
    // The pictures are equal: only the records differ.
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [0; 4]));
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0);
    for (from, to, named) in [
        ("LLVM 20.1.2", "LLVM 21.0.0", "renderer \"llvmpipe (LLVM 20.1.2, 256 bits)\" -> \"llvmpipe (LLVM 21.0.0, 256 bits)\""),
        ("\"ab\"", "\"cd\"", "SHA-256 of the driver's library \"ab\" -> \"cd\""),
        ("false", "true", "system fonts false -> true"),
    ] {
        put(&a, "renderer.json", RECORD.replace(from, to).as_bytes());
        let out = run(&[&"compare", &g, &a]);
        assert_eq!(code(&out), 2, "{named}: {}", stdout(&out));
        assert!(stdout(&out).contains(named), "{named}: {}", stdout(&out));
        assert!(!stdout(&out).contains("1 match"), "{}", stdout(&out));
    }
}

#[test]
fn a_folder_without_a_readable_record_is_no_answer() {
    let (g, a) = (drawn("norecord_g"), drawn("norecord_a"));
    put(&g, "s.png", &flat(2, 2, [0; 4]));
    put(&a, "s.png", &flat(2, 2, [0; 4]));
    for folder in [&g, &a] {
        let shown = folder.display().to_string();
        fs::remove_file(folder.join("renderer.json")).unwrap();
        let out = run(&[&"compare", &g, &a]);
        assert_eq!(code(&out), 2, "{}", stdout(&out));
        assert!(stdout(&out).contains(&format!("\"{shown}\" has no renderer.json")), "{}", stdout(&out));
        put(folder, "renderer.json", b"{}");
        let out = run(&[&"compare", &g, &a]);
        assert_eq!(code(&out), 2, "{}", stdout(&out));
        assert!(stdout(&out).contains("is not a record"), "{}", stdout(&out));
        put(folder, "renderer.json", RECORD.as_bytes());
    }
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0);
}

#[test]
fn accept_never_mixes_goldens_of_two_renderers() {
    let (g, a) = (drawn("mix_g"), drawn("mix_a"));
    let newer = RECORD.replace("LLVM 20.1.2", "LLVM 21.0.0");
    for scene in ["one.png", "two.png"] {
        put(&g, scene, &flat(2, 2, [0; 4]));
        put(&a, scene, &flat(2, 2, [200; 4]));
    }
    put(&a, "renderer.json", newer.as_bytes());
    let accept = |scenes: &[&str]| {
        let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"accept", &"--goldens", &g, &"--actual", &a];
        args.extend(scenes.iter().map(|n| n as &dyn AsRef<std::ffi::OsStr>));
        run(&args)
    };
    // Another record, then none: both leave "two" behind.
    for old in [Some(RECORD), None] {
        match old {
            Some(record) => put(&g, "renderer.json", record.as_bytes()),
            None => fs::remove_file(g.join("renderer.json")).unwrap(),
        }
        let out = accept(&["one"]);
        assert_eq!(code(&out), 2, "{}", stdout(&out));
        assert!(stdout(&out).contains("the first is two.png"), "{}", stdout(&out));
        assert_eq!(fs::read(g.join("one.png")).unwrap(), flat(2, 2, [0; 4]), "nothing is accepted");
        assert_eq!(fs::read(g.join("renderer.json")).ok().as_deref(), old.map(str::as_bytes));
    }
    put(&g, "renderer.json", RECORD.as_bytes());
    let out = accept(&["one", "two"]);
    assert_eq!(code(&out), 0, "{}", stdout(&out));
    assert_eq!(code(&run(&[&"compare", &g, &a])), 0, "every golden is replaced, and the record with them");
    // New files that don't say what drew them are never made goldens.
    fs::remove_file(a.join("renderer.json")).unwrap();
    assert_eq!(code(&accept(&["one", "two"])), 2);
}

/// Stands in for a Rune app: a shell script that answers as Rune does. `draw_line` runs when it is asked for a scene,
/// with $scene, $snap and $tree set; $data is a folder with a picture and a tree to copy.
#[cfg(unix)]
fn fake_app(folder: &Path, scenes: &str, draw_line: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    put(folder, "picture", &flat(4, 4, [1, 2, 3, 255]));
    put(
        folder,
        "tree",
        br#"{"t":0,"accessibility":{"role":"window","bounds":[0,0,4,4],"children":[{"role":"button","key":"ok","name":"OK"}]}}"#,
    );
    put(folder, "libfake.so", b"a library");
    put(folder, "driver.json", br#"{"file_format_version":"1.0.1","ICD":{"library_path":"./libfake.so","api_version":"1.4.0"}}"#);
    let script = format!(
        r#"#!/bin/sh
data='{}'
echo "$*" >>"$data/log"
if [ "$1" = --list-scenes ]; then echo '{scenes}'; exit 0; fi
scene=$2 snap=$5 tree=$7
gpu() {{ echo 'rune: GPU "llvmpipe (LLVM 20.1.2, 256 bits)" (wgpu; Vulkan, Cpu): WGPU_ADAPTER_NAME' >&2; }}
good() {{ gpu; cp "$data/picture" "$snap"; cp "$data/tree" "$tree"; }}
{draw_line}
"#,
        folder.display()
    );
    let path = folder.join("app");
    put(folder, "app", script.as_bytes());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
fn draw(folder: &Path, out: &Path, more: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rune-goldens"));
    command.arg("draw").arg("--app").arg(folder.join("app")).arg("--driver").arg(folder.join("driver.json"));
    command.arg("--out").arg(out).args(more).env("LEAKED", "1").output().expect("run rune-goldens")
}

/// The names in a folder, sorted, hidden ones too.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[cfg(unix)]
#[test]
fn draw_writes_each_scene_its_tree_and_the_record() {
    let (app, out) = (dir("draw_app"), dir("draw_out").join("new/pics"));
    fake_app(&app, r#"["home","settings"]"#, "good");
    let ran = draw(&app, &out, &[]);
    assert_eq!(code(&ran), 0, "{}", stdout(&ran));
    assert!(stdout(&ran).starts_with("2 scenes drawn"), "{}", stdout(&ran));
    assert_eq!(names(&out), ["home.a11y.json", "home.png", "renderer.json", "settings.a11y.json", "settings.png"]);
    assert_eq!(names(out.parent().unwrap()), ["pics"], "nothing is left beside it");
    let record: serde_json::Value = serde_json::from_slice(&fs::read(out.join("renderer.json")).unwrap()).unwrap();
    let want = serde_json::json!({
        "version": 1,
        "renderer": {
            "name": "llvmpipe (LLVM 20.1.2, 256 bits)",
            // printf 'a library' | sha256sum
            "library_sha256": "31f109ab38348582abdc9e1c9942f74505c719e98c6d0ab6fbcfdccfd8c9935b",
        },
        "fonts": { "system": false },
    });
    assert_eq!(record, want);
    // The program is asked for its scenes once, and started once for each.
    let log = fs::read_to_string(app.join("log")).unwrap();
    assert_eq!(log.lines().filter(|l| l.starts_with("--list-scenes")).count(), 1, "{log}");
    assert_eq!(log.lines().count(), 3, "{log}");
    // `compare` and `accept` take what was drawn.
    let goldens = dir("draw_goldens");
    assert_eq!(code(&run(&[&"accept", &"--goldens", &goldens, &"--actual", &out, &"home", &"settings"])), 0);
    assert_eq!(code(&run(&[&"compare", &goldens, &out])), 0);
}

#[cfg(unix)]
#[test]
fn draw_gives_the_app_only_its_own_environment() {
    let (app, out) = (dir("env_app"), dir("env_out").join("o"));
    fake_app(
        &app,
        r#"["home"]"#,
        r#"env | sort >"$data/env"; ls -A "$XDG_DATA_DIRS" >"$data/fonts"; cp "$VK_DRIVER_FILES" "$data/used"; cp "$FONTCONFIG_FILE" "$data/conf"; good"#,
    );
    let ran = draw(&app, &out, &[]);
    assert_eq!(code(&ran), 0, "{}", stdout(&ran));
    let env = fs::read_to_string(app.join("env")).unwrap();
    for want in ["RUNE_SYSTEM_FONTS=off", "WGPU_ADAPTER_NAME=llvmpipe", "WGPU_BACKEND=vulkan", "TZ=UTC", "LC_ALL=C.UTF-8"] {
        assert!(env.lines().any(|l| l == want), "{want} is not in:\n{env}");
    }
    assert!(!env.contains("LEAKED"), "{env}");
    assert_eq!(fs::read(app.join("fonts")).unwrap(), b"", "the folder fonts are looked for in is empty");
    let conf = fs::read_to_string(app.join("conf")).unwrap();
    assert!(conf.contains("<fontconfig></fontconfig>"), "fontconfig is given no folder: {conf}");
    let used: serde_json::Value = serde_json::from_slice(&fs::read(app.join("used")).unwrap()).unwrap();
    let library = fs::canonicalize(app.join("libfake.so")).unwrap();
    assert_eq!(used["ICD"]["library_path"], library.to_str().unwrap(), "the library that was hashed is the one loaded");
}

/// What one start of the app writes, no other start may find: a picture would depend on which scene came first.
#[cfg(unix)]
#[test]
fn draw_starts_the_app_with_nothing_an_earlier_start_wrote() {
    let (app, root) = (dir("apart_app"), dir("apart_out"));
    fake_app(&app, r#"["a","b","c"]"#, "good");
    // Runs for `--list-scenes` too.
    let check = r#"#!/bin/sh
for folder in "$HOME" "$TMPDIR" "$XDG_DATA_HOME" "$XDG_DATA_DIRS"; do
  if [ -n "$(ls -A "$folder")" ]; then echo "found something in $folder" >&2; exit 1; fi
done
for folder in "$HOME" "$TMPDIR" "$XDG_DATA_HOME" "$XDG_DATA_DIRS"; do echo 1 >"$folder/saved"; done
"#;
    let script = fs::read_to_string(app.join("app")).unwrap().replacen("#!/bin/sh\n", check, 1);
    fs::write(app.join("app"), script).unwrap();
    for jobs in ["1", "3"] {
        let ran = draw(&app, &root.join(jobs), &["--jobs", jobs]);
        assert_eq!(code(&ran), 0, "{}", stdout(&ran));
    }
}

#[cfg(unix)]
#[test]
fn draw_can_be_given_scenes() {
    let (app, root) = (dir("some_app"), dir("some_out"));
    fake_app(&app, r#"["a","b","c"]"#, "good");
    assert_eq!(code(&draw(&app, &root.join("o"), &["b"])), 0);
    assert_eq!(names(&root.join("o")), ["b.a11y.json", "b.png", "renderer.json"]);
    let ran = draw(&app, &root.join("p"), &["b", "nope"]);
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("unknown scene \"nope\""), "{}", stdout(&ran));
    assert_eq!(names(&root), ["o"]);
}

#[cfg(unix)]
#[test]
fn one_scene_that_fails_leaves_nothing() {
    let cases = [
        ("exit", "echo 'boom' >&2; exit 3", "boom"),
        ("silent", r#"cp "$data/picture" "$snap"; cp "$data/tree" "$tree""#, "didn't say which renderer"),
        ("gpu", r#"echo 'rune: GPU "GeForce" (wgpu; Vulkan, DiscreteGpu): x' >&2; cp "$data/picture" "$snap""#, "other than llvmpipe"),
        ("nothing", "gpu", "can't read"),
        ("cut", r#"good; head -c 40 "$data/picture" >"$snap""#, "not a readable PNG"),
        ("tree", r#"good; echo '{}' >"$tree""#, "no accessibility tree"),
        ("hang", "exec sleep 30", "didn't end within 1 seconds"),
        ("quiet", "exec sleep 30 >/dev/null 2>&1", "didn't end within 1 seconds"),
    ];
    for (name, line, why) in cases {
        let (app, root) = (dir(&format!("fail_{name}_app")), dir(&format!("fail_{name}_out")));
        fake_app(&app, r#"["bad","fine"]"#, &format!("if [ $scene = fine ]; then good; exit 0; fi\n{line}"));
        // The default time for a scene is long; a second is enough for these, and ends the two that hang.
        let ran = draw(&app, &root.join("o"), if why.contains("didn't end") { &["--timeout", "1"] } else { &[] });
        assert_eq!(code(&ran), 2, "{name}");
        let text = stdout(&ran);
        assert!(text.contains("scene bad: ") && text.contains(why), "{name}: {text}");
        assert!(!text.contains("scene fine"), "{name}: {text}");
        assert_eq!(names(&root), [""; 0], "{name}");
    }
}

#[cfg(unix)]
#[test]
fn scenes_drawn_by_two_renderers_are_refused() {
    let (app, root) = (dir("two_app"), dir("two_out"));
    let other =
        r#"if [ $scene = a ]; then gpu() { echo 'rune: GPU "llvmpipe (LLVM 19.0.0, 256 bits)" (wgpu; Vulkan, Cpu): x' >&2; }; fi; good"#;
    fake_app(&app, r#"["a","b"]"#, other);
    let ran = draw(&app, &root.join("o"), &[]);
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("not all drawn with one renderer"), "{}", stdout(&ran));
}

#[cfg(unix)]
#[test]
fn draw_never_mixes_with_an_earlier_run() {
    let (app, out) = (dir("again_app"), dir("again_out"));
    fake_app(&app, r#"["home"]"#, "good");
    assert_eq!(code(&draw(&app, &out, &[])), 0, "an empty folder is fine");
    put(&out, "old.png", b"old");
    let ran = draw(&app, &out, &[]);
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("not empty"), "{}", stdout(&ran));
    assert_eq!(fs::read(out.join("old.png")).unwrap(), b"old");
}

#[cfg(unix)]
#[test]
fn draw_without_scenes_a_driver_or_an_app_is_no_answer() {
    let (app, root) = (dir("none_app"), dir("none_app_out"));
    fake_app(&app, "[]", "good");
    let ran = draw(&app, &root.join("o"), &[]);
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("no scenes"), "{}", stdout(&ran));
    fake_app(&app, r#"["home"]"#, "good");
    fs::remove_file(app.join("libfake.so")).unwrap();
    let ran = draw(&app, &root.join("o"), &[]);
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("can't find the library"), "{}", stdout(&ran));
    assert_eq!(code(&run(&[&"draw", &"--out", &root.join("o")])), 2, "neither --app nor --manifest");
    assert_eq!(code(&run(&[&"draw", &"--out", &root.join("o"), &"--app", &"x", &"--manifest", &"y"])), 2);
    assert_eq!(names(&root), [""; 0]);
}

#[test]
fn a_map_needs_an_app_to_build_and_goldens_to_answer() {
    let root = dir("reach_args");
    let (out, map) = (root.join("o"), root.join("map.json"));
    let args: [&[&dyn AsRef<std::ffi::OsStr>]; 6] = [
        &[&"--app", &"x", &"--map", &map],
        &[&"--app", &"x", &"--reach", &map, &"--goldens", &root],
        &[&"--manifest", &"x", &"--reach", &map],
        &[&"--manifest", &"x", &"--goldens", &root],
        &[&"--manifest", &"x", &"--map", &map, &"--reach", &map, &"--goldens", &root],
        // A map of some scenes would say that the others are new.
        &[&"--manifest", &"x", &"--map", &map, &"home"],
    ];
    for more in args {
        let mut all: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![&"draw", &"--out", &out];
        all.extend(more);
        assert_eq!(code(&run(&all)), 2);
    }
    assert_eq!(names(&root), [""; 0]);
}

/// Before the app is built: the manifest here doesn't exist, and nothing says so.
#[cfg(unix)]
#[test]
fn a_map_that_cant_be_read_is_no_answer() {
    let (app, root) = (dir("reach_map_app"), dir("reach_map"));
    fake_app(&app, r#"["home"]"#, "good");
    let map = root.join("map.json");
    let draw = || {
        let (driver, out) = (app.join("driver.json"), root.join("o"));
        run(&[&"draw", &"--manifest", &"none", &"--driver", &driver, &"--out", &out, &"--reach", &map, &"--goldens", &root])
    };
    let ran = draw();
    assert_eq!(code(&ran), 2);
    assert!(stdout(&ran).contains("map.json"), "{}", stdout(&ran));
    for bad in ["", "{}", r#"{"version":2}"#] {
        fs::write(&map, bad).unwrap();
        let ran = draw();
        assert_eq!(code(&ran), 2);
        assert!(stdout(&ran).contains("is not a map this version can read"), "{}", stdout(&ran));
    }
    assert_eq!(names(&root), ["map.json"]);
}
