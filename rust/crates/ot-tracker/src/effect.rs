//! Stack effect of one step (pops / pushes), backed by the `ot_core` table.
//! EOF ops with immediates the struct logger does not print (DUPN, SWAPN,
//! EXCHANGE, CALLF, RETF, JUMPF) and unknown ops are inferred from the stack
//! of the next StructLog in the same frame.

use ot_core::{by_name, StructLog};

/// Number of stack words an opcode pops and pushes.
/// For DUPn the table says pops = n, pushes = n + 1 (like Python StackCarpenter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StepEffect {
    pub pops: usize,
    pub pushes: usize,
}

/// Stack height delta to the next step, when it is in the same frame and
/// both stacks are present.
fn height_delta(cur: &StructLog, next: Option<&StructLog>) -> Option<i64> {
    let n = next?;
    if n.depth != cur.depth { return None }
    Some(n.stack.as_ref()?.len() as i64 - cur.stack.as_ref()?.len() as i64)
}

/// Stack of `s` with top at index 0.
fn rev(s: &StructLog) -> Option<Vec<&str>> {
    Some(s.stack.as_ref()?.iter().rev().map(|x| x.as_str()).collect())
}

/// Infer the DUPN immediate: index i (0 = top) with cur[i] == next top.
pub(crate) fn infer_dupn(cur: &StructLog, next: Option<&StructLog>) -> Option<usize> {
    let n = next?;
    if n.depth != cur.depth { return None }
    let (c, nx) = (rev(cur)?, rev(n)?);
    if nx.len() != c.len() + 1 { return None }
    let top = nx[0];
    // prefer the smallest index whose remaining stack matches
    (0..c.len()).find(|&i| c[i] == top)
}

/// Infer the SWAPN/EXCHANGE positions: indices (0 = top) that differ between
/// cur and next (same height).
pub(crate) fn infer_swapped(cur: &StructLog, next: Option<&StructLog>) -> Option<(usize, usize)> {
    let n = next?;
    if n.depth != cur.depth { return None }
    let (c, nx) = (rev(cur)?, rev(n)?);
    if nx.len() != c.len() { return None }
    let diff: Vec<usize> = (0..c.len()).filter(|&i| c[i] != nx[i]).collect();
    match diff.as_slice() {
        [a, b] if c[*a] == nx[*b] && c[*b] == nx[*a] => Some((*a, *b)),
        _ => None,
    }
}

/// Stack effect of `cur`. `next` is the following StructLog (used only for
/// opcodes whose arity is not in the table).
pub fn step_effect(cur: &StructLog, next: Option<&StructLog>) -> StepEffect {
    // geth: an inactive op is printed by mnemonic with error "invalid opcode: X"
    if ot_core::fork::is_invalid_opcode_step(cur) { return StepEffect::default() }
    let info = by_name(&cur.op);
    let by_delta = || match height_delta(cur, next) {
        Some(d) if d >= 0 => StepEffect { pops: 0, pushes: d as usize },
        Some(d) => StepEffect { pops: (-d) as usize, pushes: 0 },
        None => StepEffect::default(),
    };
    let Some(info) = info else { return by_delta() };
    match info.name {
        "DUPN" => match infer_dupn(cur, next) {
            Some(i) => StepEffect { pops: i + 1, pushes: i + 2 },
            None => StepEffect { pops: 0, pushes: 1 },
        },
        "SWAPN" | "EXCHANGE" => match infer_swapped(cur, next) {
            Some((_, b)) => StepEffect { pops: b + 1, pushes: b + 1 },
            None => StepEffect::default(),
        },
        "CALLF" | "RETF" | "JUMPF" => by_delta(),
        _ => StepEffect { pops: info.inputs as usize, pushes: info.outputs as usize },
    }
}

/// `step_effect` under an EVM version: an opcode undefined at `fork`
/// executes as INVALID (no pops, no pushes).
pub fn step_effect_at(cur: &StructLog, next: Option<&StructLog>, fork: ot_core::Fork) -> StepEffect {
    match by_name(&cur.op) {
        Some(o) if !ot_core::fork::is_active(o, fork) => StepEffect::default(),
        _ => step_effect(cur, next),
    }
}
