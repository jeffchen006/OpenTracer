//! Port of `fetchPackage/fetchTrace.py::fetcher.pruneStructLog`.

use crate::carpenter::StackCarpenter;
use ot_core::StructLog;

const KEEP_MEM_OP: &[&str] = &[
    "RETURN", "REVERT", "KECCAK256", "SHA3", "CODECOPY", "EXTCODECOPY", "RETURNDATACOPY",
    "CREATE", "CREATE2", "CALL", "CALLCODE", "STATICCALL", "DELEGATECALL",
    "STOP", "SELFDESTRUCT", "INVALID",
    // Rust additions (EOF): calls/creates that read memory
    "EXTCALL", "EXTDELEGATECALL", "EXTSTATICCALL", "EOFCREATE", "RETURNCONTRACT",
];
const KEEP_MEM_LAST: &[&str] = &[
    "CALLDATACOPY", "CODECOPY", "EXTCODECOPY", "RETURNDATACOPY",
    "CALL", "CALLCODE", "STATICCALL", "DELEGATECALL",
    // Rust additions
    "MCOPY", "DATACOPY", "EXTCALL", "EXTDELEGATECALL", "EXTSTATICCALL",
];

/// Python `pruneStructLog(structLog, lastOpcode, FullTrace)`.
/// Removes `gasCost`, keeps only the stack words used by this op or produced
/// by the last op, converts decimal stack words to hex, and drops memory
/// unless this op or the last op needs it.
/// Like Python, a needed length of 0 keeps the whole stack (`del s[:-0]`).
pub fn prune_struct_log(sl: &StructLog, last_op: Option<&str>, full: bool) -> StructLog {
    let mut s = sl.clone();
    if !full {
        s.gas_cost = None;
        let c = StackCarpenter;
        let len1 = c.opcode2_input_stack_length(&s.op);
        let len2 = last_op.map(|o| c.opcode2_output_stack_length(o)).unwrap_or(0);
        let need = len1.max(len2);
        if let Some(st) = s.stack.as_mut() {
            if need > 0 && st.len() > need {
                st.drain(..st.len() - need);
            }
            for w in st.iter_mut() {
                if !w.starts_with("0x") {
                    *w = ot_core::hex::norm(w);
                }
            }
        }
    }
    let keep = KEEP_MEM_OP.contains(&s.op.as_str()) || last_op.map_or(false, |l| KEEP_MEM_LAST.contains(&l));
    if !keep {
        s.memory = None;
    }
    s
}

/// Python `fetcher.cookResult(result, FullTrace)`: prune every StructLog,
/// passing the last opcode seen at the same depth.
pub fn cook_result(mut trace: ot_core::Trace, full: bool) -> ot_core::Trace {
    let mut last: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    for sl in trace.struct_logs.iter_mut() {
        let p = prune_struct_log(sl, last.get(&sl.depth).map(|s| s.as_str()), full);
        last.insert(p.depth, p.op.clone());
        *sl = p;
    }
    trace
}
