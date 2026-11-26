use ot_core::TraceTree;
use std::path::PathBuf;

fn fx(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn load(name: &str) -> (TraceTree, Vec<String>) {
    let spec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fx(&format!("{name}.json"))).unwrap()).unwrap();
    let tree: TraceTree = serde_json::from_value(spec["tree"].clone()).unwrap();
    let addrs = spec["addresses"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    (tree, addrs)
}

fn golden(name: &str, kind: &str) -> String {
    std::fs::read_to_string(fx(&format!("{name}.{kind}.txt"))).unwrap()
}

const TREES: &[&str] = &["tree_basic", "tree_reverted", "tree_decoded"];

#[test]
fn visualize_matches_python() {
    for t in TREES {
        let (tree, _) = load(t);
        assert_eq!(ot_viz::visualize(&tree), golden(t, "visualize"), "{t}");
    }
}

#[test]
fn ase_matches_python() {
    for t in TREES {
        let (tree, _) = load(t);
        assert_eq!(ot_viz::visualize_ase(&tree), golden(t, "ase"), "{t}");
        assert_eq!(ot_viz::render_text(&tree, false), golden(t, "ase"), "{t}");
    }
}

#[test]
fn ase_decoded_matches_python() {
    for t in TREES {
        let (tree, _) = load(t);
        assert_eq!(ot_viz::visualize_ase_decoded(&tree), golden(t, "ase_decoded"), "{t}");
    }
}

#[test]
fn simple_matches_python() {
    for t in TREES {
        let (tree, addrs) = load(t);
        assert_eq!(ot_viz::simple_visualize(&tree, &addrs), golden(t, "simple"), "{t}");
    }
}

#[test]
fn ansi_strips_to_text() {
    for t in TREES {
        let (tree, _) = load(t);
        let a = ot_viz::render_ansi(&tree, false);
        let mut plain = String::new();
        let mut it = a.chars();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                for d in it.by_ref() { if d == 'm' { break } }
            } else { plain.push(c) }
        }
        // ANSI adds only tload/tstore/log lines; fixtures have none
        assert_eq!(plain, golden(t, "ase"), "{t}");
    }
}
