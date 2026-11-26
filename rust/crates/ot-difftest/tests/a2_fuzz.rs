//! A2: bounded grammar fuzzing (2000 cases) vs revm ground truth.
use ot_difftest::a2::check_case;
use revm::primitives::hardfork::SpecId;

#[test]
fn a2_fuzz_2000() { ot_difftest::with_big_stack(a2_fuzz_2000_body) }
fn a2_fuzz_2000_body() {
    let n: u64 = std::env::var("A2_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(2000);
    let mut bad = vec![];
    let (mut steps, mut frames, mut depth) = (0, 0, 0);
    let mut ops = std::collections::BTreeSet::new();
    for seed in 0..n {
        let spec = if seed % 2 == 0 { SpecId::CANCUN } else { SpecId::PRAGUE };
        let r = check_case(seed, spec);
        steps += r.steps; frames += r.frames; depth = depth.max(r.max_depth);
        ops.extend(r.ops.iter().cloned());
        if !r.failures.is_empty() { bad.push(r) }
    }
    eprintln!("A2: {n} cases, {steps} steps, {frames} frames, max depth {depth}, {} distinct ops, {} failing", ops.len(), bad.len());
    let mut kinds = std::collections::BTreeMap::<String, (usize, String)>::new();
    for r in &bad { for (k, m) in &r.failures { let e = kinds.entry(k.clone()).or_insert((0, format!("seed {}: {m}", r.seed))); e.0 += 1 } }
    for (k, (c, m)) in &kinds { eprintln!("  {k}: {c} cases; first: {m}") }
    // root cause = first divergence in pre-order of each case
    let mut first = std::collections::BTreeMap::<String, (usize, Vec<u64>, String)>::new();
    for r in &bad { let (k, m) = &r.failures[0]; let e = first.entry(k.clone()).or_insert((0, vec![], m.clone())); e.0 += 1; if e.1.len() < 8 { e.1.push(r.seed) } }
    eprintln!("first divergence per case:");
    for (k, (c, seeds, m)) in &first { eprintln!("  {k}: {c} cases, seeds {seeds:?}; e.g. {m}") }
    let hard: Vec<_> = bad.iter().filter(|r| r.failures.iter().any(|(k, _)| !ot_difftest::treecmp::is_soft(k))).map(|r| r.seed).collect();
    eprintln!("A2 hard failures: {} {:?}", hard.len(), &hard[..hard.len().min(20)]);
    assert!(hard.is_empty());
}
