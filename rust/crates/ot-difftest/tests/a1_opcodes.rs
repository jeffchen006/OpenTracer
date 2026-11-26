//! A1: all 256 bytes x {Cancun, Prague, Osaka, Amsterdam} vs the ot_core opcode table.
use ot_difftest::a1::*;

#[test]
fn a1_all_opcodes_match_revm() {
    let rows = run_a1();
    let bad = failures(&rows);
    for r in &bad { eprintln!("A1 FAIL {} 0x{:02x} {:?}: {:?}", r.fork, r.byte, r.ot_name, r) }
    for v in [Verdict::Pass, Verdict::PassUndefined, Verdict::NotActiveInFork, Verdict::MissingInTable, Verdict::Mismatch] {
        eprintln!("{v:?}: {}", rows.iter().filter(|r| r.verdict == v).count());
    }
    assert!(bad.is_empty(), "{} opcode mismatches", bad.len());
}

#[test]
#[ignore]
fn a1_debug() {
    use ot_difftest::oracle::*;
    for (b, n) in [(0x80u8, 0usize), (0x80, 1), (0xe6, 40), (0xe7, 40)] {
        for (f, spec) in SPECS {
            let (code, _) = program(b, n);
            let r = run(&world(code), &Tx { from: SENDER, to: Some(TARGET), value: Default::default(), input: vec![], gas: 5_000_000 }, spec);
            let l = r.trace.struct_logs.iter().rev().take(2).map(|l| format!("{} {} {:?} st={}", l.pc, l.op, l.error, l.stack.as_ref().unwrap().len())).collect::<Vec<_>>();
            eprintln!("{f} {b:#x} n={n}: {l:?}");
        }
    }
}
