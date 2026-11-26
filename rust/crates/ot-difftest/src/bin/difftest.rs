//! Long-running differential test driver.
//!
//! `cargo run --release -p ot-difftest --bin difftest -- [--cases N] [--start S] [--spec cancun|prague|osaka]
//!     [--only a1,a2,b,c,d] [--json out.json]`
use ot_difftest::*;
use std::collections::BTreeMap;

fn main() { with_big_stack(real_main) }
fn real_main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let cases: u64 = get("--cases").and_then(|s| s.parse().ok()).unwrap_or(10_000);
    let start: u64 = get("--start").and_then(|s| s.parse().ok()).unwrap_or(0);
    let only = get("--only").unwrap_or_else(|| "a1,a2,b,c,d".into());
    let on = |k: &str| only.split(',').any(|x| x == k);
    let mut report = serde_json::Map::new();

    if on("a1") {
        let rows = a1::run_a1();
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for r in &rows { *by.entry(format!("{:?}", r.verdict)).or_default() += 1 }
        let bad = a1::failures(&rows);
        println!("A1 opcodes x forks: {} rows {:?}; failures: {}", rows.len(), by, bad.len());
        for r in &bad { println!("  A1 FAIL {} 0x{:02x} {:?} {:?}", r.fork, r.byte, r.ot_name, r.verdict) }
        report.insert("a1".into(), serde_json::to_value(&by).unwrap());
    }
    if on("a2") {
        let specs: Vec<_> = match get("--spec").as_deref().and_then(oracle::spec_from_name) { Some(s) => vec![s], None => vec![revm::primitives::hardfork::SpecId::CANCUN, revm::primitives::hardfork::SpecId::PRAGUE, revm::primitives::hardfork::SpecId::OSAKA] };
        let mut first: BTreeMap<String, (usize, Vec<u64>, String)> = BTreeMap::new();
        let mut all: BTreeMap<String, usize> = BTreeMap::new();
        let (mut steps, mut frames, mut nbad, mut nhard) = (0usize, 0usize, 0usize, 0usize);
        let mut ops = std::collections::BTreeSet::new();
        let t0 = std::time::Instant::now();
        for seed in start..start + cases {
            let r = a2::check_case(seed, specs[(seed as usize) % specs.len()]);
            steps += r.steps; frames += r.frames; ops.extend(r.ops.iter().cloned());
            let hardf: Vec<_> = r.failures.iter().filter(|(k, _)| !treecmp::is_soft(k)).cloned().collect();
            if !hardf.is_empty() { nhard += 1 }
            if let Some((k, m)) = r.failures.first() {
                nbad += 1;
                let e = first.entry(k.clone()).or_insert((0, vec![], m.clone()));
                e.0 += 1; if e.1.len() < 5 { e.1.push(seed) }
            }
            for (k, _) in &r.failures { *all.entry(k.clone()).or_default() += 1 }
            if (seed - start + 1) % 1000 == 0 { eprintln!("  .. {} cases, {} failing, {:.0}s", seed - start + 1, nbad, t0.elapsed().as_secs_f64()) }
        }
        println!("A2 fuzz: {cases} cases, {steps} steps, {frames} frames, {} distinct ops, {nbad} with diffs, {nhard} hard failures ({:.1}s)", ops.len(), t0.elapsed().as_secs_f64());
        for (k, (c, s, m)) in &first { println!("  first-divergence {k}: {c} cases, seeds {s:?}: {}", m.chars().take(220).collect::<String>()) }
        for (k, c) in &all { println!("  any {k}: {c}") }
        report.insert("a2".into(), serde_json::json!({"cases": cases, "with_diffs": nbad, "hard": nhard, "first": first.iter().map(|(k, v)| (k.clone(), v.0)).collect::<BTreeMap<_, _>>()}));
    }
    if on("b") {
        match statetests::run_b(&statetests::default_dir()) {
            Some(r) => { println!("B state tests: {}", r.summary()); report.insert("b".into(), serde_json::to_value(&r.summary_json()).unwrap()); }
            None => println!("B state tests: no fixtures (run scripts/fetch_statetests.sh)"),
        }
    }
    if on("c") {
        let dir = mainnet::corpus_dir();
        let (mut n, mut eq_tree, mut eq_text, mut py_fail, mut rs_fail) = (0, 0, 0, 0, 0);
        for (tx, cat) in mainnet::corpus_txs(&dir) {
            let r = mainnet::check_c(&dir, &tx, &cat);
            n += 1;
            if !r.py_ok { py_fail += 1 }
            if r.rust_error.is_some() { rs_fail += 1 }
            if r.py_ok && r.tree_diffs.is_empty() { eq_tree += 1 }
            if r.py_ok && r.text_diff.is_none() { eq_text += 1 }
            println!("  C {} {:10} py={} treeDiffs={} text={} rust={}", &tx[..10], cat, r.py_ok, r.tree_diffs.len(), r.text_diff.is_none(), r.rust_error.as_deref().unwrap_or("ok"));
        }
        println!("C mainnet: {n} txs; Python failed {py_fail}; Rust failed {rs_fail}; tree==Python {eq_tree}; text==Python {eq_text}");
        report.insert("c".into(), serde_json::json!({"txs": n, "python_failed": py_fail, "rust_failed": rs_fail, "tree_equal": eq_tree, "text_equal": eq_text}));
    }
    if on("d") {
        let dir = mainnet::corpus_dir();
        let (mut n, mut ok) = (0, 0);
        for (tx, _) in mainnet::corpus_txs(&dir) {
            if let Some(r) = mainnet::check_d(&dir, &tx) {
                n += 1; if r.mismatches.is_empty() { ok += 1 }
                println!("  D {} callTracer={} rust={} python={} {}", &tx[..10], r.frames_calltracer, r.frames_rust, r.frames_python, r.mismatches.first().cloned().unwrap_or_default());
            }
        }
        println!("D callTracer: {n} txs, {ok} exact frame match");
        report.insert("d".into(), serde_json::json!({"txs": n, "match": ok}));
    }
    if let Some(p) = get("--json") { std::fs::write(p, serde_json::to_string_pretty(&report).unwrap()).unwrap() }
}
