//! Fork oracles: SpecId<->Fork mapping, opcode set and precompile set per fork, mainnet schedule.
use ot_difftest::forks::*;

#[test]
fn spec_fork_mapping_is_1to1() {
    let mut seen = std::collections::BTreeSet::new();
    for (s, f) in SPECS {
        assert!(seen.insert(f), "{f:?} twice");
        assert_eq!(spec_of(f), s);
        assert_eq!(fork_of(s), f);
        // names agree (revm "Merge" = Paris)
        let rn: &str = s.into();
        let rn = rn.to_ascii_lowercase();
        assert!(rn == f.as_str() || (rn == "merge" && f.as_str() == "paris") || rn.starts_with(&f.as_str()[..4.min(f.as_str().len())]), "{rn} vs {}", f.as_str());
    }
    // forks without a SpecId change no opcode/precompile vs the SpecId they map to
    for f in ot_core::fork::ALL_FORKS {
        let g = fork_of(spec_of(f));
        for b in 0..=255u8 { assert_eq!(ot_core::fork::op_at(b, f).is_some(), ot_core::fork::op_at(b, g).is_some(), "{f:?} vs {g:?} byte {b:#x}") }
    }
}

#[test]
fn a1_opcode_set_per_fork() {
    let (n, bad) = a1_per_fork();
    for m in &bad { eprintln!("FORK-OP {m:?}") }
    eprintln!("A1-per-fork: {n} (fork, byte) pairs over {} SpecIds, {} mismatches", SPECS.len(), bad.len());
    assert!(bad.is_empty());
}

#[test]
fn precompile_set_per_fork() {
    let bad = precompiles_per_fork();
    for m in &bad { eprintln!("PRECOMPILE {m}") }
    eprintln!("precompiles: {} SpecIds x 0x1..0x200, {} mismatches", SPECS.len(), bad.len());
    assert!(bad.is_empty());
}

#[test]
fn mainnet_schedule_matches_real_blocks() {
    let Some((n, bad)) = check_schedule(&boundaries_file()) else { eprintln!("no boundary corpus; run scripts/fetch_fork_boundaries.py"); return };
    for m in &bad { eprintln!("SCHEDULE {m}") }
    eprintln!("schedule: {n} real blocks checked, {} mismatches", bad.len());
    assert!(bad.is_empty());
}
