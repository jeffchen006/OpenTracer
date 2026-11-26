//! A2 under every fork Frontier..Osaka: programs that use only that fork's opcodes, and
//! programs with newer opcodes (must be INVALID, as revm says), in both geth naming dialects.
use ot_difftest::{a2::check_case_fork, forks::SPECS, treecmp::is_soft};

#[test]
fn a2_all_forks() { ot_difftest::with_big_stack(body) }
fn body() {
    let per: u64 = std::env::var("A2F_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let mut hard: Vec<String> = vec![];
    let mut soft = 0;
    let mut kinds = std::collections::BTreeMap::<String, (usize, String)>::new();
    let mut n = 0;
    for (spec, fork) in SPECS.iter().filter(|(_, f)| *f <= ot_core::Fork::Osaka) {
        for seed in 0..per {
            let strict = seed % 2 == 0;
            let r = check_case_fork(10_000 + seed, *spec, strict.then_some(*fork), seed % 4 == 1);
            n += 1;
            for (k, m) in &r.failures {
                let e = kinds.entry(k.clone()).or_insert((0, format!("{} seed {} strict={strict}: {m}", fork.as_str(), 10_000 + seed)));
                e.0 += 1;
            }
            if r.failures.iter().any(|(k, _)| !is_soft(k)) { hard.push(format!("{}:{}", fork.as_str(), 10_000 + seed)) } else if !r.failures.is_empty() { soft += 1 }
        }
    }
    eprintln!("A2-forks: {n} cases over {} forks; {} hard, {soft} soft", SPECS.len() - 1, hard.len());
    for (k, (c, m)) in &kinds { eprintln!("  {k}: {c}; e.g. {}", m.chars().take(260).collect::<String>()) }
    assert!(hard.is_empty(), "{:?}", &hard[..hard.len().min(20)]);
}
