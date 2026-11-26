//! B: ethereum/tests GeneralStateTests subset (scripts/fetch_statetests.sh) under the revm oracle.
use ot_difftest::statetests::*;

#[test]
fn b_statetests_subset() { ot_difftest::with_big_stack(b_statetests_subset_body) }
fn b_statetests_subset_body() {
    // bounded for `cargo test`: 160 files spread over the subset, 1 post entry each
    if std::env::var("OT_B_MAX_FILES").is_err() { std::env::set_var("OT_B_MAX_FILES", "160") }
    if std::env::var("OT_B_PER_TEST").is_err() { std::env::set_var("OT_B_PER_TEST", "1") }
    // debug build: clamp gas to 400k so the gas-DoS tests stay short (the release `difftest --only b` runs them)
    if std::env::var("OT_B_MAX_GAS").is_err() { std::env::set_var("OT_B_MAX_GAS", "400000") }
    let Some(r) = run_b(&default_dir()) else { eprintln!("B skipped: no fixtures, run scripts/fetch_statetests.sh"); return };
    eprintln!("B: {}", r.summary());
    for (k, (c, m)) in &r.check_fail { eprintln!("  {k}: {c}; e.g. {}", m.chars().take(300).collect::<String>()) }
    // the oracle itself and the ot_core/ot_tracker arity must be exact
    for k in ["oracle", "effect"] { assert!(!r.check_fail.contains_key(k), "{k} failed") }
    let hard: Vec<_> = r.check_fail.keys().filter(|k| !ot_difftest::treecmp::is_soft(k)).collect();
    assert!(hard.is_empty(), "hard failures: {hard:?}");
}
