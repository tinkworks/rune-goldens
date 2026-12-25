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
//! matched by position, so moving one of them shows as a change of the children it passes, not as a move. The two roots
//! are always matched, so a changed key of the root is reported as such.
//!
//! A difference is reported by its path: `/window[settings]/button[save]` is the child with key `save` of the root,
//! whose key is `settings`; `/window/list#1` is the second child without a key, with role `list`. The path uses the
//! golden's roles, and the actual's for what was added.

use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
#[serde(deny_unknown_fields)]
pub(crate) struct Tree {
    version: u32,
    root: Node,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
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
    // Only at the root: children are matched by their keys, or both have none.
    if golden.key != actual.key {
        push(format!("key {} -> {}", shown(golden.key.as_ref()), shown(actual.key.as_ref())));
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
    fn a_changed_or_lost_key_of_the_root_is_a_difference() {
        assert_eq!(diffs(r#"{"role":"w","key":"a"}"#, r#"{"role":"w","key":"b"}"#), ["/w[a]: key \"a\" -> \"b\""]);
        assert_eq!(diffs(r#"{"role":"w","key":"a"}"#, r#"{"role":"w"}"#), ["/w[a]: key \"a\" -> (none)"]);
        assert_eq!(diffs(r#"{"role":"w"}"#, r#"{"role":"w","key":"b"}"#), ["/w: key (none) -> \"b\""]);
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

/// Properties over made trees and bytes. The seed is fixed, so every run makes the same ones; `PBT_SEED` and
/// `PBT_MAX_RUNS` search further, and a failure prints the smallest input and a `PBT_REPLAY` line for it.
#[cfg(test)]
mod props {
    use serde_json::{Map, Value, json};
    use tear_pbt::prelude::*;

    use super::*;
    use crate::scene::escape;

    const SEED: u64 = 0x5EED;
    const RUNS: usize = 300;
    /// Failures are printed, not saved: tests leave nothing in the repository.
    const NOT_SAVED: &str = "none";

    /// Any text, or one of a few short ones, so that siblings and generations often share it.
    fn text(min: usize) -> Gen<String> {
        let few = gens::constant_from(["a", "b", "a[b]", "a#0", "/"].map(str::to_owned));
        gens::one_of([few, gens::string().min_len(min).max_len(6)])
    }

    fn node_with(children: Gen<Vec<Node>>) -> Gen<Node> {
        let states = gens::unique_vec(text(0), 0..=3);
        gens::tuple((text(1), gens::option(text(0)), states, gens::option(text(1)), children)).map(
            |(role, name, states, key, mut children)| {
                // Two children may not share a key: the later one goes without.
                let mut keys = BTreeSet::new();
                for child in &mut children {
                    child.key = child.key.take().filter(|k| keys.insert(k.clone()));
                }
                Node { role, name, states, key, children }
            },
        )
    }

    /// Valid trees, up to five levels deep.
    fn trees() -> Gen<Tree> {
        let leaf = node_with(gens::constant(()).map(|()| Vec::new()));
        let below = gens::recursive_with_depth(leaf, 3, |child| node_with(gens::vec(child, 1..=4)));
        node_with(gens::vec(below, 0..=5)).map(|root| Tree { version: 1, root })
    }

    fn print_node(n: &Node) -> Value {
        let mut out = Map::new();
        out.insert("role".to_owned(), json!(n.role));
        if let Some(name) = &n.name {
            out.insert("name".to_owned(), json!(name));
        }
        if !n.states.is_empty() {
            out.insert("states".to_owned(), json!(n.states));
        }
        if let Some(key) = &n.key {
            out.insert("key".to_owned(), json!(key));
        }
        if !n.children.is_empty() {
            out.insert("children".to_owned(), n.children.iter().map(print_node).collect());
        }
        Value::Object(out)
    }

    fn print(t: &Tree) -> String {
        json!({ "version": t.version, "root": print_node(&t.root) }).to_string()
    }

    /// The places of all nodes, each as the child to take at every level, in reading order.
    fn places(n: &Node) -> Vec<Vec<usize>> {
        let mut out = vec![Vec::new()];
        for (i, child) in n.children.iter().enumerate() {
            out.extend(places(child).into_iter().map(|below| [vec![i], below].concat()));
        }
        out
    }

    fn at<'a>(root: &'a Node, place: &[usize]) -> &'a Node {
        place.iter().fold(root, |n, &i| &n.children[i])
    }

    fn at_mut<'a>(root: &'a mut Node, place: &[usize]) -> &'a mut Node {
        place.iter().fold(root, |n, &i| &mut n.children[i])
    }

    /// The path the format's description gives a place: `role[key]`, or `role#n` for the nth child without a key.
    fn path(root: &Node, place: &[usize]) -> String {
        let named = |n: &Node, bare: String| n.key.as_ref().map_or(bare, |k| format!("{}[{}]", escape(&n.role), escape(k)));
        let mut out = format!("/{}", named(root, escape(&root.role)));
        for depth in 0..place.len() {
            let (parent, i) = (at(root, &place[..depth]), place[depth]);
            let nth = parent.children[..i].iter().filter(|c| c.key.is_none()).count();
            let child = &parent.children[i];
            out += &format!("/{}", named(child, format!("{}#{nth}", escape(&child.role))));
        }
        out
    }

    fn difference(path: String, what: impl Into<String>) -> Difference {
        Difference { path, what: what.into() }
    }

    /// One of the places that `wanted` accepts; a tree without one is not a case.
    fn pick(root: &Node, pick: usize, wanted: impl Fn(&[usize]) -> bool) -> Vec<usize> {
        let mut found = places(root);
        found.retain(|p| wanted(p));
        assume!(!found.is_empty());
        found.swap_remove(pick % found.len())
    }

    fn picks() -> Gen<usize> {
        gens::usize_range(0..=999)
    }

    #[test]
    fn a_tree_equals_itself_and_parses_back_from_its_print() {
        property(trees(), |cx, t: Tree| {
            let printed = print(&t);
            let back = parse(printed.as_bytes());
            prop_assert_eq!(back.as_ref(), Ok(&t), "{printed}");
            prop_assert_eq!(compare(&t, &t), Vec::new());
            let count = places(&t.root).len();
            cx.collect(if count > 5 { "over 5 nodes" } else { "small" });
        })
        .cover("over 5 nodes", 20.0)
        .seed(SEED)
        .runs(RUNS)
        .failure_dir(NOT_SAVED)
        .check();
    }

    #[test]
    fn a_changed_role_is_reported_once_at_its_path() {
        property((trees(), picks(), text(1)), |_cx, (golden, n, role): (Tree, usize, String)| {
            let place = pick(&golden.root, n, |_| true);
            let mut actual = golden.clone();
            let old = std::mem::replace(&mut at_mut(&mut actual.root, &place).role, role.clone());
            assume!(old != role);
            let what = format!("role \"{}\" -> \"{}\"", escape(&old), escape(&role));
            prop_assert_eq!(compare(&golden, &actual), [difference(path(&golden.root, &place), what)]);
        })
        .seed(SEED)
        .runs(RUNS)
        .failure_dir(NOT_SAVED)
        .check();
    }

    #[test]
    fn a_changed_or_lost_name_is_reported_once_at_its_path() {
        property((trees(), picks(), gens::option(text(0))), |cx, (golden, n, name): (Tree, usize, Option<String>)| {
            let place = pick(&golden.root, n, |_| true);
            let mut actual = golden.clone();
            let old = std::mem::replace(&mut at_mut(&mut actual.root, &place).name, name.clone());
            assume!(old != name);
            cx.collect(if name.is_none() { "lost" } else { "changed" });
            let quoted = |t: Option<String>| t.map_or("(none)".to_owned(), |t| format!("\"{}\"", escape(&t)));
            let what = format!("name {} -> {}", quoted(old), quoted(name));
            prop_assert_eq!(compare(&golden, &actual), [difference(path(&golden.root, &place), what)]);
        })
        .cover("lost", 5.0)
        .seed(SEED)
        .runs(RUNS)
        .failure_dir(NOT_SAVED)
        .check();
    }

    #[test]
    fn a_state_lost_or_gained_is_reported_once_at_its_path_and_their_order_is_not() {
        property((trees(), picks(), text(0)), |_cx, (golden, n, state): (Tree, usize, String)| {
            let place = pick(&golden.root, n, |p| !at(&golden.root, p).states.contains(&state));
            let mut more = golden.clone();
            at_mut(&mut more.root, &place).states.push(state.clone());
            let here = path(&golden.root, &place);
            let quoted = escape(&state);
            prop_assert_eq!(compare(&golden, &more), [difference(here.clone(), format!("state \"{quoted}\" gained"))]);
            prop_assert_eq!(compare(&more, &golden), [difference(here, format!("state \"{quoted}\" lost"))]);
            let mut turned = more.clone();
            at_mut(&mut turned.root, &place).states.reverse();
            prop_assert_eq!(compare(&more, &turned), Vec::new());
        })
        .seed(SEED)
        .runs(RUNS)
        .failure_dir(NOT_SAVED)
        .check();
    }

    /// The root is matched whatever its key, so there the key itself is what changed. A child is matched by its key:
    /// with another one it is another child, so the old one is missing and the new one added, each once.
    #[test]
    fn a_changed_key_is_reported_once_at_its_path() {
        property((trees(), picks(), text(1)), |cx, (golden, n, key): (Tree, usize, String)| {
            let place = pick(&golden.root, n, |p| at(&golden.root, p).key.is_some());
            if let Some((_, parent)) = place.split_last() {
                assume!(at(&golden.root, parent).children.iter().all(|c| c.key.as_ref() != Some(&key)));
            }
            let mut actual = golden.clone();
            let old = at_mut(&mut actual.root, &place).key.replace(key.clone()).unwrap();
            assume!(old != key);
            let before = path(&golden.root, &place);
            let expected = if place.is_empty() {
                cx.collect("root");
                vec![difference(before, format!("key \"{}\" -> \"{}\"", escape(&old), escape(&key)))]
            } else {
                cx.collect("child");
                vec![difference(before, "missing"), difference(path(&actual.root, &place), "added")]
            };
            prop_assert_eq!(compare(&golden, &actual), expected);
        })
        .cover("root", 5.0)
        .cover("child", 20.0)
        .seed(SEED)
        .runs(RUNS)
        .failure_dir(NOT_SAVED)
        .check();
    }

    /// Only a child with a key can be seen to move: those without are matched by position.
    #[test]
    fn a_moved_child_is_reported_once_at_its_parent() {
        property((trees(), picks(), picks()), |_cx, (golden, n, to): (Tree, usize, usize)| {
            let place = pick(&golden.root, n, |p| {
                p.split_last().is_some_and(|(_, parent)| at(&golden.root, parent).children.len() > 1) && at(&golden.root, p).key.is_some()
            });
            let (&from, parent) = place.split_last().unwrap();
            let mut actual = golden.clone();
            let children = &mut at_mut(&mut actual.root, parent).children;
            let moved = children.remove(from);
            // Any index but the one it had.
            let to = (from + 1 + to % children.len()) % (children.len() + 1);
            children.insert(to, moved);
            let expected = [difference(path(&golden.root, parent), "children are in another order")];
            prop_assert_eq!(compare(&golden, &actual), expected);
        })
        .seed(SEED)
        .runs(RUNS)
        .failure_dir(NOT_SAVED)
        .check();
    }

    /// An error of `parse` is exit code 2 (`tests/cli.rs`); a panic would fail this.
    #[test]
    fn any_bytes_are_an_error_or_a_tree_never_a_panic() {
        // Pieces of the format in any order, and printed trees with a stretch of bytes replaced: noise alone never
        // gets past the first byte.
        let pieces =
            ["{", "}", "[", "]", ",", ":", "null", "1", "\"\"", "\"a\"", "\"version\":1", "\"root\":", "\"role\":\"a\"", "\"key\":\"a\""];
        let soup = gens::vec(gens::constant_from(pieces), 0..=24).map(|p| p.concat().into_bytes());
        let damaged = gens::tuple((trees(), picks(), gens::usize_range(0..=3), gens::bytes_len(0..=3))).map(|(t, from, len, new)| {
            let mut bytes = print(&t).into_bytes();
            let from = from % bytes.len();
            let to = bytes.len().min(from + len);
            bytes.splice(from..to, new);
            bytes
        });
        property(gens::one_of([gens::bytes(), soup, damaged]), |cx, bytes: Vec<u8>| match parse(&bytes) {
            Err(e) => {
                cx.collect("refused");
                prop_assert!(e.starts_with("not a tree: "), "{e}");
            }
            Ok(t) => {
                cx.collect("a tree");
                prop_assert_eq!(parse(print(&t).as_bytes()).as_ref(), Ok(&t));
                prop_assert_eq!(compare(&t, &t), Vec::new());
            }
        })
        .cover("refused", 50.0)
        .cover("a tree", 1.0)
        .seed(SEED)
        .runs(1000)
        .failure_dir(NOT_SAVED)
        .check();
    }
}
