//! Oracle A2 checks on fuzzed programs (see [`crate::fuzz`]).
//!
//! Per case:
//! * `oracle`: the struct logs and the revm call tree agree with each other
//!   (sanity check of [`crate::oracle::GethInspector`]).
//! * `effect`: `ot_tracker::step_effect` == observed stack delta for every
//!   non-failing step with a next step in the same frame.
//! * `tracker`: `ot_tracker::Tracker` stack height == real stack height after each step.
//! * `parser`: `ot_parser::parse` tree == revm tree (see [`crate::treecmp`]).
//! * `prune`: parse of `prune_struct_log`-pruned logs == parse of full logs.

use crate::oracle::{run, GtCall, Run};
use ot_core::StructLog;
use revm::primitives::hardfork::SpecId;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default)]
pub struct CaseReport {
    pub seed: u64,
    pub steps: usize,
    pub frames: usize,
    pub max_depth: u64,
    pub ops: Vec<String>,
    /// check name -> first failure message
    pub failures: Vec<(String, String)>,
}

/// For every step, index of the next step in the same frame (None: frame ends).
pub fn next_in_frame(logs: &[StructLog]) -> Vec<Option<usize>> {
    let mut next = vec![None; logs.len()];
    // last open index per depth
    let mut open: Vec<Option<usize>> = vec![];
    for (i, l) in logs.iter().enumerate() {
        let d = l.depth as usize;
        if open.len() < d + 1 { open.resize(d + 1, None) }
        // stepping back up closes deeper frames
        for k in d + 1..open.len() { open[k] = None }
        if let Some(p) = open[d] { next[p] = Some(i) }
        open[d] = Some(i);
    }
    next
}

/// Consistency of the revm tree with the struct logs.
pub fn check_oracle(r: &Run) -> Result<(), String> {
    let logs = &r.trace.struct_logs;
    let mut err = None;
    r.root.walk(&mut |f: &GtCall, _| {
        if err.is_some() { return }
        if let Some(o) = f.opened_at {
            let op = &logs[o].op;
            let ok = match f.kind.as_str() {
                "call" => op == "CALL", "callcode" => op == "CALLCODE", "delegatecall" => op == "DELEGATECALL",
                "staticcall" => op == "STATICCALL", "create" => op == "CREATE", "create2" => op == "CREATE2", _ => false,
            };
            if !ok { err = Some(format!("frame {:?} opened at step {o} op {op}", f.kind)); return }
            if let Some(fs) = f.first_step {
                if fs != o + 1 || logs[fs].depth != logs[o].depth + 1 || logs[fs].pc != 0 {
                    err = Some(format!("frame first step {fs} not right after opener {o}"));
                }
            }
        }
        for c in &f.children { if c.depth != f.depth + 1 { err = Some("child depth".into()) } }
    });
    match err { Some(e) => Err(e), None => Ok(()) }
}

/// step_effect vs observed delta.
pub fn check_effect(logs: &[StructLog], next: &[Option<usize>]) -> Result<usize, String> {
    let mut n = 0;
    for (i, l) in logs.iter().enumerate() {
        if l.error.is_some() { continue }
        let Some(j) = next[i] else { continue };
        let e = ot_tracker::step_effect(l, Some(&logs[j]));
        let obs = logs[j].stack.as_ref().unwrap().len() as i64 - l.stack.as_ref().unwrap().len() as i64;
        if e.pushes as i64 - e.pops as i64 != obs {
            return Err(format!("step {i} {} pc {}: step_effect {:?} but observed delta {obs}", l.op, l.pc, e));
        }
        n += 1;
    }
    Ok(n)
}

/// Tracker stack height == real height, frame by frame.
pub fn check_tracker(r: &Run, next: &[Option<usize>]) -> Result<usize, String> {
    let logs = &r.trace.struct_logs;
    let mut checked = 0;
    let mut frames = vec![];
    r.root.walk(&mut |f: &GtCall, _| frames.push((f.first_step, f.target.clone().unwrap_or_default())));
    for (first, addr) in frames {
        let Some(mut i) = first else { continue };
        let mut t = ot_tracker::Tracker::new(&addr);
        loop {
            let nx = next[i];
            if logs[i].error.is_some() { break }
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                t.step(&logs[i], nx.map(|j| &logs[j]));
                t.stack().len()
            }));
            let h = match res { Ok(h) => h, Err(e) => return Err(format!("Tracker panicked at step {i} {}: {}", logs[i].op, panic_msg(&e))) };
            let Some(j) = nx else { break };
            let real = logs[j].stack.as_ref().unwrap().len();
            if h != real {
                return Err(format!("step {i} {} pc {} (frame {addr}): tracker height {h}, real {real}", logs[i].op, logs[i].pc));
            }
            checked += 1;
            i = j;
        }
    }
    Ok(checked)
}

pub fn panic_msg(e: &Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
}

/// Python-style pruning of a full trace (fetcher.cookResult with FullTrace=False:
/// last opcode tracked per depth).
pub fn prune_trace(t: &ot_core::Trace) -> ot_core::Trace { ot_tracker::prune::cook_result(t.clone(), false) }

/// Multi-fork A2 case: generated for `gen_fork` (None: may use newer opcodes), executed
/// under `spec` with real block params of that fork; parser/tracker get the fork; plus
/// `EvmEnv::detect` must give exactly the fork from (chain 1, block, timestamp, trace) and
/// the trace heuristic must not exceed it.
pub fn check_case_fork(seed: u64, spec: SpecId, gen_fork: Option<ot_core::Fork>, old_geth_names: bool) -> CaseReport {
    let fork = crate::forks::fork_of(spec);
    let case = crate::fuzz::gen_case_for(seed, gen_fork);
    let mut bp = crate::forks::block_for(fork);
    bp.old_geth_names = old_geth_names;
    let r = crate::oracle::run_with(&case.world, &case.tx, spec, &bp);
    if r.truncated { return CaseReport { seed, ..Default::default() } }
    let logs = &r.trace.struct_logs;
    let next = next_in_frame(logs);
    let mut rep = CaseReport { seed, steps: logs.len(), frames: r.root.count(), ..Default::default() };
    r.root.walk(&mut |f, _| rep.max_depth = rep.max_depth.max(f.depth));
    let mut ops: Vec<String> = logs.iter().map(|l| l.op.clone()).collect();
    ops.sort(); ops.dedup(); rep.ops = ops;
    let mut fail = |k: &str, m: String| rep.failures.push((k.into(), m));
    if let Err(e) = check_oracle(&r) { fail("oracle", e) }
    for (i, l) in logs.iter().enumerate() {
        if l.error.is_some() { continue }
        let Some(j) = next[i] else { continue };
        let e = ot_tracker::effect::step_effect_at(l, Some(&logs[j]), fork);
        let obs = logs[j].stack.as_ref().unwrap().len() as i64 - l.stack.as_ref().unwrap().len() as i64;
        if e.pushes as i64 - e.pops as i64 != obs { fail("effect_at", format!("step {i} {} @{}: {:?} vs observed {obs}", l.op, fork.as_str(), e)); break }
    }
    let env = ot_core::EvmEnv::detect(ot_core::fork::DetectInput { chain_id: Some(1), block_number: Some(bp.number), timestamp: Some(bp.timestamp), trace: Some(&r.trace), ..Default::default() });
    if env.fork != fork { fail("detect", format!("EvmEnv::detect = {} want {} ({:?})", env.fork, fork, env.warnings)) }
    let tmin = ot_core::fork::min_fork_from_trace(&r.trace);
    if tmin > fork { fail("detect.trace_min", format!("min_fork_from_trace = {tmin} > {fork}")) }
    if let Err(e) = check_tracker_env(&r, &next, &env) { fail("tracker", e) }
    for (k, m) in crate::treecmp::check_parser_with(&r, Some(&env)) { fail(&k, m) }
    rep
}

fn check_tracker_env(r: &Run, next: &[Option<usize>], env: &ot_core::EvmEnv) -> Result<usize, String> {
    let logs = &r.trace.struct_logs;
    let mut checked = 0;
    let mut frames = vec![];
    r.root.walk(&mut |f: &GtCall, _| frames.push((f.first_step, f.target.clone().unwrap_or_default())));
    for (first, addr) in frames {
        let Some(mut i) = first else { continue };
        let mut t = ot_tracker::Tracker::with_env(&addr, env);
        loop {
            if logs[i].error.is_some() { break }
            let nx = next[i];
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { t.step(&logs[i], nx.map(|j| &logs[j])); t.stack().len() }));
            let h = res.map_err(|e| format!("Tracker panicked at step {i} {}: {}", logs[i].op, panic_msg(&e)))?;
            let Some(j) = nx else { break };
            let real = logs[j].stack.as_ref().unwrap().len();
            if h != real { return Err(format!("step {i} {} @{}: tracker height {h}, real {real}", logs[i].op, env.fork)) }
            checked += 1;
            i = j;
        }
    }
    Ok(checked)
}

/// Run all A2 checks for one seed.
pub fn check_case(seed: u64, spec: SpecId) -> CaseReport {
    let case = crate::fuzz::gen_case(seed);
    let r = run(&case.world, &case.tx, spec);
    if r.truncated { return CaseReport { seed, ..Default::default() } }
    let logs = &r.trace.struct_logs;
    let next = next_in_frame(logs);
    let mut rep = CaseReport { seed, steps: logs.len(), frames: r.root.count(), ..Default::default() };
    r.root.walk(&mut |f, _| rep.max_depth = rep.max_depth.max(f.depth));
    let mut ops: Vec<String> = logs.iter().map(|l| l.op.clone()).collect();
    ops.sort(); ops.dedup(); rep.ops = ops;
    let mut fail = |k: &str, m: String| rep.failures.push((k.into(), m));
    if let Err(e) = check_oracle(&r) { fail("oracle", e) }
    if let Err(e) = check_effect(logs, &next) { fail("effect", e) }
    if let Err(e) = check_tracker(&r, &next) { fail("tracker", e) }
    for (k, m) in crate::treecmp::check_parser(&r) { fail(&k, m) }
    rep
}
