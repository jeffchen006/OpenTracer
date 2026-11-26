//! Oracle C (Rust vs Python on cached mainnet traces) and D (vs geth callTracer).
//! Offline: uses rust/corpus/mainnet (Python cache files + Python goldens in py/).
use ot_difftest::mainnet::*;

#[test]
fn c_rust_vs_python_mainnet() { ot_difftest::with_big_stack(c_rust_vs_python_mainnet_body) }
fn c_rust_vs_python_mainnet_body() {
    let dir = corpus_dir();
    let txs = corpus_txs(&dir);
    if txs.is_empty() { eprintln!("no corpus at {dir:?}; run scripts/fetch_mainnet.py + scripts/py_ref.py"); return }
    let mut hard = vec![];
    for (tx, cat) in &txs {
        let r = check_c(&dir, tx, cat);
        let short = &tx[..10];
        eprintln!("C {short} {cat:10} steps={:6} py={} nodes py/rs={}/{} treeDiffs={} text={} raw={} decDiffs={} decText={} {:.0}ms{}{}",
            r.steps, if r.py_ok { "ok" } else { "FAIL" }, r.nodes_py, r.nodes_rust, r.tree_diffs.len(),
            if r.text_diff.is_none() { "=" } else { "DIFF" }, if r.raw_diff.is_none() { "=" } else { "DIFF" }, r.decoded_diffs.len(), if r.decoded_text_diff.is_none() { "=" } else { "DIFF" }, r.rust_ms,
            r.py_error.as_ref().map(|e| format!(" pyErr: {e}")).unwrap_or_default(), r.rust_error.as_ref().map(|e| format!(" RUST ERR: {e}")).unwrap_or_default());
        for d in r.tree_diffs.iter().take(4) { eprintln!("    tree {}:{} py={:?} rs={:?}", d.path, d.key, d.py.as_ref().map(|v| v.to_string().chars().take(120).collect::<String>()), d.rust.as_ref().map(|v| v.to_string().chars().take(120).collect::<String>())) }
        if let Some((l, a, b)) = &r.text_diff { eprintln!("    text line {l}:\n      py: {a}\n      rs: {b}") }
        if let Some((l, a, b)) = &r.raw_diff { eprintln!("    raw line {l}:\n      py: {}\n      rs: {}", a.chars().take(300).collect::<String>(), b.chars().take(300).collect::<String>()) }
        for d in r.decoded_diffs.iter().take(3) { eprintln!("    dec {}:{} py={:?} rs={:?}", d.path, d.key, d.py.as_ref().map(|v| v.to_string().chars().take(120).collect::<String>()), d.rust.as_ref().map(|v| v.to_string().chars().take(120).collect::<String>())) }
        if let Some((l, a, b)) = &r.decoded_text_diff { eprintln!("    dectext line {l}:\n      py: {a}\n      rs: {b}") }
        // Hard failures: Rust cannot read/parse what Python could; or differs where Python succeeded
        // and the diff is not an allow-listed intended deviation (see DIFFTEST.md).
        if r.rust_error.is_some() || (r.py_ok && (!r.tree_diffs.is_empty() || r.text_diff.is_some() || r.raw_diff.is_some())) { hard.push(tx.clone()) }
    }
    eprintln!("C: {} txs, {} with Rust errors or diffs vs Python", txs.len(), hard.len());
    if std::env::var("C_STRICT").is_ok() { assert!(hard.is_empty(), "{hard:?}") }
}

#[test]
fn d_vs_calltracer() { ot_difftest::with_big_stack(d_vs_calltracer_body) }
fn d_vs_calltracer_body() {
    let dir = corpus_dir();
    let mut n = 0; let mut bad = 0;
    for (tx, _) in corpus_txs(&dir) {
        let Some(r) = check_d(&dir, &tx) else { continue };
        n += 1;
        if !r.mismatches.is_empty() { bad += 1 }
        eprintln!("D {} callTracer={} rust={} python={} mismatches={}", &tx[..10], r.frames_calltracer, r.frames_rust, r.frames_python, r.mismatches.len());
        for m in r.mismatches.iter().take(4) { eprintln!("    {m}") }
    }
    eprintln!("D: {n} txs, {bad} with mismatches");
}

/// EvmEnv::detect on real traces of every era: (chain 1, block, timestamp, trace) must give
/// MAINNET.fork_at(block, timestamp), and the trace lower bound must not exceed it.
#[test]
fn era_fork_detection() {
    let dir = corpus_dir();
    let (mut n, mut bad) = (0, vec![]);
    let mut eras = std::collections::BTreeMap::<String, usize>::new();
    for (tx, _) in corpus_txs(&dir) {
        let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{tx}.meta.json"))).unwrap()).unwrap();
        let Some(b) = m.get("block") else { continue };
        let (num, ts) = (b["number"].as_u64().unwrap(), b["timestamp"].as_u64().unwrap());
        let l = load(&dir, &tx).unwrap();
        let want = ot_core::fork::MAINNET.fork_at(num, Some(ts));
        let env = ot_core::EvmEnv::detect(ot_core::fork::DetectInput { chain_id: Some(1), block_number: Some(num), timestamp: Some(ts), trace: Some(&l.trace), ..Default::default() });
        let tmin = ot_core::fork::min_fork_from_trace(&l.trace);
        n += 1;
        *eras.entry(want.as_str().to_string()).or_default() += 1;
        if env.fork != want || tmin > want { bad.push(format!("{tx} block {num}: detect {} (warn {:?}), trace min {tmin}, want {want}", env.fork, env.warnings)) }
    }
    eprintln!("era detection: {n} txs over {} forks {:?}; {} mismatches", eras.len(), eras, bad.len());
    for b in &bad { eprintln!("  {b}") }
    assert!(bad.is_empty());
}
