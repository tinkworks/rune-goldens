//! `compare <goldens> <actual>`: every scene of two folders, pictures and trees.
//!
//! Exit codes (also in the README): 0 everything matches, 1 something differs, 2 no answer. No answer is
//! a scene with no golden, a file that can't be read or is refused, an empty `actual` folder, an output that
//! can't be written, or two folders whose records (`renderer.json`) are missing or name another renderer or fonts:
//! then no scene is compared. It wins over 1, because a check that couldn't look at everything has not found only
//! differences.
//! A golden that has no new file is a difference (1) and names the file.
//!
//! Scenes are compared on several threads, at most `MAX_IN_WORK` at once, and the text is written afterwards in the
//! order of the scenes, so it doesn't depend on which finished first.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::picture::{self, Picture};
use crate::record;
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
            // Divided, not `s * total`: 0.29 * 100 is a little under 29, but 29 / 100 rounds to the same number as "0.29".
            || self.max_share.is_some_and(|s| f64::from(differing) / f64::from(total) > s)
    }
}

/// What was found for one file.
#[derive(Debug, PartialEq, Eq)]
enum Status {
    Match(Option<String>),
    Differs(Vec<String>),
    NoAnswer(Vec<String>),
}

pub(crate) struct Outcome {
    pub(crate) code: u8,
    pub(crate) text: String,
}

/// Whether the records of both folders say that one renderer drew them, with the same fonts. Goldens without any scene
/// need no record: nothing is compared with them, and `accept` brings the first one.
fn same_renderer(goldens: &Path, actual: &Path, no_goldens: bool) -> Result<(), String> {
    let (old, new) = match (record::read(goldens), record::read(actual)) {
        (Ok(old), Ok(new)) => (old, new),
        (Err(_), Ok(_)) if no_goldens => return Ok(()),
        (old, new) => {
            let missing: Vec<String> = [old.err().filter(|_| !no_goldens), new.err()].into_iter().flatten().collect();
            return Err(missing.join("\n  "));
        }
    };
    let differences = old.differences(&new);
    if no_goldens || differences.is_empty() {
        return Ok(());
    }
    Err(format!("the goldens and the new files were not drawn with the same renderer and fonts\n  {}", differences.join("\n  ")))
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
    // Only now, so that a run with nothing new leaves no old picture of the difference either.
    if actual_items.is_empty() {
        return no_answer(format!("no pictures or trees in \"{}\", nothing to compare", escape(&actual.display().to_string())));
    }
    if let Err(why) = same_renderer(goldens, actual, golden_items.is_empty()) {
        return no_answer(why);
    }
    let (mut matched, mut differ, mut unanswered) = (0usize, 0usize, 0usize);
    let mut text = String::new();
    let mut to_accept = BTreeSet::new();
    let items: Vec<&Item> = items.into_iter().collect();
    let statuses = in_parallel(&items, workers(), |item| match (golden_items.get(*item), actual_items.get(*item)) {
        (Some(g), Some(a)) => Some(pair(item, g, a, options)),
        (Some(_), None) => Some(Status::Differs(vec![format!("the golden has no new {}", noun(item.kind))])),
        (None, Some(_)) => Some(Status::NoAnswer(vec![format!("no golden for this new {}", noun(item.kind))])),
        (None, None) => None,
    });
    // The text is written here, in the order of the scenes, whichever finished first.
    for (item, status) in items.into_iter().zip(statuses) {
        let Some(status) = status else { continue };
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

/// The most scenes in work at once, whatever the number of cores. A picture scene in work holds at most its two files
/// of 64 MiB and two decoded pictures of 128 MiB (16777216 pixels at 16 bits a channel); the files are let go before
/// the picture of the difference, 64 MiB, and its encoding are made.
const MAX_IN_WORK: usize = 4;

fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get).min(MAX_IN_WORK)
}

/// `f` of every item, in the order of `items`, worked on by up to `workers` threads, this one among them. A thread
/// takes the next item nobody has taken, so no more than `workers` items are in work at once, and puts what it found
/// in that item's place.
pub(crate) fn in_parallel<T: Sync, R: Send + Sync>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let found: Vec<OnceLock<R>> = items.iter().map(|_| OnceLock::new()).collect();
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(i) else { return };
            // Each place is set once: no two threads take the same item.
            let _ = found[i].set(f(item));
        }
    };
    // A panic in a thread is a panic here once the others are done.
    std::thread::scope(|scope| {
        for _ in 1..workers.min(items.len()) {
            // A thread that can't be started leaves its share to the others; this one always works.
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
    found.into_iter().map(|r| r.into_inner().expect("every item was taken")).collect()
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
        Kind::Picture => pictures(item, g, a, options),
        Kind::Tree => trees(&g, &a),
    }
}

/// Two files of the same bytes, the usual case of a scene that didn't change, are read once and not compared: a
/// picture never differs from itself. The one file is still read to its end, as `decode` would, so that a broken,
/// animated or oversized file gets the same "no answer" as on the full path.
fn pictures(item: &Item, golden: Vec<u8>, actual: Vec<u8>, options: &Options) -> Status {
    if golden == actual {
        return match picture::check(&golden) {
            Ok(()) => Status::Match(None),
            Err(e) => Status::NoAnswer(vec![format!("golden {e}"), format!("new picture {e}")]),
        };
    }
    decoded_pictures(item, golden, actual, options)
}

fn decoded_pictures(item: &Item, golden: Vec<u8>, actual: Vec<u8>, options: &Options) -> Status {
    let decoded = |side: &str, bytes: &[u8]| picture::decode(bytes).map_err(|e| format!("{side} {e}"));
    let (g, a): (Picture, Picture) = match (decoded("golden", &golden), decoded("new picture", &actual)) {
        (Ok(g), Ok(a)) => (g, a),
        (g, a) => return Status::NoAnswer([g.err(), a.err()].into_iter().flatten().collect()),
    };
    // The files are not needed any more: a scene in work holds at most its two pictures and a difference.
    drop((golden, actual));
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

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use png::{BitDepth, ColorType};

    use super::*;
    use crate::picture::tests::{Rng, png_crc};

    #[test]
    fn a_share_written_as_a_decimal_allows_exactly_that_many_pixels() {
        for (total, digits) in [(10u32, 1), (100, 2), (1_000, 3), (10_000, 4)] {
            for allowed in 0..total {
                let share = format!("0.{allowed:0digits$}");
                let options = Options { tolerance: 0, max_pixels: None, max_share: Some(share.parse().unwrap()), diff_dir: None };
                assert!(!options.exceeded(allowed, total), "{allowed} of {total} at {share}");
                assert!(options.exceeded(allowed + 1, total), "{} of {total} at {share}", allowed + 1);
            }
        }
    }

    #[test]
    fn work_in_parallel_comes_back_in_order_and_each_item_once() {
        for count in [0, 1, 2, 7, 100] {
            for workers in [1, 2, 4, 8] {
                let items: Vec<usize> = (0..count).collect();
                let calls = AtomicUsize::new(0);
                let out = in_parallel(&items, workers, |i| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    i * 2
                });
                assert_eq!(out, items.iter().map(|i| i * 2).collect::<Vec<_>>(), "{count} items, {workers} workers");
                assert_eq!(calls.into_inner(), count);
            }
        }
    }

    #[test]
    fn work_in_parallel_runs_all_workers_at_once_and_never_more() {
        let workers = 4;
        // Each of the first four items waits for the other three: this ends only when four threads run together.
        let together = Barrier::new(workers);
        let (in_work, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let items: Vec<usize> = (0..50).collect();
        in_parallel(&items, workers, |&i| {
            let now = in_work.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            if i < workers {
                together.wait();
            }
            in_work.fetch_sub(1, Ordering::SeqCst);
        });
        assert_eq!(most.into_inner(), workers);
    }

    /// A PNG of a random size, color type and depth, with random pixels, and sometimes a palette and `tRNS`.
    fn random_png(rng: &mut Rng) -> Vec<u8> {
        const KINDS: [(ColorType, BitDepth, u32); 14] = [
            (ColorType::Grayscale, BitDepth::One, 1),
            (ColorType::Grayscale, BitDepth::Two, 1),
            (ColorType::Grayscale, BitDepth::Four, 1),
            (ColorType::Grayscale, BitDepth::Eight, 1),
            (ColorType::Grayscale, BitDepth::Sixteen, 1),
            (ColorType::GrayscaleAlpha, BitDepth::Eight, 2),
            (ColorType::GrayscaleAlpha, BitDepth::Sixteen, 2),
            (ColorType::Rgb, BitDepth::Eight, 3),
            (ColorType::Rgb, BitDepth::Sixteen, 3),
            (ColorType::Rgba, BitDepth::Eight, 4),
            (ColorType::Rgba, BitDepth::Sixteen, 4),
            (ColorType::Indexed, BitDepth::Two, 1),
            (ColorType::Indexed, BitDepth::Four, 1),
            (ColorType::Indexed, BitDepth::Eight, 1),
        ];
        let (color, depth, samples) = KINDS[rng.below(14) as usize];
        let (width, height) = (1 + rng.below(24), 1 + rng.below(24));
        let row = (width * samples * depth as u32).div_ceil(8);
        let data: Vec<u8> = (0..row * height).map(|_| u8::try_from(rng.below(256)).unwrap()).collect();
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if color == ColorType::Indexed {
            encoder.set_palette((0..256 * 3).map(|_| u8::try_from(rng.below(256)).unwrap()).collect::<Vec<_>>());
            if rng.below(2) == 0 {
                encoder.set_trns((0..=rng.below(255)).map(|_| u8::try_from(rng.below(256)).unwrap()).collect::<Vec<_>>());
            }
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    type Chunk = ([u8; 4], Vec<u8>);

    /// The chunks of a whole PNG, after its signature.
    fn chunks(png: &[u8]) -> Vec<Chunk> {
        let mut out = Vec::new();
        let mut at = 8;
        while at < png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            out.push((png[at + 4..at + 8].try_into().unwrap(), png[at + 8..at + 8 + len].to_vec()));
            at += 12 + len;
        }
        out
    }

    /// A PNG of these chunks, every checksum right.
    fn assemble(chunks: &[Chunk]) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        for (kind, data) in chunks {
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
            out.extend_from_slice(&body);
            out.extend_from_slice(&png_crc(&body).to_be_bytes());
        }
        out
    }

    /// Damaged copies of a whole PNG, each with the name of its damage.
    fn damaged(rng: &mut Rng, good: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        let parts = chunks(good);
        let len = u32::try_from(good.len()).unwrap();
        let mut flipped = good.to_vec();
        flipped[rng.below(len) as usize] ^= 1 << rng.below(8);
        // A changed byte of the compressed data or another chunk, whose checksum is made right again.
        let mut rewritten = parts.clone();
        let with_data: Vec<usize> = (0..parts.len()).filter(|&i| !parts[i].1.is_empty()).collect();
        let chunk = &mut rewritten[with_data[rng.below(u32::try_from(with_data.len()).unwrap()) as usize]].1;
        let at = rng.below(u32::try_from(chunk.len()).unwrap()) as usize;
        chunk[at] ^= 1 << rng.below(8);
        let mut wrong_sum = good.to_vec();
        let last = wrong_sum.len() - 1;
        wrong_sum[last - 12 - rng.below(4) as usize] ^= 1; // a byte of the checksum of the chunk before IEND
        let mut animated = parts.clone();
        animated.insert(1, (*b"acTL", [1u32.to_be_bytes(), 0u32.to_be_bytes()].concat()));
        let mut oversized = parts.clone();
        let side = if rng.below(2) == 0 { 16385 } else { 4097 };
        oversized[0].1[..8].copy_from_slice(&[side, 4097u32].map(u32::to_be_bytes).concat());
        let mut endless = parts.clone();
        endless.pop();
        let mut idat_split = parts.clone();
        if let Some(i) = idat_split.iter().position(|(kind, data)| kind == b"IDAT" && data.len() > 1) {
            let half = idat_split[i].1.len() / 2;
            let rest = idat_split[i].1.split_off(half);
            idat_split.insert(i + 1, (*b"IDAT", rest));
        }
        let mut trailing = good.to_vec();
        trailing.extend((0..=rng.below(20)).map(|_| u8::try_from(rng.below(256)).unwrap()));
        vec![
            ("whole", good.to_vec()),
            ("cut short", good[..rng.below(len) as usize].to_vec()),
            ("one bit flipped", flipped),
            ("changed with a right checksum", assemble(&rewritten)),
            ("wrong checksum", wrong_sum),
            ("animated", assemble(&animated)),
            ("oversized", assemble(&oversized)),
            ("no end", assemble(&endless)),
            ("data in two chunks", assemble(&idat_split)),
            ("bytes after the end", trailing),
        ]
    }

    #[test]
    fn equal_files_get_the_answer_of_the_full_comparison() {
        let item = Item { scene: "s".to_owned(), kind: Kind::Picture };
        let options = Options { tolerance: 0, max_pixels: None, max_share: None, diff_dir: None };
        let mut rng = Rng(0xD1FF_5EED);
        let (mut matched, mut refused, mut same_length_differs) = (0, 0, 0);
        for _ in 0..400 {
            let good = random_png(&mut rng);
            for (damage, bytes) in damaged(&mut rng, &good) {
                let short = pictures(&item, bytes.clone(), bytes.clone(), &options);
                let full = decoded_pictures(&item, bytes.clone(), bytes.clone(), &options);
                assert_eq!(short, full, "{damage}");
                // Against the whole file, a damaged one must not be taken for equal, even at the same length.
                let same_length = bytes.len() == good.len();
                let mixed = pictures(&item, good.clone(), bytes.clone(), &options);
                assert_eq!(mixed, decoded_pictures(&item, good.clone(), bytes, &options), "whole and {damage}");
                same_length_differs += usize::from(same_length && matches!(mixed, Status::Differs(_)));
                if matches!(damage, "cut short" | "wrong checksum" | "animated" | "oversized" | "no end") {
                    assert!(matches!(short, Status::NoAnswer(_)), "{damage}: {short:?}");
                }
                if damage == "whole" {
                    assert_eq!(short, Status::Match(None));
                }
                matched += usize::from(short == Status::Match(None));
                refused += usize::from(matches!(short, Status::NoAnswer(_)));
            }
        }
        // Both answers were seen often, including for files whose checksums were made right after a change.
        assert!(matched > 400 && refused > 400 * 5, "{matched} matched, {refused} refused");
        assert!(same_length_differs > 20, "{same_length_differs} differ at the same length");
    }
}
