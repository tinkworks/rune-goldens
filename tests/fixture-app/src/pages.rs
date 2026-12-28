//! Pages that one scene each shows, for scripts/reach-fixture.sh: it changes one at a time and checks which scenes are
//! drawn. Each has a function of its own, so that the scenes that don't show it never run it.

use rune::tok::{self, type_};
use rune::{Cx, El, col, el, text};

use crate::State;

/// `badge` runs nothing of this name, only a function that holds its value.
const BADGE_SIZE: f32 = 40.0;

/// A text that is part of the program.
#[inline(never)]
pub(crate) fn badge(_: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let label = text(include_str!("../assets/badge.txt").trim()).font(type_::TITLE).color(t.text);
    let mark = el().size(BADGE_SIZE, 22.0).radius(4.0).fill(tok::accent(0, true));
    col().w_full().h_full().center().gap(16.0).fill(t.bg).child(label).child(mark)
}

/// A text that is read from a file while the app runs.
#[inline(never)]
pub(crate) fn notice(_: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let words = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/notice.txt")).unwrap_or_default();
    col().w_full().h_full().center().fill(t.bg).child(text(words.trim()).font(type_::TITLE).color(t.text))
}
