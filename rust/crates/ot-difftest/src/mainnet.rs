//! Oracle C: Rust vs Python OpenTracer on real mainnet transactions, and
//! Oracle D: Rust (extended mode) vs geth `callTracer`.
//!
//! Corpus: `<corpus>/<tx>.json.gz` (trace as Python caches it, written by
//! Python's own fetcher via scripts/fetch_mainnet.py), `<tx>.meta.json`
//! (RPC tx + receipt), `<tx>.calltracer.json.gz`, and Python goldens in
//! `<corpus>/py/` (scripts/py_ref.py).

use anyhow::{Context, Result};
use ot_core::{hex::norm, Trace, TraceTree, TxMeta};
use ot_parser::trace_tree::TraceTreeExt;
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn corpus_dir() -> PathBuf {
    std::env::var_os("OT_MAINNET_CORPUS").map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/mainnet"))
}

/// Transactions listed in txs.tsv that have a cached trace.
pub fn corpus_txs(dir: &Path) -> Vec<(String, String)> {
    let Ok(s) = std::fs::read_to_string(dir.join("txs.tsv")) else { return vec![] };
    s.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).filter_map(|l| {
        let mut it = l.split('\t');
        let tx = it.next()?.trim().to_string();
        let cat = it.next().unwrap_or("").to_string();
        dir.join(format!("{tx}.json.gz")).exists().then_some((tx, cat))
    }).collect()
}

/// One key-level difference between Python and Rust trees.
#[derive(Debug, Clone, Serialize)]
pub struct KeyDiff { pub path: String, pub key: String, pub py: Option<Value>, pub rust: Option<Value> }

/// Key-by-key diff of two `to_dict()` trees.
pub fn diff_trees(py: &Value, rs: &Value, path: &str, out: &mut Vec<KeyDiff>) {
    let (pi, ri) = (py.get("info").and_then(|v| v.as_object()), rs.get("info").and_then(|v| v.as_object()));
    if let (Some(pi), Some(ri)) = (pi, ri) {
        for (k, v) in pi {
            match ri.get(k) {
                Some(w) if w == v => {}
                w => out.push(KeyDiff { path: path.into(), key: k.clone(), py: Some(v.clone()), rust: w.cloned() }),
            }
        }
        for (k, w) in ri { if !pi.contains_key(k) { out.push(KeyDiff { path: path.into(), key: k.clone(), py: None, rust: Some(w.clone()) }) } }
        let keys_py: Vec<&String> = pi.keys().collect();
        let keys_rs: Vec<&String> = ri.keys().filter(|k| pi.contains_key(*k)).collect();
        if keys_py.iter().copied().filter(|k| ri.contains_key(*k)).collect::<Vec<_>>() != keys_rs {
            out.push(KeyDiff { path: path.into(), key: "<key order>".into(), py: Some(Value::from(format!("{keys_py:?}"))), rust: Some(Value::from(format!("{:?}", ri.keys().collect::<Vec<_>>()))) });
        }
    }
    let empty = vec![];
    let pc = py.get("internalCalls").and_then(|v| v.as_array()).unwrap_or(&empty);
    let rc = rs.get("internalCalls").and_then(|v| v.as_array()).unwrap_or(&empty);
    if pc.len() != rc.len() {
        out.push(KeyDiff { path: path.into(), key: "<children>".into(), py: Some(pc.len().into()), rust: Some(rc.len().into()) });
    }
    for (i, (a, b)) in pc.iter().zip(rc).enumerate() { diff_trees(a, b, &format!("{path}/{i}"), out) }
}

/// First differing line of two texts (1-based), with both lines.
pub fn diff_text(py: &str, rs: &str) -> Option<(usize, String, String)> {
    if py == rs { return None }
    let (a, b): (Vec<&str>, Vec<&str>) = (py.split('\n').collect(), rs.split('\n').collect());
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or("<EOF>"), b.get(i).copied().unwrap_or("<EOF>"));
        if x != y { return Some((i + 1, x.to_string(), y.to_string())) }
    }
    Some((0, "<trailing bytes>".into(), String::new()))
}

pub struct Loaded { pub tx: String, pub meta: TxMeta, pub trace: Trace, pub receipt: Value, pub rawtx: Value }

/// Load one corpus entry using the ot-fetch readers (Python cache -> Rust).
pub fn load(dir: &Path, tx: &str) -> Result<Loaded> {
    let m: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{tx}.meta.json")))?)?;
    let meta = ot_fetch::normalize::tx_meta_from_rpc(&m["tx"], Some(&m["receipt"])).context("tx_meta_from_rpc")?;
    let trace = ot_fetch::normalize::read_trace_file(dir.join(format!("{tx}.json.gz"))).context("read_trace_file (Python cache)")?;
    Ok(Loaded { tx: tx.into(), meta, trace, receipt: m["receipt"].clone(), rawtx: m["tx"].clone() })
}

pub fn compat_ctx(l: &Loaded) -> ot_parser::ParseCtx {
    let mut c = ot_parser::ParseCtx::python_compat();
    c.created_address = l.receipt.get("contractAddress").and_then(|v| v.as_str()).map(|s| s.to_lowercase());
    c
}

/// Per-tx result of Oracle C.
#[derive(Debug, Clone, Serialize, Default)]
pub struct CResult {
    pub tx: String,
    pub category: String,
    pub steps: usize,
    pub py_ok: bool,
    pub py_error: Option<String>,
    pub rust_error: Option<String>,
    pub nodes_py: usize,
    pub nodes_rust: usize,
    pub tree_diffs: Vec<KeyDiff>,
    pub text_diff: Option<(usize, String, String)>,
    pub raw_diff: Option<(usize, String, String)>,
    pub decoded_diffs: Vec<KeyDiff>,
    pub decoded_text_diff: Option<(usize, String, String)>,
    pub rust_ms: f64,
}

fn count(v: &Value) -> usize { 1 + v.get("internalCalls").and_then(|c| c.as_array()).map(|c| c.iter().map(count).sum()).unwrap_or(0) }

fn read_opt(p: PathBuf) -> Option<String> { std::fs::read_to_string(p).ok() }

pub fn python_failure(dir: &Path, tx: &str) -> Option<String> {
    let log = read_opt(dir.join("py").join(format!("{tx}.py_log.txt")))?;
    let i = log.find("PY_REF EXCEPTION")?;
    log[i..].lines().rev().find(|l| !l.trim().is_empty()).map(|s| s.trim().chars().take(200).collect())
}

/// Run Oracle C for one tx.
pub fn check_c(dir: &Path, tx: &str, category: &str) -> CResult {
    let mut r = CResult { tx: tx.into(), category: category.into(), ..Default::default() };
    let pyd = dir.join("py");
    let py_tree: Option<Value> = read_opt(pyd.join(format!("{tx}.py_tree.json"))).and_then(|s| serde_json::from_str(&s).ok());
    r.py_ok = py_tree.is_some();
    r.py_error = python_failure(dir, tx);
    let l = match load(dir, tx) { Ok(l) => l, Err(e) => { r.rust_error = Some(format!("{e:#}")); return r } };
    r.steps = l.trace.struct_logs.len();
    let ctx = compat_ctx(&l);
    let t0 = std::time::Instant::now();
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ot_parser::parse(&l.meta, &l.trace, &ctx)));
    r.rust_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut tree: TraceTree = match parsed {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => { r.rust_error = Some(format!("{e:#}")); return r }
        Err(p) => { r.rust_error = Some(format!("panic: {}", crate::a2::panic_msg(&p))); return r }
    };
    let rd = tree.to_dict();
    r.nodes_rust = count(&rd);
    if let Some(py) = &py_tree {
        r.nodes_py = count(py);
        diff_trees(py, &rd, "", &mut r.tree_diffs);
        if let Some(t) = read_opt(pyd.join(format!("{tx}.py_ase.txt"))) { r.text_diff = diff_text(&t, &ot_viz::render_text(&tree, false)) }
        if let Some(t) = read_opt(pyd.join(format!("{tx}.py_raw.txt"))) { r.raw_diff = diff_text(&t, &ot_viz::render_raw(&tree)) }
    }
    if let Some(pdec) = read_opt(pyd.join(format!("{tx}.py_decoded.json"))).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { ot_parser::decode_abi_storage(&mut tree, &l.trace, &ctx); tree })).ok();
        match ok {
            Some(t) => {
                diff_trees(&pdec, &t.to_dict(), "", &mut r.decoded_diffs);
                if let Some(txt) = read_opt(pyd.join(format!("{tx}.py_ase_decoded.txt"))) { r.decoded_text_diff = diff_text(&txt, &ot_viz::render_text(&t, true)) }
            }
            None => r.rust_error = Some("decode_abi_storage panicked".into()),
        }
    }
    r
}

// ---------------------------------------------------------------- Oracle D

/// Flattened callTracer frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CtFrame { pub kind: String, pub from: String, pub to: String, pub value: String, pub input: String, pub output: String, pub failed: bool, pub depth: usize }

pub fn flatten_calltracer(v: &Value, depth: usize, out: &mut Vec<CtFrame>) {
    let g = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_lowercase();
    out.push(CtFrame {
        kind: g("type"), from: g("from"), to: g("to"), value: norm(&v.get("value").and_then(|x| x.as_str()).unwrap_or("0x0").to_string()),
        input: g("input").trim_start_matches("0x").into(), output: g("output").trim_start_matches("0x").into(),
        failed: v.get("error").is_some(), depth,
    });
    if let Some(c) = v.get("calls").and_then(|c| c.as_array()) { for x in c { flatten_calltracer(x, depth + 1, out) } }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct DResult { pub tx: String, pub frames_calltracer: usize, pub frames_rust: usize, pub frames_python: usize, pub mismatches: Vec<String> }

/// Compare the extended-mode Rust tree (and the Python tree) with callTracer.
pub fn check_d(dir: &Path, tx: &str) -> Option<DResult> {
    let p = dir.join(format!("{tx}.calltracer.json.gz"));
    let ct = ot_fetch::compressor::read_compressed_json(&p).ok()?;
    let mut frames = vec![];
    flatten_calltracer(&ct, 0, &mut frames);
    let l = load(dir, tx).ok()?;
    let mut ctx = ot_parser::ParseCtx::default();
    ctx.created_address = compat_ctx(&l).created_address;
    let mut r = DResult { tx: tx.into(), frames_calltracer: frames.len(), ..Default::default() };
    let t = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ot_parser::parse(&l.meta, &l.trace, &ctx))) {
        Ok(Ok(t)) => t, _ => { r.mismatches.push("rust parse failed".into()); return Some(r) }
    };
    let mut nodes = vec![];
    t.walk(&mut |n: &TraceTree, d| if !n.info.contains_key("meta") { nodes.push((n.clone(), d - 1)) });
    r.frames_rust = nodes.len();
    if let Some(py) = read_opt(dir.join("py").join(format!("{tx}.py_tree.json"))).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        r.frames_python = count(&py) - 1;
    }
    for (i, f) in frames.iter().enumerate() {
        let Some((n, d)) = nodes.get(i) else { r.mismatches.push(format!("frame {i}: rust has no node for {} {}", f.kind, f.to)); break };
        let s = |k: &str| n.info.get(k).and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
        let ty = match s("type").as_str() { "firstcall" => "call".to_string(), x => x.to_string() };
        if ty != f.kind { r.mismatches.push(format!("frame {i}: type {ty} vs callTracer {}", f.kind)) }
        if *d != f.depth { r.mismatches.push(format!("frame {i}: depth {d} vs {}", f.depth)) }
        // callTracer "to" for delegatecall is the code address; for create the new contract
        if norm(&s("addr")) != norm(&f.to) { r.mismatches.push(format!("frame {i} ({}): addr {} vs callTracer to {}", f.kind, s("addr"), f.to)) }
        let cd = n.info.get("Raw calldata").or(n.info.get("calldata")).and_then(|v| v.as_str()).unwrap_or("").trim_start_matches("0x").to_lowercase();
        if i > 0 && !matches!(f.kind.as_str(), "create" | "create2") && cd != f.input {
            r.mismatches.push(format!("frame {i} ({}): calldata {}B vs callTracer {}B", f.kind, cd.len() / 2, f.input.len() / 2));
        }
        if let Some(v) = n.info.get("msg.value").and_then(|v| v.as_str()) {
            if f.kind != "delegatecall" && f.kind != "staticcall" && norm(v) != f.value { r.mismatches.push(format!("frame {i}: value {v} vs {}", f.value)) }
        }
        let rev = n.info.get("reverted") == Some(&Value::Bool(true));
        if rev != f.failed && !rev { r.mismatches.push(format!("frame {i} ({} {}): reverted={rev} vs callTracer error={}", f.kind, f.to, f.failed)) }
        if i >= 16 && r.mismatches.len() > 12 { break }
    }
    if frames.len() != nodes.len() { r.mismatches.push(format!("frame count {} vs callTracer {}", nodes.len(), frames.len())) }
    Some(r)
}
