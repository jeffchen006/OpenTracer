//! Python <-> Rust pickles of real classes (TraceTree, dataSource), checked with
//! the legacy Python code: Python calls `.visualizeASE()` on Rust-written trees and
//! the text must equal `ot_viz::visualize_ase`; Rust reads Python-written objects.
//!
//! Needs the Python original: `OT_PYTHON_LEGACY` (folder with parserPackage/) or
//! a parent folder of this crate that has it, and `OT_PYTHON` (interpreter with
//! web3 etc., default `python3`). Skips with a message when unavailable.

use ot_fetch::compressor::{read_list, write_pickle_py};
use ot_fetch::pyclass;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

fn legacy() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OT_PYTHON_LEGACY") {
        return Some(PathBuf::from(p));
    }
    let mut d = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if d.join("parserPackage/traceTree.py").exists() { return Some(d) }
        if !d.pop() { return None }
    }
}

fn python(mode: &str, dir: &std::path::Path) -> Option<Value> {
    let legacy = legacy()?;
    let py = std::env::var("OT_PYTHON").unwrap_or_else(|_| "python3".into());
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/py_pickle_compat.py");
    let out = Command::new(py).arg(script).arg(&legacy).arg(mode).arg(dir).output().ok()?;
    if !out.status.success() {
        eprintln!("SKIP: legacy Python not usable: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""));
        return None;
    }
    Some(serde_json::from_slice(&out.stdout).expect("helper JSON"))
}

fn tree_json() -> Value {
    json!({"info": {"meta": true, "txHash": "0xabc", "origin": "0x1111111111111111111111111111111111111111"},
      "internalCalls": [{"info": {"type": "firstCall", "addr": "0x2222222222222222222222222222222222222222", "gas": 1000,
          "msg.value": "0x0", "name": "transfer", "structLogsStart": 0, "structLogsEnd": 9},
        "internalCalls": [{"info": {"type": "staticcall", "addr": "0x3333333333333333333333333333333333333333", "gas": "0x64",
          "Selector": "0x70a08231", "structLogsStart": 3, "structLogsEnd": 5}, "internalCalls": []}]}]})
}

fn ds_json() -> Value {
    json!({"sources": [["msg.data", 4, 36], "CALLER"],
           "children": [null, {"sources": ["CALLER"], "children": [null], "metaData": {}}],
           "metaData": {"name": "transfer", "gas": 1000}})
}

fn rust_ase(v: &Value) -> String {
    let t: ot_core::TraceTree = serde_json::from_value(v.clone()).unwrap();
    ot_viz::visualize_ase(&t)
}

#[test]
fn rust_pickles_are_python_objects() {
    let dir = tempfile::tempdir().unwrap();
    let tree = tree_json();
    write_pickle_py(dir.path().join("tree.pickle"), &pyclass::splited_trace_tree(&[tree.clone()])).unwrap();
    write_pickle_py(dir.path().join("ds.pickle"), &pyclass::data_source_map_list(&[vec![ds_json()]])).unwrap();
    // Rust reads its own files back (instances -> __dict__ JSON)
    let back = read_list(dir.path().join("tree.pickle")).unwrap();
    assert_eq!(back[0][0]["info"], tree["info"]);
    assert_eq!(back[0][0]["address2addressesMap"], json!({}));
    let Some(py) = python("load", dir.path()) else { return };
    assert_eq!(py["tree_types"], json!(["parserPackage.traceTree.TraceTree"]));
    assert_eq!(py["visualizeASE"][0].as_str().unwrap(), rust_ase(&tree), "Python visualizeASE on a Rust pickle");
    assert_eq!(py["ds_type"], "trackerPackage.dataSource.dataSource");
    assert_eq!(py["ds_find"], json!([true, true]));
    assert_eq!(py["ds_source_types"], json!(["tuple", "str"]), "sources keep Python tuple type");
    assert_eq!(py["ds_dict"], ds_json());
}

#[test]
fn python_pickles_load_in_rust() {
    let dir = tempfile::tempdir().unwrap();
    let Some(py) = python("dump", dir.path()) else { return };
    let trees = read_list(dir.path().join("tree.pickle")).unwrap();
    let root = &trees[0][0];
    assert_eq!(root["address2addressesMap"]["0x2222222222222222222222222222222222222222"], json!(["0x3333333333333333333333333333333333333333"]));
    assert_eq!(rust_ase(root), py["visualizeASE"].as_str().unwrap(), "Rust visualize_ase on a Python pickle");
    let ds = read_list(dir.path().join("ds.pickle")).unwrap();
    assert_eq!(ds[0][0][0], py["ds_dict"]);
}
