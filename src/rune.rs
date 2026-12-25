//! What a Rune app's own headless flags print and write: its scene names (`--list-scenes --json`), the element tree
//! (`--tree`) and the line that names the renderer (`RUNE_GPU_LOG=1`). All of it is read as untrusted.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::scene::{self, Kind, escape};
use crate::tree;

/// The scene names in the output of `--list-scenes --json`, a JSON list of texts.
pub(crate) fn scenes(stdout: &[u8]) -> Result<BTreeSet<String>, String> {
    let names: Vec<String> = serde_json::from_slice(stdout).map_err(|e| format!("its list of scenes is not a JSON list of texts: {e}"))?;
    if names.is_empty() {
        return Err("it has no scenes".to_owned());
    }
    if names.len() > scene::MAX_SCENES {
        return Err(format!("it has {} scenes, more than the {} allowed", names.len(), scene::MAX_SCENES));
    }
    let mut seen = BTreeSet::new();
    for name in names {
        if !scene::valid_name(&name) {
            return Err(format!("its scene \"{}\" can't be a file name: 1 to 100 characters of A-Z a-z 0-9 _ -", escape(&name)));
        }
        if seen.contains(&name) {
            return Err(format!("it lists the scene \"{name}\" twice"));
        }
        seen.insert(name);
    }
    Ok(seen)
}

/// The name of the adapter Rune drew with, from its line `rune: GPU "<name>" (wgpu; Vulkan, Cpu): <why>`. Anything but
/// one software Vulkan adapter is an error: a picture is never recorded as drawn by a renderer that isn't known.
pub(crate) fn renderer(stderr: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(stderr);
    let mut found = BTreeSet::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("rune: GPU \"") else { continue };
        match rest.split_once("\" (") {
            Some((name, about)) if name.starts_with("llvmpipe ") && about.starts_with("wgpu; Vulkan, Cpu)") => {
                found.insert(name.to_owned());
            }
            _ => return Err(format!("it drew with something other than llvmpipe on Vulkan: \"{}\"", escape(line))),
        }
    }
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(name), None) => Ok(name),
        (None, _) => Err("it didn't say which renderer it drew with (no line `rune: GPU ...`)".to_owned()),
        _ => Err("it drew with more than one renderer".to_owned()),
    }
}

/// The file `--tree` writes. Only its accessibility tree is used.
#[derive(Deserialize)]
struct Dump {
    accessibility: Option<Node>,
}

/// A node of Rune's accessibility tree, less the fields our format has no place for, such as bounds and actions.
#[derive(Deserialize, Serialize)]
struct Node {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    states: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    children: Vec<Node>,
}

#[derive(Serialize)]
struct Tree {
    version: u32,
    root: Node,
}

/// The bytes of `<scene>.a11y.json` for what `--tree` wrote.
pub(crate) fn tree(dump: &[u8]) -> Result<Vec<u8>, String> {
    let dump: Dump = serde_json::from_slice(dump).map_err(|e| format!("its tree is not what Rune writes: {e}"))?;
    let mut root = dump.accessibility.ok_or("its tree has no accessibility tree (Rune's feature `a11y-tree`)")?;
    drop_shared_keys(&mut root);
    let mut bytes = serde_json::to_vec_pretty(&Tree { version: 1, root }).map_err(|e| format!("its tree can't be written: {e}"))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > Kind::Tree.max_bytes() {
        return Err(format!("its tree is {} bytes, more than the {} allowed", bytes.len(), Kind::Tree.max_bytes()));
    }
    tree::parse(&bytes).map_err(|e| format!("its tree is {e}"))?;
    Ok(bytes)
}

/// Rune's keys are unique among the siblings of the view, but the accessibility tree leaves out plain groups, so the
/// `delete` buttons of two rows can become siblings. A key that siblings share tells none of them apart: all of them
/// go without, and are matched by position.
fn drop_shared_keys(node: &mut Node) {
    let mut count: HashMap<String, usize> = HashMap::new();
    for key in node.children.iter().filter_map(|c| c.key.as_ref()) {
        *count.entry(key.clone()).or_default() += 1;
    }
    for child in &mut node.children {
        child.key = child.key.take().filter(|k| !k.is_empty() && count.get(k) == Some(&1));
        drop_shared_keys(child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_list_of_scenes_and_refuses_what_is_not_one() {
        assert_eq!(scenes(b"[\"b\",\"a\"]\n").unwrap().into_iter().collect::<Vec<_>>(), ["a", "b"]);
        for (bad, why) in [
            ("[]", "no scenes"),
            ("home\n", "not a JSON list"),
            ("[1]", "not a JSON list"),
            (r#"["a","a"]"#, "twice"),
            (r#"["../x"]"#, "can't be a file name"),
        ] {
            let e = scenes(bad.as_bytes()).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn the_renderer_must_be_one_llvmpipe() {
        let line = |name: &str, about: &str| format!("noise\nrune: GPU \"{name}\" (wgpu; {about}): WGPU_ADAPTER_NAME\nrune: 1 frames\n");
        let good = line("llvmpipe (LLVM 20.1.2, 256 bits)", "Vulkan, Cpu");
        assert_eq!(renderer(good.as_bytes()).unwrap(), "llvmpipe (LLVM 20.1.2, 256 bits)");
        assert_eq!(renderer((good.clone() + &good).as_bytes()).unwrap(), "llvmpipe (LLVM 20.1.2, 256 bits)");
        let other = line("llvmpipe (LLVM 19.0.0, 256 bits)", "Vulkan, Cpu");
        for bad in [
            line("GeForce", "Vulkan, DiscreteGpu"),
            line("llvmpipe (LLVM 20.1.2, 256 bits)", "Gl, Cpu"),
            good.clone() + &other,
            good.clone() + &line("GeForce", "Vulkan, DiscreteGpu"),
            "rune: 1 frames\n".to_owned(),
            "rune: GPU \"llvmpipe".to_owned(),
        ] {
            assert!(renderer(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tree_keeps_role_name_states_and_key() {
        let dump = r#"{"t":0.0,"elements":[{"path":"0"}],"accessibility":{"role":"window","name":"Hello","bounds":[0,0,1,1],
            "children":[{"role":"switch","key":"s","name":"Lights","states":["checked"],"actions":["click"]},{"role":"status"}]}}"#;
        let want = r#"{"version":1,"root":{"role":"window","name":"Hello",
            "children":[{"role":"switch","key":"s","name":"Lights","states":["checked"]},{"role":"status"}]}}"#;
        assert_eq!(tree::parse(&tree(dump.as_bytes()).unwrap()).unwrap(), tree::parse(want.as_bytes()).unwrap());
    }

    #[test]
    fn siblings_that_share_a_key_go_without_it() {
        let dump = r#"{"accessibility":{"role":"window","children":[
            {"role":"button","key":"delete","name":"1"},{"role":"button","key":"add","children":[{"role":"image","key":"delete"}]},
            {"role":"button","key":"delete","name":"2"}]}}"#;
        let want = r#"{"version":1,"root":{"role":"window","children":[
            {"role":"button","name":"1"},{"role":"button","key":"add","children":[{"role":"image","key":"delete"}]},
            {"role":"button","name":"2"}]}}"#;
        assert_eq!(tree::parse(&tree(dump.as_bytes()).unwrap()).unwrap(), tree::parse(want.as_bytes()).unwrap());
    }

    #[test]
    fn a_dump_without_an_accessibility_tree_is_refused() {
        for bad in ["", "{}", r#"{"accessibility":null}"#, r#"{"accessibility":{"name":"x"}}"#, r#"{"accessibility":{"role":""}}"#] {
            assert!(tree(bad.as_bytes()).is_err(), "{bad}");
        }
        let deep = format!(r#"{{"accessibility":{}{}}}"#, r#"{"role":"a","children":["#.repeat(5000), "]}".repeat(5000));
        assert!(tree(deep.as_bytes()).is_err());
    }
}
