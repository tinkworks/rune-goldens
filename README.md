# rune-goldens

Draws a Rune app's scenes without a screen and compares pictures and accessibility trees with saved ones.

**Status:** nothing works yet. The command exits with 2 and says so. The plan is in [AGENTS.md](AGENTS.md).

## What it will answer

A screenshot check draws an app's scenes without a screen and compares each with a saved picture, the golden.
rune-goldens will do this for [Rune](https://github.com/anomalyco/rune) apps, and compare the accessibility tree too:

- which scenes look different, beyond a set tolerance, with a picture of the difference;
- which elements lost their name or role, apart from any change in pixels;
- the exact command that accepts a change, for the scenes named;
- which scenes a change can reach, so that only those are drawn.

It compares with what was saved: it can't say whether a design is good. Pictures are only comparable when they are drawn
with the same renderer and fonts, so it will refuse to compare across two that differ.

## Build

```bash
cargo build --release
```

## Exit codes

| Code | Means |
| --- | --- |
| 2 | No answer. Today, always, except for `--help` and `--version` |

## License

[FSL-1.1-ALv2](LICENSE-FSL.md)
