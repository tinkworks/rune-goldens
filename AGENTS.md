# rune-goldens

Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

## Rules

- Work on a branch and open a pull request. Never push to `main`.
- A check answers in under a second. Work grows with the change or the named target, never with the
  size of the repository.
- Never report success for work that didn't happen: no match, no input or an unreadable file is an
  error with its own exit code.
- A new dependency needs a reason: `default-features = false`, only the features used, one version
  of every crate (`deny.toml`).
- No `unsafe`.
- Unit tests live in the module. `tests/cli.rs` runs the built binary. Tests write only under
  `CARGO_TARGET_TMPDIR`.
- A number in the README names the machine, the date and the command that reproduces it.

## Validate

```bash
cargo fmt --check && cargo lint && cargo t
```

The `props` modules hold property tests ([tear](https://github.com/anomalyco/tear)) with a fixed seed. Search further with
`PBT_SEED=<n> PBT_MAX_RUNS=50000 cargo test props`; a bug they find gets a named regression test.

CI also runs `cargo deny`, repo-rules (`repo-rules.toml`), lock-rules, `cargo shear`, actionlint, zizmor,
shellcheck and typos. `ci` is the one check to require. `ci/tools.txt` and `ci/tools.sha256` pin repo-rules and
lock-rules, released binaries that `scripts/pinned-binary.sh` downloads and checks; they are copied from the
template, so a bump is made there and copied out, never here.

## Main is red

The run summary lists the merges it covers. Run the failed test alone at a commit in that range
until you find the one that broke it, then fix forward:

```bash
gh workflow run ci.yml -f job=rust -f ref=<full sha> -f test='test(=name)'
```

## Map

- `src/main.rs`: the command line. It must never exit with 0 without having done something.
- `src/scene.rs`: scene names, listing a folder and reading a file within bounds, escaping output, atomic writes.
- `src/picture.rs`: PNG decoding within limits and the pixel comparison. `src/tree.rs`: the tree format and its comparison.
- `src/compare.rs`, `src/accept.rs`: the two commands. Exit codes are in the README, in one table.
- `scripts/bench.sh`: times `compare` on made pictures; the README's numbers come from it.
- `tests/cli.rs`: runs the built binary.
- `mek/pull-request.js`: what [mek](https://github.com/tinkworks/mek) checks on a pull request, beside `ci.yml`.

## Next

From tinkworks/mek#464, in this order. Steps 1 to 3 are done: `compare` (pictures and trees) and `accept`, on files.

4. Draw: run an app's capture program once and spread its scenes over processes, with a pinned software renderer and
   fixed fonts. Record both beside the goldens.
5. Draw only the scenes a change reaches, from a map recorded on main. Check it against a full run.
6. Measure on mek's app, then `goldens()` in mek, then releases.
