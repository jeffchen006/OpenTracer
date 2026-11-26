//! Golden tests: Rust tracker vs the original Python `trackerPackage`
//! (fixtures made by tests/golden/gen.py on the python-legacy branch).

use ot_core::StructLog;
use ot_tracker::{StackEntry, Tracker};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Step {
    sl: StructLog,
    call_info: Option<Map<String, Value>>,
}
#[derive(Deserialize)]
struct Exp {
    stack: Vec<String>,
    memory: Vec<String>,
}
#[derive(Deserialize)]
struct Final {
    stack_ds: Vec<String>,
    find: BTreeMap<String, bool>,
    preimage: indexmap::IndexMap<String, Vec<String>>,
    state_changes: Vec<(String, String, Option<String>, Option<String>)>,
}
#[derive(Deserialize)]
struct Case {
    quirks: bool,
    steps: Vec<Step>,
    expected: Vec<Exp>,
    #[serde(rename = "final")]
    fin: Final,
}

fn fmt_entry(e: &StackEntry) -> String {
    let v: Vec<String> = e.data_src_map.iter().map(|(a, b, d)| format!("[{}, {}, {}]", a, b, d.borrow())).collect();
    format!("[{}]", v.join(", "))
}

#[test]
fn golden_python_tracker() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path())
        .filter(|p| p.extension().map_or(false, |x| x == "json")).collect();
    files.sort();
    assert!(files.len() >= 20, "fixtures missing");
    let mut steps_checked = 0;
    for f in files {
        let c: Case = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let mut t = Tracker::new("0x5ade7ae8660293f2ebfcefaba91d141d72d221e8");
        t.python_quirks = c.quirks;
        for (i, exp) in c.expected.iter().enumerate() {
            let st = &c.steps[i];
            match &st.call_info {
                Some(info) => t.track_call(&st.sl, info),
                None => { t.stack_track(&st.sl, Some(&c.steps[i + 1].sl), None); }
            }
            let got: Vec<String> = t.stack_entries().iter().map(fmt_entry).collect();
            let ctx = format!("{} step {} op {}", f.display(), i, st.sl.op);
            assert_eq!(got, exp.stack, "stack mismatch at {ctx}");
            let mem: Vec<String> = t.memory_tracker.memory_map.iter().map(|(a, b, d)| format!("[{}, {}, {}]", a, b, d.borrow())).collect();
            assert_eq!(mem, exp.memory, "memory mismatch at {ctx}");
            steps_checked += 1;
        }
        let ds: Vec<String> = t.stack().iter().map(|d| d.to_string()).collect();
        assert_eq!(ds, c.fin.stack_ds, "{}", f.display());
        for (n, v) in &c.fin.find { assert_eq!(t.find(n), *v, "find {n} in {}", f.display()) }
        let pre: indexmap::IndexMap<String, Vec<String>> = t.preimage.iter().map(|(k, p)| {
            let mut v = vec![p.0.clone(), p.1.clone(), p.2.clone()];
            if let Some(s) = p.3 { v.push(s.to_string()) }
            (k.clone(), v)
        }).collect();
        assert_eq!(pre, c.fin.preimage, "preimage {}", f.display());
        let sc: Vec<_> = t.state_changes.iter().map(|s| (s.key.clone(), s.value.clone(),
            s.key_src.as_ref().map(fmt_entry), s.value_src.as_ref().map(fmt_entry))).collect();
        assert_eq!(sc, c.fin.state_changes, "state changes {}", f.display());
    }
    eprintln!("golden steps checked: {steps_checked}");
}
