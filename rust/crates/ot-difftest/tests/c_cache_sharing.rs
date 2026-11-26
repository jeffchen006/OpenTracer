//! Oracle C, cache sharing:
//! * Python -> Rust: every trace in corpus/mainnet was written by Python (gzip+pickle); Rust reads all of them.
//! * Rust -> Python: Rust re-writes each cache from its typed `Trace`; the ORIGINAL Python parser
//!   (scripts/py_ref.py, needs OT_PY + OT_PY_ROOT or the default /tmp venv/worktree) must give
//!   byte-identical to_dict JSON and visualizeASE text to the goldens made from the Python-written caches.
//! * settings.toml from the repo loads unchanged.
use ot_difftest::mainnet::*;
use std::path::PathBuf;

#[test]
fn python_cache_readable_by_rust() {
    let dir = corpus_dir();
    let mut n = 0;
    for (tx, _) in corpus_txs(&dir) {
        load(&dir, &tx).unwrap_or_else(|e| panic!("{tx}: {e:#}"));
        n += 1;
    }
    eprintln!("Python->Rust cache: {n} traces read");
}

#[test]
fn rust_cache_readable_by_python() {
    let py = std::env::var("OT_PY").unwrap_or_else(|_| "/tmp/claude-666461/ot-difftest-venv/bin/python".into());
    let root = std::env::var("OT_PY_ROOT").unwrap_or_else(|_| "/tmp/claude-666461/ot-legacy".into());
    if !std::path::Path::new(&py).exists() || !std::path::Path::new(&root).exists() { eprintln!("skip: no python ({py}) / worktree ({root})"); return }
    let dir = corpus_dir();
    let tmp = std::env::temp_dir().join(format!("ot-difftest-cache-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut txs = vec![];
    for (tx, _) in corpus_txs(&dir) {
        if !dir.join("py").join(format!("{tx}.py_tree.json")).exists() { continue }
        let l = load(&dir, &tx).unwrap();
        ot_fetch::write_compressed_json(tmp.join(format!("{tx}.json.gz")), &ot_fetch::trace_to_value(&l.trace)).unwrap();
        std::fs::copy(dir.join(format!("{tx}.meta.json")), tmp.join(format!("{tx}.meta.json"))).unwrap();
        txs.push(tx);
    }
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/py_ref.py");
    let out = std::process::Command::new(&py).arg(&script).arg("--py-root").arg(&root).arg("--corpus").arg(&tmp).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut bad = vec![];
    for tx in &txs {
        for ext in ["py_tree.json", "py_ase.txt", "py_ase_decoded.txt"] {
            let a = std::fs::read(dir.join("py").join(format!("{tx}.{ext}"))).ok();
            let b = std::fs::read(tmp.join("py").join(format!("{tx}.{ext}"))).ok();
            if a != b { bad.push(format!("{tx} {ext}")) }
        }
    }
    eprintln!("Rust->Python cache: {} traces, {} output files differ {:?}", txs.len(), bad.len(), bad);
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(bad.is_empty());
}

#[test]
fn settings_toml_loads() {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../settings.toml");
    let p = if p.exists() { p } else { PathBuf::from("/tmp/claude-666461/ot-legacy/settings.toml") };
    if !p.exists() { return }
    let s = ot_fetch::Settings::load(&p).expect("settings.toml loads");
    assert!(!s.rpc_providers.is_empty() && !s.etherscan_api_keys.is_empty());
    assert_eq!(s.logging_upper_bound, 1000);
    eprintln!("settings.toml: {} rpc, {} archives, {} etherscan keys (not printed)", s.rpc_providers.len(), s.eth_archives.len(), s.etherscan_api_keys.len());
}
