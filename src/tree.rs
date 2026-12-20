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
//! and states; and when keyed children appear in another order, that is reported once, at their parent.
//!
//! A difference is reported by its path: `/window[settings]/button[save]` is the child with key `save` of the root,
//! whose key is `settings`; `/window/list#1` is the second child without a key, with role `list`. The path uses the
//! golden's roles, and the actual's for what was added.

use std::collections::BTreeSet;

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

fn keyless(n: &Node) -> Vec<&Node> {
    n.children.iter().filter(|c| c.key.is_none()).collect()
}

/// Children paired by key, or by position among those without one.
fn children(path: &str, golden: &Node, actual: &Node, out: &mut Vec<Difference>) {
    let (gk, ak) = (keyless(golden), keyless(actual));
    for (i, g) in gk.iter().enumerate() {
        let here = format!("{path}/{}", segment(g, Some(i)));
        match ak.get(i) {
            Some(a) => node(&here, g, a, out),
            None => out.push(Difference { path: here, what: "missing".to_owned() }),
        }
    }
    for (i, a) in ak.iter().enumerate().skip(gk.len()) {
        out.push(Difference { path: format!("{path}/{}", segment(a, Some(i))), what: "added".to_owned() });
    }
    for g in golden.children.iter().filter(|c| c.key.is_some()) {
        let here = format!("{path}/{}", segment(g, None));
        match actual.children.iter().find(|a| a.key == g.key) {
            Some(a) => node(&here, g, a, out),
            None => out.push(Difference { path: here, what: "missing".to_owned() }),
        }
    }
    for a in actual.children.iter().filter(|c| c.key.is_some()) {
        if !golden.children.iter().any(|g| g.key == a.key) {
            out.push(Difference { path: format!("{path}/{}", segment(a, None)), what: "added".to_owned() });
        }
    }
    let order = |n: &Node, other: &Node| {
        n.children
            .iter()
            .filter_map(|c| c.key.as_ref())
            .filter(|k| other.children.iter().any(|o| o.key.as_ref() == Some(k)))
            .cloned()
            .collect::<Vec<_>>()
    };
    if order(golden, actual) != order(actual, golden) {
        out.push(Difference { path: path.to_owned(), what: "children with keys are in another order".to_owned() });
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
        assert_eq!(diffs(g, a), ["/w: children with keys are in another order"]);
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
