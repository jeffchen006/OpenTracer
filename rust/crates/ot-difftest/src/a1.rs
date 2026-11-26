//! Oracle A1: execute every byte 0x00..=0xff under several forks and compare
//! the observed stack behaviour with the `ot_core` opcode table.
//!
//! For each (fork, byte) we run two programs:
//! * `full`: 40 zero words on the stack, then the opcode (+ zero immediates), then STOP.
//!   Observed delta = stack height at the next step of the same frame (or at
//!   step_end for terminating ops) minus height before the op.
//! * `underflow`: exactly `inputs - 1` words, then the opcode: must halt with
//!   StackUnderflow; with `inputs` words it must not underflow.

use crate::oracle::{run, Account, Tx};
use revm::primitives::{address, hardfork::SpecId, Address, U256};
use serde::Serialize;

pub const TARGET: Address = address!("00000000000000000000000000000000000c0de0");
pub const SENDER: Address = address!("00000000000000000000000000000000000ca11e");

pub const SPECS: [(&str, SpecId); 4] =
    [("Cancun", SpecId::CANCUN), ("Prague", SpecId::PRAGUE), ("Osaka", SpecId::OSAKA), ("Amsterdam", SpecId::AMSTERDAM)];

#[derive(Debug, Clone, Serialize)]
pub struct A1Row {
    pub fork: &'static str,
    pub byte: u8,
    pub ot_name: Option<&'static str>,
    /// revm executed it (did not halt with OpcodeNotFound / NotActivated).
    pub revm_defined: bool,
    pub halt: Option<String>,
    pub observed_delta: Option<i64>,
    pub expected_delta: Option<i64>,
    /// Smallest stack height that does not underflow, as observed (None: not measured).
    pub observed_min_inputs: Option<u8>,
    pub terminates_observed: bool,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verdict {
    /// ot_core matches revm.
    Pass,
    /// undefined in both.
    PassUndefined,
    /// ot_core knows it, revm does not execute it in this fork (fork not active / EOF).
    NotActiveInFork,
    /// revm executes it but ot_core has no entry: BUG in ot_core.
    MissingInTable,
    /// arity / terminates mismatch: BUG in ot_core.
    Mismatch,
}

pub fn world(code: Vec<u8>) -> Vec<Account> {
    vec![
        Account { address: SENDER, balance: U256::from(10u128.pow(24)), ..Default::default() },
        Account { address: TARGET, balance: U256::from(10u64.pow(18)), nonce: 1, code, storage: vec![] },
    ]
}

fn imm_len(b: u8) -> usize {
    match b {
        0x60..=0x7f => (b - 0x5f) as usize,
        0xe6..=0xe8 => 1,
        _ => ot_core::by_byte(b).map(|o| o.immediate as usize).unwrap_or(0),
    }
}

/// Program: `n` stack words, then op `b` with zero immediates, then STOP (+ JUMPDEST target for JUMP/JUMPI).
pub fn program(b: u8, n: usize) -> (Vec<u8>, usize) {
    let mut c = vec![];
    for i in 0..n {
        // For JUMP the top word must be a valid JUMPDEST; patched below.
        let _ = i;
        c.extend([0x60, 0x00]);
    }
    let op_pc;
    if b == 0x56 && n >= 1 {
        // replace top push with the destination right after the op
        c.truncate(c.len() - 2);
        let dest = c.len() + 2 + 1; // PUSH1 dest | JUMP | JUMPDEST
        c.extend([0x60, dest as u8]);
        op_pc = c.len();
        c.push(0x56);
        c.push(0x5b);
        c.push(0x00);
        return (c, op_pc);
    }
    op_pc = c.len();
    c.push(b);
    c.extend(std::iter::repeat(0u8).take(imm_len(b)));
    c.push(0x00);
    (c, op_pc)
}

struct Obs { defined: bool, halt: Option<String>, delta: Option<i64>, terminates: bool }

fn observe(b: u8, n: usize, spec: SpecId) -> Obs {
    let (code, op_pc) = program(b, n);
    let tx = Tx { from: SENDER, to: Some(TARGET), value: U256::ZERO, input: vec![], gas: 5_000_000 };
    let r = run(&world(code), &tx, spec);
    let logs = &r.trace.struct_logs;
    let Some(i) = logs.iter().position(|l| l.depth == 1 && l.pc as usize == op_pc) else {
        return Obs { defined: false, halt: Some("op not reached".into()), delta: None, terminates: false };
    };
    let before = logs[i].stack.as_ref().map(|s| s.len()).unwrap_or(0) as i64;
    let halt = logs[i].error.as_ref().map(|e| e.as_str().unwrap_or("").to_string());
    let defined = !halt.as_deref().map_or(false, |h| h.starts_with("invalid opcode:"));
    let next = logs[i + 1..].iter().position(|l| l.depth == 1).map(|k| i + 1 + k);
    match (next, &halt) {
        (Some(j), None) => {
            let after = logs[j].stack.as_ref().map(|s| s.len()).unwrap_or(0) as i64;
            Obs { defined, halt, delta: Some(after - before), terminates: false }
        }
        (None, None) => Obs { defined, halt, delta: Some(r.stack_len_after[i] as i64 - before), terminates: true },
        (_, Some(_)) => Obs { defined, halt, delta: None, terminates: true },
    }
}

/// Run A1 for every byte under every spec in [`SPECS`].
pub fn run_a1() -> Vec<A1Row> {
    let mut rows = vec![];
    for (fork, spec) in SPECS {
        for b in 0..=255u8 {
            rows.push(check_byte(fork, spec, b));
        }
    }
    rows
}

pub fn check_byte(fork: &'static str, spec: SpecId, b: u8) -> A1Row {
    let info = ot_core::by_byte(b);
    // EIP-8024 immediates decode to n >= 17 (revm: 0x00 -> 145), so give those ops a deep stack.
    let full = observe(b, if (0xe6..=0xe8).contains(&b) { 300 } else { 40 }, spec);
    let expected_delta = info.map(|o| o.outputs as i64 - o.inputs as i64);
    let mut row = A1Row {
        fork, byte: b, ot_name: info.map(|o| o.name), revm_defined: full.defined, halt: full.halt.clone(),
        observed_delta: full.delta, expected_delta, observed_min_inputs: None,
        terminates_observed: full.terminates, verdict: Verdict::Pass,
    };
    // INVALID (0xfe) is "defined" as designated-invalid in both.
    if b == 0xfe {
        row.verdict = if info.is_some() && full.halt.as_deref() == Some("invalid opcode: INVALID") { Verdict::Pass } else { Verdict::Mismatch };
        return row;
    }
    row.verdict = match (info, full.defined) {
        (None, false) => Verdict::PassUndefined,
        (Some(_), false) => Verdict::NotActiveInFork,
        (None, true) => Verdict::MissingInTable,
        (Some(o), true) => {
            // minimum stack: n = inputs - 1 must underflow, n = inputs must not.
            let mut ok = full.delta == expected_delta && full.terminates == o.terminates;
            if (0xe6..=0xe8).contains(&b) {
                // DUPN/SWAPN/EXCHANGE (EIP-8024): arity depends on the immediate; ot_core stores the net effect only.
            } else if o.inputs > 0 {
                let lo = observe(b, o.inputs as usize - 1, spec);
                let hi = observe(b, o.inputs as usize, spec);
                let under = |x: &Obs| x.halt.as_deref().map_or(false, crate::oracle::is_underflow);
                row.observed_min_inputs = if under(&lo) && !under(&hi) { Some(o.inputs) } else { None };
                ok &= row.observed_min_inputs == Some(o.inputs);
            } else {
                let z = observe(b, 0, spec);
                ok &= !z.halt.as_deref().map_or(false, crate::oracle::is_underflow);
                row.observed_min_inputs = Some(0);
            }
            if ok { Verdict::Pass } else { Verdict::Mismatch }
        }
    };
    row
}

/// Bytes with a verdict that is a real bug.
pub fn failures(rows: &[A1Row]) -> Vec<&A1Row> {
    rows.iter().filter(|r| matches!(r.verdict, Verdict::Mismatch | Verdict::MissingInTable)).collect()
}

/// (revm executes `b` under `spec`, halt reason) with `n` zero words on the stack.
pub fn observe_pub(b: u8, n: usize, spec: SpecId) -> (bool, Option<String>) {
    let o = observe(b, n, spec);
    (o.defined, o.halt)
}
