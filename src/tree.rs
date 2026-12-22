//! Accessibility trees: a small JSON format, and a comparison by structure.
//!
//! A tree file is `<scene>.a11y.json`, at most 8 MiB:
//!
//! ```json
//! {
//!   "version": 1,
//!   "root": {
//!     "role": "window",
//!     "name": "Settings",
//!     "states": ["focused"],
//!     "key": "settings",
//!     "children": [{ "role": "button", "name": "Save", "key": "save", "states": ["disabled"] }]
//!   }
//! }
//! ```
//!
//! - `version` is 1. `root` is one node.
//! - A node has a `role` (text, not empty), and optionally a `name` (text, may be empty), `states` (a list of
//!   different texts, in any order) and `key` (text, not empty: a stable identity the app gives the element) and
//!   `children` (a list of nodes, in reading order).
//! - Nothing else is allowed. An unknown field, a wrong type, two children with one key, trailing text, or nesting
//!   deeper than about 60 levels makes the file unusable, which is exit code 2, never a pass.
//!
//! Children are matched by `key` when they have one, and otherwise by position among the siblings without a key. A
//! child in one tree and not the other is reported as missing or added; matched children are compared by role, name
//! and states; and the order of the matched children, those with a key and those without together, is the reading
//! order and must be the same: when it is not, that is reported once, at their parent. Children without a key are
//! matched by position, so moving one of them shows as a change of the children it passes, not as a move.
//!
//! A difference is reported by its path: `/window[settings]/button[save]` is the child with key `save` of the root,
//! whose key is `settings`; `/window/list#1` is the second child without a key, with role `list`. The path uses the
//! golden's roles, and the actual's for what was added.

use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tree {
    version: u32,
    root: Node,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Node {
    role: String,
    name: Option<String>,
    #[serde(default)]
    states: Vec<String>,
    key: Option<String>,
    #[serde(default)]
    children: Vec<Node>,
}

/// Parses and checks a tree file.
pub(crate) fn parse(bytes: &[u8]) -> Result<Tree, String> {
    let tree: Tree = serde_json::from_slice(bytes).map_err(|e| format!("not a tree: {e}"))?;
    if tree.version != 1 {
        return Err(format!("not a tree: version {} is not known, only 1", tree.version));
    }
    check(&tree.root, "")?;
    Ok(tree)
}

fn check(node: &Node, parent: &str) -> Result<(), String> {
    let here = format!("{parent}/{}", segment(node, None));
    if node.role.is_empty() {
        return Err(format!("not a tree: {here} has an empty role"));
    }
    if node.key.as_deref() == Some("") {
        return Err(format!("not a tree: {here} has an empty key"));
    }
    let mut seen = BTreeSet::new();
    if !node.states.iter().all(|s| seen.insert(s)) {
        return Err(format!("not a tree: {here} lists a state twice"));
    }
    let mut keys = BTreeSet::new();
    for child in &node.children {
        if let Some(key) = &child.key
            && !keys.insert(key)
        {
            return Err(format!("not a tree: {here} has two children with key \"{}\"", crate::scene::escape(key)));
        }
        check(child, &here)?;
    }
    Ok(())
}

/// `role[key]`, or `role#index` when it has no key and an index is known, or `role`.
fn segment(node: &Node, index: Option<usize>) -> String {
    let role = crate::scene::escape(&node.role);
    match (&node.key, index) {
        (Some(key), _) => format!("{role}[{}]", crate::scene::escape(key)),
        (None, Some(i)) => format!("{role}#{i}"),
        (None, None) => role,
    }
}

/// One difference: where, and what.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Difference {
    pub(crate) path: String,
    pub(crate) what: String,
}

/// The differences between a golden tree and a new one, in tree order. Empty when they match.
pub(crate) fn compare(golden: &Tree, actual: &Tree) -> Vec<Difference> {
    let mut out = Vec::new();
    node(&format!("/{}", segment(&golden.root, None)), &golden.root, &actual.root, &mut out);
    out
}

fn shown(text: Option<&String>) -> String {
    text.map_or_else(|| "(none)".to_owned(), |t| format!("\"{}\"", crate::scene::escape(t)))
}

fn node(path: &str, golden: &Node, actual: &Node, out: &mut Vec<Difference>) {
    let mut push = |what: String| out.push(Difference { path: path.to_owned(), what });
    if golden.role != actual.role {
        push(format!("role \"{}\" -> \"{}\"", crate::scene::escape(&golden.role), crate::scene::escape(&actual.role)));
    }
    if golden.name != actual.name {
        push(format!("name {} -> {}", shown(golden.name.as_ref()), shown(actual.name.as_ref())));
    }
    let (before, after): (BTreeSet<_>, BTreeSet<_>) = (golden.states.iter().collect(), actual.states.iter().collect());
    for lost in before.difference(&after) {
        push(format!("state \"{}\" lost", crate::scene::escape(lost)));
    }
    for gained in after.difference(&before) {
        push(format!("state \"{}\" gained", crate::scene::escape(gained)));
    }
    children(path, golden, actual, out);
}

/// How a child is matched: by its key, or by its position among the siblings without a key.
#[derive(Clone, Copy, Hash)]
enum Id<'a> {
    Key(&'a str),
    Position(usize),
}

impl PartialEq for Id<'_> {
    fn eq(&self, other: &Self) -> bool {
        // The tests count the comparisons, the steps of matching children.
        #[cfg(test)]
        tests::COMPARISONS.with(|c| c.set(c.get() + 1));
        match (self, other) {
            (Id::Key(a), Id::Key(b)) => a == b,
            (Id::Position(a), Id::Position(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Id<'_> {}

/// The children of a node with the way each is matched, in reading order.
fn identified(n: &Node) -> Vec<(Id<'_>, &Node)> {
    let mut position = 0;
    n.children
        .iter()
        .map(|c| {
            if let Some(key) = &c.key {
                (Id::Key(key), c)
            } else {
                position += 1;
                (Id::Position(position - 1), c)
            }
        })
        .collect()
}

fn segment_of(id: Id<'_>, child: &Node) -> String {
    segment(child, if let Id::Position(i) = id { Some(i) } else { None })
}

/// Children paired by key, or by position among those without one. Pairs are compared, the others are missing or
/// added, and the order of all the pairs, of both kinds, must be the same in both trees.
fn children(path: &str, golden: &Node, actual: &Node, out: &mut Vec<Difference>) {
    fn order<'a>(own: &[(Id<'a>, &Node)], other: &HashMap<Id<'a>, &Node>) -> Vec<Id<'a>> {
        own.iter().map(|(id, _)| *id).filter(|id| other.contains_key(id)).collect()
    }
    let (gs, as_) = (identified(golden), identified(actual));
    let in_actual: HashMap<Id<'_>, &Node> = as_.iter().copied().collect();
    let in_golden: HashMap<Id<'_>, &Node> = gs.iter().copied().collect();
    // Without a key first, then with, as the first version of this format reported them.
    for keyed in [false, true] {
        for (id, g) in gs.iter().filter(|(id, _)| matches!(id, Id::Key(_)) == keyed) {
            let here = format!("{path}/{}", segment_of(*id, g));
            match in_actual.get(id) {
                Some(a) => node(&here, g, a, out),
                None => out.push(Difference { path: here, what: "missing".to_owned() }),
            }
        }
        for (id, a) in as_.iter().filter(|(id, _)| matches!(id, Id::Key(_)) == keyed) {
            if !in_golden.contains_key(id) {
                out.push(Difference { path: format!("{path}/{}", segment_of(*id, a)), what: "added".to_owned() });
            }
        }
    }
    if order(&gs, &in_actual) != order(&as_, &in_golden) {
        out.push(Difference { path: path.to_owned(), what: "children are in another order".to_owned() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(root: &str) -> Tree {
        parse(format!(r#"{{"version":1,"root":{root}}}"#).as_bytes()).unwrap()
    }

    fn diffs(g: &str, a: &str) -> Vec<String> {
        compare(&tree(g), &tree(a)).into_iter().map(|d| format!("{}: {}", d.path, d.what)).collect()
    }

    #[test]
    fn equal_trees_have_no_difference_and_state_order_does_not_matter() {
        let a = r#"{"role":"window","states":["a","b"],"children":[{"role":"button","key":"ok","name":"OK"}]}"#;
        let b = r#"{"role":"window","states":["b","a"],"children":[{"role":"button","key":"ok","name":"OK"}]}"#;
        assert_eq!(diffs(a, b), Vec::<String>::new());
    }

    #[test]
    fn reports_a_lost_name_role_and_state_by_path() {
        let g = r#"{"role":"window","key":"w","children":[{"role":"button","key":"save","name":"Save","states":["focused"]}]}"#;
        let a = r#"{"role":"window","key":"w","children":[{"role":"link","key":"save","states":["disabled"]}]}"#;
        assert_eq!(
            diffs(g, a),
            [
                "/window[w]/button[save]: role \"button\" -> \"link\"",
                "/window[w]/button[save]: name \"Save\" -> (none)",
                "/window[w]/button[save]: state \"focused\" lost",
                "/window[w]/button[save]: state \"disabled\" gained",
            ]
        );
    }

    #[test]
    fn an_empty_name_is_not_a_missing_name() {
        assert_eq!(diffs(r#"{"role":"x","name":""}"#, r#"{"role":"x"}"#), ["/x: name \"\" -> (none)"]);
    }

    #[test]
    fn matches_children_by_key_then_by_position() {
        let g = r#"{"role":"w","children":[{"role":"a","key":"1"},{"role":"b","key":"2"},{"role":"c"},{"role":"d"}]}"#;
        let a = r#"{"role":"w","children":[{"role":"b","key":"2"},{"role":"c"},{"role":"x","key":"3"}]}"#;
        assert_eq!(diffs(g, a), ["/w/d#1: missing", "/w/a[1]: missing", "/w/x[3]: added"]);
        let g = r#"{"role":"w","children":[{"role":"a","key":"1"},{"role":"b","key":"2"}]}"#;
        let a = r#"{"role":"w","children":[{"role":"b","key":"2"},{"role":"a","key":"1"}]}"#;
        assert_eq!(diffs(g, a), ["/w: children are in another order"]);
    }

    #[test]
    fn a_keyed_and_a_keyless_child_in_another_order_is_a_difference() {
        let g = r#"{"role":"w","children":[{"role":"button","key":"ok","name":"OK"},{"role":"text","name":"Warning"}]}"#;
        let a = r#"{"role":"w","children":[{"role":"text","name":"Warning"},{"role":"button","key":"ok","name":"OK"}]}"#;
        assert_eq!(diffs(g, a), ["/w: children are in another order"]);
        assert_eq!(diffs(a, g), ["/w: children are in another order"]);
    }

    #[test]
    fn any_reordering_of_different_children_is_a_difference() {
        use crate::picture::tests::Rng;
        let mut rng = Rng(0x5EED);
        for _ in 0..200 {
            let count = 2 + rng.below(6) as usize;
            // Every child differs from the others in its role; some have a key, some not.
            let kinds: Vec<bool> = (0..count).map(|_| rng.below(2) == 0).collect();
            let child = |i: usize| {
                if kinds[i] { format!(r#"{{"role":"r{i}","key":"k{i}"}}"#) } else { format!(r#"{{"role":"r{i}"}}"#) }
            };
            let mut order: Vec<usize> = (0..count).collect();
            for i in (1..count).rev() {
                order.swap(i, rng.below(u32::try_from(i + 1).unwrap()) as usize);
            }
            let list = |o: &[usize]| o.iter().map(|&i| child(i)).collect::<Vec<_>>().join(",");
            let g = format!(r#"{{"role":"w","children":[{}]}}"#, list(&(0..count).collect::<Vec<_>>()));
            let a = format!(r#"{{"role":"w","children":[{}]}}"#, list(&order));
            let same = order.iter().copied().eq(0..count);
            assert_eq!(diffs(&g, &a).is_empty(), same, "{order:?} {kinds:?}");
            assert_eq!(diffs(&a, &g).is_empty(), same, "{order:?} {kinds:?}");
        }
    }

    thread_local! {
        /// How often two children's ids were compared on this thread.
        pub(super) static COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn many_keyed_children_compare_in_linear_time() {
        // Counted, not timed, so that a loaded machine can't fail it.
        let comparisons = |n: usize| {
            let list = (0..n).map(|i| format!(r#"{{"role":"r","key":"k{i}"}}"#)).collect::<Vec<_>>().join(",");
            let t = tree(&format!(r#"{{"role":"w","children":[{list}]}}"#));
            COMPARISONS.with(|c| c.set(0));
            assert_eq!(compare(&t, &t), Vec::new());
            COMPARISONS.with(std::cell::Cell::get)
        };
        let (small, large) = (comparisons(1_000), comparisons(10_000));
        assert!(small >= 1_000, "every child is matched: {small}");
        assert!(large <= 10 * 10_000, "{large} comparisons for 10000 children");
        assert!(large <= 11 * small, "10 times the children, {small} -> {large} comparisons");
    }

    #[test]
    fn escapes_names_in_paths_and_texts() {
        assert_eq!(
            diffs(r#"{"role":"x","name":"a"}"#, "{\"role\":\"x\",\"name\":\"\\u202e\\n\"}"),
            ["/x: name \"a\" -> \"\\u{202e}\\u{a}\""]
        );
    }

    #[test]
    fn refuses_what_is_not_a_tree() {
        for bad in [
            "",
            "[]",
            r#"{"version":2,"root":{"role":"x"}}"#,
            r#"{"version":1}"#,
            r#"{"version":1,"root":{"role":"x","color":"red"}}"#,
            r#"{"version":1,"root":{"role":""}}"#,
            r#"{"version":1,"root":{"role":"x","key":""}}"#,
            r#"{"version":1,"root":{"role":"x","name":3}}"#,
            r#"{"version":1,"root":{"role":"x","states":["a","a"]}}"#,
            r#"{"version":1,"root":{"role":"x","children":[{"role":"a","key":"k"},{"role":"b","key":"k"}]}}"#,
            r#"{"version":1,"root":{"role":"x"}} trailing"#,
            r#"{"version":1,"version":1,"root":{"role":"x"}}"#,
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn refuses_a_tree_nested_too_deep_instead_of_overflowing() {
        let depth = 5000;
        let text = format!(r#"{{"version":1,"root":{}{}}}"#, r#"{"role":"x","children":["#.repeat(depth), "]}".repeat(depth));
        assert!(parse(text.as_bytes()).is_err());
    }
}
