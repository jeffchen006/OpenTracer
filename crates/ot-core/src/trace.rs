//! Raw trace input (geth `debug_traceTransaction` default struct logger) and
//! the parsed invocation tree that every other crate produces/consumes.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One step of `debug_traceTransaction` (struct logger).
/// Field names follow geth JSON. Stack: bottom..top, hex strings ("0x..").
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructLog {
    pub pc: u64,
    pub op: String,
    #[serde(default)]
    pub gas: u64,
    #[serde(default)]
    pub gas_cost: Option<u64>,
    pub depth: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<Vec<String>>,
    /// 32-byte words as hex without 0x (geth) — may be absent when pruned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refund: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

/// Full `debug_traceTransaction` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trace {
    #[serde(default)]
    pub gas: u64,
    #[serde(default)]
    pub failed: bool,
    #[serde(default)]
    pub return_value: String,
    pub struct_logs: Vec<StructLog>,
}

/// Transaction metadata needed to parse the root frame.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TxMeta {
    pub hash: String,
    pub from: String,
    /// None for contract creation.
    pub to: Option<String>,
    pub input: String,
    pub value: String,
    pub gas: u64,
    pub block_number: u64,
    #[serde(default)]
    pub status: Option<u64>,
}

/// Node of the invocation tree. `info` mirrors the Python `TraceTree.info`
/// dict (keys like "type", "addr", "gas", "msg.value", "funcSelector",
/// "calldata", "Selector", "structLogsStart", "structLogsEnd", "sload",
/// "sstore", "meta", "txHash", "origin", "status", "returnValue", ...).
/// Keeping it as an ordered JSON map lets us diff Rust vs Python 1:1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceTree {
    pub info: Map<String, Value>,
    pub internal_calls: Vec<TraceTree>,
}

impl TraceTree {
    pub fn new(info: Map<String, Value>) -> Self { Self { info, internal_calls: vec![] } }
    pub fn get(&self, k: &str) -> Option<&Value> { self.info.get(k) }
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a TraceTree, usize)) { self.walk_d(f, 0) }
    fn walk_d<'a>(&'a self, f: &mut impl FnMut(&'a TraceTree, usize), d: usize) {
        f(self, d);
        for c in &self.internal_calls { c.walk_d(f, d + 1) }
    }
}
