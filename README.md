# rune-goldens

Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

**Status:** `draw`, `compare` and `accept` work, and `draw` can leave out the scenes a change doesn't reach. The plan is in
[AGENTS.md](AGENTS.md).

## What it answers

A screenshot check draws an app's scenes without a screen and compares each with a saved picture, the golden.
rune-goldens does this for [Rune](https://github.com/anomalyco/rune) apps:

- which scenes look different, beyond a set tolerance, with a picture of the difference;
- which elements lost their name or role, apart from any change in pixels;
- the exact command that accepts a change, for the scenes named;
- which scenes a change can reach, so that only those are drawn.

It compares with what was saved: it can't say whether a design is good. Pictures are only comparable when they are drawn
with the same renderer and fonts, so `compare` refuses two folders whose records of them differ.

## Use

A scene is a name of `A-Z a-z 0-9 _ -` (at most 100 characters). Its picture is `<scene>.png` and its accessibility
tree is `<scene>.a11y.json`. Folders are read flat and hold at most 10,000 scenes. Other files are ignored; a file
that looks like a scene file but has a bad name or an ending in capitals (`home.PNG`), is a link or is not a regular
file is an error, not skipped.

```bash
rune-goldens draw --manifest app/Cargo.toml --out new/
rune-goldens compare goldens/ new/ --tolerance 2 --max-diff-share 0.001 --diff-dir diffs/
rune-goldens accept --goldens goldens/ --actual new/ home settings
```

### `draw --out <dir> (--app <program> | --manifest <Cargo.toml>) [<scene>...]`

Draws the scenes named, or all of them, each in a process of its own and several at a time. Linux only: it needs
llvmpipe, Mesa's software Vulkan driver (Debian and Ubuntu: `mesa-vulkan-drivers`).

The app is its own capture program: any Rune app with scenes (`AppSpec::scenes`), built with Rune's feature `tooling`,
which debug builds with Rune's default features have. It is asked for its scenes once (`--list-scenes --json`), then
started once for each (`--scene S --settle --snap ... --tree ...`).

| Option | Meaning |
| --- | --- |
| `--app PROGRAM` | The app, already built. |
| `--manifest FILE` | The app's `Cargo.toml`. It is built once, with `cargo build --locked` and the toolchain of its folder. |
| `--bin NAME` | With `--manifest`: the program to build, when the package has several. |
| `--out DIR` | The folder to make. It must be missing or empty, so that an old picture is never taken for a new one. |
| `--driver FILE` | The Vulkan manifest of llvmpipe. By default `lvp_icd.json` or `lvp_icd.<arch>.json` in the `vulkan/icd.d` folder of `/etc`, `/usr/local/share` or `/usr/share`. |
| `--jobs N` | How many scenes are drawn at once. By default as many as the machine has cores. |
| `--map FILE` | Also saves what each scene reaches: [Only the scenes a change reaches](#only-the-scenes-a-change-reaches). |
| `--reach FILE --goldens DIR` | Draws only the scenes that a change since that map reaches. |
| `--timeout S` | The most seconds one start of the app may take (1 to 3600, default 60). Then it is stopped. |

It is all or nothing: when a scene fails, takes too long, or gives a picture or tree that `compare` would refuse, the
exit code is 2, each such scene is named and `DIR` is as it was.

What makes two drawings comparable:

- **Renderer.** Only llvmpipe can be loaded, from the library whose hash is recorded. Each process must say that it drew
  with it, and all with the same one; a GPU is never used.
- **Fonts.** Only those in the app: Rune's own and those the app brings. System fonts are off, and an app that turns
  them on again finds none: fontconfig gets a configuration that names no folder. A character that no font of the app
  has is drawn as a box.
- **Environment.** The app gets none of the caller's environment variables, `TZ=UTC` and `LC_ALL=C.UTF-8`. Each start
  of it gets empty home, temp and data folders of its own, so what it saves there while drawing one scene can't change
  another; only the shaders Mesa compiled are shared. It keeps the current folder. The clock is not fixed: a scene
  that shows the time of day differs from run to run unless the app gives it a time.

The accessibility tree is Rune's, with the role, name, states and key of each element. A key that several siblings
share tells none of them apart, so they go without it.

Beside the scenes is `renderer.json`, the record of what drew them:

```json
{
  "version": 1,
  "renderer": {
    "name": "llvmpipe (LLVM 20.1.2, 256 bits)",
    "library_sha256": "bd9a708b927aff0b327725af4816c54c53107017e443c72de26e65c310ec67ca"
  },
  "fonts": { "system": false }
}
```

`version` is 1. `renderer.name` is what the driver calls itself: its LLVM and the width of the vectors it uses on this
processor. `renderer.library_sha256` is the SHA-256 of the driver's library, which changes with the version of Mesa.
`fonts.system` says whether the machine's fonts could be read, which is always `false`. The fonts themselves are not
listed: they are part of the app, so a change of them is a difference to look at. `compare` and `accept` read this file
in both folders: keep it with the goldens.

### Only the scenes a change reaches

On main, save beside the goldens what each scene reached. On a change, draw with that map:

```bash
rune-goldens draw --manifest app/Cargo.toml --out goldens/ --map map.json                       # on main
rune-goldens draw --manifest app/Cargo.toml --out new/ --reach map.json --goldens goldens/      # on a change
rune-goldens compare goldens/ new/
```

`new/` holds every scene: those the change reaches are drawn, the others are copied from the goldens, and each scene
that is drawn is listed with the reason. So `compare` gives the answer it gives after drawing all of them.

A scene is not drawn when all of this is as it was for the map:

- **Its code.** `--map` and `--reach` build the app with a counter in every function (stable rustc's `-Cprofile-generate`),
  in cargo's folder for the target, so a normal build is not disturbed. The map holds a hash of the compiled code of
  each function the scene ran, with the constants in it: texts, numbers, the bytes of `include_bytes!`. A changed
  constant, macro or dependency shows there; a comment doesn't. A `static` counts for each function that refers to it.
- **The files it looked at**, seen with `strace`: what they hold, and also whether a file it didn't find is still
  missing. System libraries are among them. Not `/proc`, `/sys` and `/dev`.
- **The rest:** the version of rune-goldens, the compiler, the renderer and its library, and the C libraries that build
  scripts link.
- **Its golden**, byte for byte what was drawn for the map. So a golden that was drawn elsewhere, or accepted within a
  tolerance, doesn't answer, and its scene is drawn.

What it can't tell, it draws. Good to know:

- When nothing changed, one scene is still drawn: only that tells the renderer's name on this machine, which `compare`
  needs. When it isn't the map's, all are drawn.
- Code that walks over a section the linker gathers (`__start_X` to `__stop_X`, as the crate `linkme` does) counts as
  changed when any entry in it changes. The order in which crates are linked is not seen.
- A new or removed scene changes the app's list of scenes, which every scene reads: all are drawn.
- A message of a panic holds its file and line. When lines are added to a file, the functions below them that can panic
  count as changed. An app at another path counts as changed too, so use one path on main and on a change.
- What the app gets from the network, or from the time of day, is not seen.
- `--map` needs `strace` 6.6 or later. Both options need `--manifest`, rustc 1.100 or 1.101 (the profile's format changes with
  LLVM), and no link-time optimization in the `dev` profile. When the app sets `target.*.rustflags` in cargo's configuration,
  give all flags in `RUSTFLAGS`.

### `compare <goldens> <actual>`

Every scene in either folder is compared. A line is printed for each file that differs, and a count at the end.

| Option | Meaning |
| --- | --- |
| `--tolerance N` | A color channel, alpha too, may differ by up to N (0 to 255, default 0) and still be equal. |
| `--max-diff-pixels N` | A picture fails when more than N pixels differ. |
| `--max-diff-share F` | A picture fails when more than the share F (0 to 1) of its pixels differ. |
| `--diff-dir DIR` | Writes `<scene>.diff.png` for each picture with a differing pixel: those pixels red, the rest light gray. The folder is made if missing, and may not be one of the two compared. Before comparing, a `<scene>.diff.png` left by an earlier run is removed for every scene in either folder, also when `actual` turns out to be empty, so one that is still there is from this run. When either folder can't be listed or holds a file refused for its name, for being a link or for not being a regular file (exit 2), nothing is removed. |

With neither limit given, no pixel may differ. With both, both must hold. `compare X X`, or two names for one folder (a
link), is exit 2: a folder always matches itself.

Both folders need the record `draw` writes, `renderer.json`. When the renderer's name, the hash of its library or
`fonts.system` differ, or a folder has no record or one that can't be read, that is **no answer** (exit 2): what differs
is named and no scene is compared. Only a goldens folder without a scene needs no record yet.

Decisions about pictures:

- **Size.** Pictures of different size differ. They are never scaled, cropped or padded, and no picture of the
  difference is written. A picture over 16384 pixels on a side or 16777216 pixels in all is refused (exit 2), judged from
  its header before any pixel is decoded, as is a file over 64 MiB.
- **Color type and depth.** All are read as red, green, blue and alpha at 16 bits: palettes and `tRNS` are expanded, gray
  is repeated into the three colors, a missing alpha is opaque, and an 8-bit value `v` is `v * 257`. So an 8-bit and a
  16-bit picture of one image are equal, and a 16-bit picture differs from an 8-bit one by what the extra bits hold.
  The tolerance is in 8-bit steps. Color profiles and gamma are not read. An animated PNG is refused.
- **Alpha** is a channel like the others, not blended. Two fully transparent pixels are equal whatever their colors.

Decisions about scenes:

- A scene with a new file and no golden is **no answer** (exit 2). `accept` makes the first golden.
- A golden with no new file is a **difference** (exit 1) that names the file.
- A `<scene>.png` in one folder and a `<scene>.a11y.json` in the other are two different files: each one with no
  partner is one of the two cases above.
- An `actual` folder with no pictures or trees is **no answer**, so a capture step that drew nothing can't pass.

### Accessibility trees

`<scene>.a11y.json`, at most 8 MiB:

```json
{
  "version": 1,
  "root": {
    "role": "window",
    "name": "Settings",
    "states": ["focused"],
    "key": "settings",
    "children": [{ "role": "button", "name": "Save", "key": "save", "states": ["disabled"] }]
  }
}
```

A node has a `role` (text, not empty) and optionally a `name` (text; an empty name is not a missing one), `states` (a
list of different texts, in any order), a `key` (text, not empty: a stable identity from the app) and `children` (nodes,
in reading order). `version` is 1. Nothing else is allowed: an unknown field, a wrong type, two children with one key,
trailing text, or nesting deeper than about 60 levels is exit 2.

Children are matched by `key`, or by position among the siblings without a key. The order of the matched children,
with a key and without together, is the reading order a screen reader follows, and a different order is a difference,
reported at the parent. A child without a key that moves is seen as a change of the children it passes. Each difference is reported with the
path of its node, such as `/window[settings]/button[save]: name "Save" -> (none)`: a changed role, a changed or lost
name, a state lost or gained, a child missing or added, children in another order, or a changed key of the root (a
child with another key is another child: one missing, one added). Names are printed
escaped (control and text-direction characters as `\u{..}`), and at most 50 differences of one file are listed.

### `accept --goldens <dir> --actual <dir> <scene>...`

Copies the new picture and tree of each scene named over its golden. Of the other files it reads only the two records,
`renderer.json`. A name that is not a scene name, a scene with neither file in `actual`, or a new file that
`compare` would refuse (a link, too large, not a readable picture or tree) is exit 2 and nothing is changed. The goldens
folder must exist. Each file is written to a temporary file next to its target and renamed over it. Several files are
not one atomic step: if a write fails, the files already renamed are listed.

Goldens are never a mix of two renderers. The new files need a record. When the goldens have the same one, it stays. When
theirs differs or is missing, every golden must be replaced at once, and the new record is copied with them; if one would
stay as it was, that is exit 2 and nothing is changed. So the first `accept` into an empty folder brings the record, and
after an update of Mesa all scenes are accepted together. While the goldens are being replaced they have no record, so
`compare` refuses them if that was interrupted.

## Exit codes

| Code | Means |
| --- | --- |
| 0 | `draw`: every scene is drawn. `compare`: everything matches. `accept`: done. |
| 1 | `compare`: something differs, or a golden has no new file. |
| 2 | No answer, nothing done or not all: a scene with no golden, an empty `actual` folder, a missing folder, folders drawn with another renderer or fonts, a missing or broken `renderer.json`, a file that is unreadable, too large, a link or badly named, a broken tree, a folder for differences that is one of the two compared, an unknown scene in `accept` or `draw`, an app that can't be built or has no scenes, a map that can't be read, no `strace` for `--map`, a scene that can't be drawn, no llvmpipe, an `--out` that isn't empty, or a command line that is wrong. 2 wins over 1. |

## Speed

Scenes are compared on up to 4 threads, fewer on a machine with fewer cores, and the output is written in the order of
the scenes whichever finishes first. A scene in work holds at most its two files (64 MiB each), two decoded pictures of
16777216 pixels at 16 bits a channel (128 MiB each), and a picture of the difference (64 MiB) with its encoding; the
files are let go before the difference is made. So the cap of 4 also caps the memory for pictures. A tree scene holds
its two files (8 MiB each), their trees and all their differences, each with its path, of which only 50 are printed.

A picture whose two files are the same bytes, the usual case of a scene that didn't change, is read once and not
compared. It is still read to its end, so a broken, cut-off, animated or oversized file is no answer (exit 2), as it
would be if the two files differed.

`scripts/bench.sh [SCENES] [WIDTH] [HEIGHT] [CHANGED]` makes pictures, CHANGED of them different in a few pixels (half by
default) and the others the same bytes in both folders, and times the release build of `compare` with `--diff-dir`. On
2026-12-22, on an Intel Xeon @ 2.20GHz with 4 cores, Linux 6.1, rustc 1.100.1:

| Command | Time, three runs |
| --- | --- |
| `scripts/bench.sh 1 1920 1080` (1 scene, equal) | 13 to 25 ms |
| `scripts/bench.sh 10 1920 1080` (10 scenes, 5 differ) | 272 to 307 ms |
| `scripts/bench.sh 20 1920 1080` (20 scenes, 10 differ) | 411 to 478 ms |
| `scripts/bench.sh 20 1920 1080 0` (20 scenes, none differ) | 59 to 95 ms |

The time is decoding the PNG files, and encoding the picture of each difference.

`scripts/draw-fixture.sh` draws the scenes of a small Rune app (`tests/fixture-app`) and checks that two runs, and
one that can't see the machine's fonts, give the same files. On 2026-12-25, on an Intel Xeon @ 2.10GHz with 4 cores,
Linux 6.18, rustc 1.100.1, drawing the three it had then took 1406 ms with the app built. About a second of it is llvmpipe compiling
shaders: it keeps them for the run, so a later scene takes about a third of a second.

`scripts/reach-fixture.sh` makes eleven checks on that app, most after one change to it, and checks that `compare` says the same after
`draw --reach` as after drawing every scene, and that only the scenes named for the change were drawn. On 2026-12-28, on
an Intel Xeon @ 2.60GHz with 4 cores, Linux 6.18, rustc 1.101.0, drawing its five scenes with `--map` took 9.7 s with Rune
built, most of it building the app and reading its code, and the map was 8.9 MB.

## Build

```bash
cargo build --release
```

## License

[FSL-1.1-ALv2](LICENSE-FSL.md)
