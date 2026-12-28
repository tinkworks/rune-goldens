//! A small Rune app with five scenes. Its text asks for what only the machine's fonts have, a family by name and
//! characters that Rune's own fonts lack, so that a drawing that reads a system font looks different. The scene `system` turns those fonts on itself, which wins over
//! `RUNE_SYSTEM_FONTS=off`.

mod pages;

use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, col, el, text};

#[derive(Default)]
enum Page {
    #[default]
    Switch,
    Badge,
    Notice,
}

#[derive(Default)]
struct State {
    on: bool,
    page: Page,
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    match s.page {
        Page::Switch => switch(s),
        Page::Badge => pages::badge(cx),
        Page::Notice => pages::notice(cx),
    }
}

fn switch(s: &State) -> El {
    let t = tok::theme(true);
    let label = text(if s.on { "Lights on" } else { "Lights off" }).font(type_::TITLE).color(t.text);
    let system = text("\u{65E5}\u{672C} \u{1F600} \u{05D0}").font(type_::TITLE).color(t.text);
    let knob = el().key("knob").size(18.0, 18.0).radius(9.0).fill(t.knob).absolute(if s.on { 18.0 } else { 2.0 }, 2.0);
    let switch = el()
        .key("switch")
        .role("switch")
        .label("Lights")
        .checked(s.on)
        .focusable(true)
        .size(38.0, 22.0)
        .radius(11.0)
        .fill(if s.on { tok::accent(0, true) } else { t.control_off })
        .on_press(|s: &mut State| s.on = !s.on)
        .child(knob);
    col().w_full().h_full().center().gap(16.0).fill(t.bg).child(label).child(system).child(switch)
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[
            ("off", |s| s.on = false),
            ("on", |s| s.on = true),
            ("badge", |s| s.page = Page::Badge),
            ("notice", |s| s.page = Page::Notice),
            ("system", |_| rune::text::set_system_fonts(true)),
        ],
        families: ("DejaVu Serif, Inter", "DejaVu Sans Mono"),
        ..AppSpec::new("Fixture", (320.0, 200.0), State::default, view)
    });
}
