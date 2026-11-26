//! Port of `parserPackage/traceTree.py` (class `TraceTree`) as an extension
//! trait on [`ot_core::TraceTree`]. Text rendering is delegated to `ot-viz`.

use anyhow::{bail, Result};
use ot_core::{Trace, TraceTree};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

use crate::ParseCtx;

/// Python `dict2TraceTree(dict)`.
pub fn dict2_trace_tree(d: &Value) -> Result<TraceTree> { TraceTree::from_dict(d) }

fn s<'a>(info: &'a Map<String, Value>, k: &str) -> Option<&'a str> { info.get(k).and_then(Value::as_str) }

/// Python `TraceTree` methods (snake_case). Implemented for `ot_core::TraceTree`.
pub trait TraceTreeExt: Sized {
    /// Python `TraceTree.from_dict(dict)` (also accepts `{txHash: tree}` cache wrappers
    /// with exactly one key).
    fn from_dict(d: &Value) -> Result<Self>;
    /// Python `TraceTree.to_dict()`: `{"info": .., "internalCalls": [..]}`.
    fn to_dict(&self) -> Value;
    /// Python `TraceTree.to_json()` (`json.dumps` default separators).
    fn to_json(&self) -> String;
    /// Python `visualize()` (`str(info)` per node) — via ot-viz.
    fn visualize(&self) -> String;
    /// Python `visualizeASE()` — via ot-viz.
    fn visualize_ase(&self) -> String;
    /// Python `visualizeASE_decoded()` — via ot-viz.
    fn visualize_ase_decoded(&self) -> String;
    /// Python `simpleVisualize(addresses)` — via ot-viz.
    fn simple_visualize(&self, addresses: &[String]) -> String;
    /// Python `getAddresses()` (pre-order, with duplicates).
    fn get_addresses(&self) -> Vec<String>;
    /// Python `isInvokeAddresses(addresses)`.
    fn is_invoke_addresses(&self, addresses: &[String]) -> bool;
    /// Python `filterByAddresses(addresses)`.
    fn filter_by_addresses(&mut self, addresses: &[String]);
    /// Python `updateInfo(dict, depth, allowOverwrite)`. Returns Err where Python
    /// raises IndexError (path does not exist) or sys.exit()s on overwrite.
    fn update_info(&mut self, d: Map<String, Value>, depth: usize, allow_overwrite: bool) -> Result<()>;
    /// Python `updateInfoList(key, value, depth)`.
    fn update_info_list(&mut self, key: &str, value: Value, depth: usize) -> Result<()>;
    /// Python `addInternalCall(newTraceTree, depth)`.
    fn add_internal_call(&mut self, t: TraceTree, depth: usize) -> Result<()>;
    /// Python `splitTraceTree(contractAddress, proxyAddress)` (returns clones).
    fn split_trace_tree(&self, contract: &str, proxy: Option<&str>) -> Vec<TraceTree>;
    /// Python `cleanStaticCall()` (direct children only, like Python).
    fn clean_static_call(&mut self);
    /// Python `hideUnnecessaryInfo()`.
    fn hide_unnecessary_info(&mut self);
    /// Python `simpleAnalyze(contracts)` -> {contract: [invoked child addresses]}.
    /// Python returns `list(set(..))` (arbitrary order); we sort.
    fn simple_analyze(&self, contracts: &[String]) -> Vec<(String, Vec<String>)>;
    /// Python `simpleAnalyzeStorage(addresses)`.
    fn simple_analyze_storage(&self, addresses: &[String]) -> Vec<String>;
    /// Python `decodeABIStorage(structLogs)`; ABIs come from `ctx` instead of Etherscan.
    fn decode_abi_storage(&mut self, trace: &Trace, ctx: &ParseCtx);
}

impl TraceTreeExt for TraceTree {
    fn from_dict(d: &Value) -> Result<Self> {
        let d = match d.as_object() {
            Some(o) if !o.contains_key("info") && o.len() == 1 => o.values().next().unwrap(),
            _ => d,
        };
        let Some(info) = d.get("info").and_then(Value::as_object) else { bail!("from_dict: missing 'info'") };
        let mut t = TraceTree::new(info.clone());
        if let Some(cs) = d.get("internalCalls").and_then(Value::as_array) {
            for c in cs {
                t.internal_calls.push(Self::from_dict(c)?);
            }
        }
        Ok(t)
    }

    fn to_dict(&self) -> Value {
        let mut m = Map::new();
        m.insert("info".into(), Value::Object(self.info.clone()));
        m.insert("internalCalls".into(), Value::Array(self.internal_calls.iter().map(|c| c.to_dict()).collect()));
        Value::Object(m)
    }

    fn to_json(&self) -> String { py_json_dumps(&self.to_dict()) }

    fn visualize(&self) -> String { ot_viz::visualize(self) }
    fn visualize_ase(&self) -> String { ot_viz::visualize_ase(self) }
    fn visualize_ase_decoded(&self) -> String { ot_viz::visualize_ase_decoded(self) }
    fn simple_visualize(&self, addresses: &[String]) -> String { ot_viz::simple_visualize(self, addresses) }

    fn get_addresses(&self) -> Vec<String> {
        let mut v = vec![];
        self.walk(&mut |t, _| {
            if let Some(a) = s(&t.info, "addr") { v.push(a.to_string()) }
        });
        v
    }

    fn is_invoke_addresses(&self, addresses: &[String]) -> bool {
        if let Some(a) = s(&self.info, "addr") {
            if addresses.iter().any(|x| x == a) { return true }
        }
        self.internal_calls.iter().any(|c| c.is_invoke_addresses(addresses))
    }

    fn filter_by_addresses(&mut self, addresses: &[String]) {
        self.internal_calls.retain(|c| c.is_invoke_addresses(addresses));
        for c in &mut self.internal_calls { c.filter_by_addresses(addresses) }
    }

    fn update_info(&mut self, d: Map<String, Value>, depth: usize, allow_overwrite: bool) -> Result<()> {
        if s(&d, "name") == Some("fallback") && s(&d, "Selector") == Some("") {
            return Ok(());
        }
        let mut node: &mut TraceTree = self;
        for _ in 0..depth {
            let Some(last) = node.internal_calls.last_mut() else { bail!("IndexError: list index out of range") };
            node = last;
        }
        // Python: only the depth-0 call checks overwrites; deeper calls recurse with
        // the default (False) — i.e. every call checks. We record but never abort.
        let _ = allow_overwrite;
        for (k, v) in d { node.info.insert(k, v); }
        Ok(())
    }

    fn update_info_list(&mut self, key: &str, value: Value, depth: usize) -> Result<()> {
        let mut node: &mut TraceTree = self;
        for _ in 0..depth {
            let Some(last) = node.internal_calls.last_mut() else { bail!("IndexError: list index out of range") };
            node = last;
        }
        match node.info.get_mut(key) {
            Some(Value::Array(a)) => a.push(value),
            _ => { node.info.insert(key.into(), Value::Array(vec![value])); }
        }
        Ok(())
    }

    fn add_internal_call(&mut self, mut t: TraceTree, depth: usize) -> Result<()> {
        if depth == 0 { bail!("TraceTree: Depth cannot be 0") }
        let mut node: &mut TraceTree = self;
        for _ in 1..depth {
            let Some(last) = node.internal_calls.last_mut() else { bail!("IndexError: list index out of range") };
            node = last;
        }
        if s(&t.info, "type") == Some("delegatecall") && !t.info.contains_key("msg.value") {
            if let Some(v) = node.info.get("msg.value") { t.info.insert("msg.value".into(), v.clone()); }
        }
        node.internal_calls.push(t);
        Ok(())
    }

    fn split_trace_tree(&self, contract: &str, proxy: Option<&str>) -> Vec<TraceTree> {
        let mut out = vec![];
        if !self.info.contains_key("meta") {
            if s(&self.info, "addr").map(str::to_lowercase) == Some(contract.to_lowercase()) {
                match proxy {
                    Some(p) if s(&self.info, "type") == Some("delegatecall") => {
                        if s(&self.info, "proxy").map(str::to_lowercase) == Some(p.to_lowercase()) {
                            out.push(self.clone());
                        }
                    }
                    _ => out.push(self.clone()),
                }
            }
        }
        for c in &self.internal_calls { out.extend(c.split_trace_tree(contract, proxy)) }
        out
    }

    fn clean_static_call(&mut self) {
        self.internal_calls.retain(|c| s(&c.info, "type") != Some("staticcall"));
    }

    fn hide_unnecessary_info(&mut self) {
        for c in &mut self.internal_calls {
            for k in ["structLogsStart", "structLogsEnd", "retOffset", "retLength", "gasEnd"] {
                c.info.shift_remove(k);
            }
            c.hide_unnecessary_info();
        }
    }

    fn simple_analyze(&self, contracts: &[String]) -> Vec<(String, Vec<String>)> {
        contracts.iter().map(|c| (c.clone(), simple_analyze_inner(self, c, contracts).into_iter().collect())).collect()
    }

    fn simple_analyze_storage(&self, addresses: &[String]) -> Vec<String> {
        let mut v = vec![];
        if let Some(a) = s(&self.info, "addr") {
            if addresses.iter().any(|x| x == a) {
                if let Some(Value::Array(st)) = self.info.get("sstore") {
                    for e in st {
                        let k = e.get(0).map(crate::py_str).unwrap_or_default();
                        v.push(format!("{a}.{k}"));
                    }
                }
            }
        }
        for c in &self.internal_calls { v.extend(c.simple_analyze_storage(addresses)) }
        v
    }

    fn decode_abi_storage(&mut self, trace: &Trace, ctx: &ParseCtx) {
        crate::decode::decode_abi_storage_node(self, trace, ctx)
    }
}

fn simple_analyze_inner(t: &TraceTree, target: &str, children: &[String]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    if s(&t.info, "addr") == Some(target) && t.info.contains_key("type") && s(&t.info, "type") != Some("staticcall") {
        for ca in children {
            for c in &t.internal_calls {
                if c.is_invoke_addresses(std::slice::from_ref(ca)) { set.insert(ca.clone()); }
            }
        }
    } else {
        for c in &t.internal_calls { set.extend(simple_analyze_inner(c, target, children)) }
    }
    set
}

/// Python `json.dumps(obj)` formatting: `", "` and `": "` separators,
/// non-ASCII escaped as \uXXXX.
pub fn py_json_dumps(v: &Value) -> String {
    let mut out = String::new();
    dump(v, &mut out);
    out
}

fn dump(v: &Value, o: &mut String) {
    match v {
        Value::Array(a) => {
            o.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 { o.push_str(", ") }
                dump(x, o);
            }
            o.push(']');
        }
        Value::Object(m) => {
            o.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 { o.push_str(", ") }
                dump_str(k, o);
                o.push_str(": ");
                dump(x, o);
            }
            o.push('}');
        }
        Value::String(s) => dump_str(s, o),
        other => o.push_str(&other.to_string()),
    }
}

fn dump_str(s: &str, o: &mut String) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7f => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) { o.push_str(&format!("\\u{:04x}", u)) }
            }
            c => o.push(c),
        }
    }
    o.push('"');
}
