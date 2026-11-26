//! Port of `TraceTree.decodeABIStorage(structLogs)` (traceTree.py).
//! Part 1 decodes the ABI from Etherscan ABIs held in [`ParseCtx::abis`];
//! part 2 decodes storage keys with `ot-tracker` SHA3 preimages
//! (feature `tracking`; without it keys stay raw).

use ot_core::{Trace, TraceTree};
use serde_json::{json, Value};

use crate::decoder::{py_slice, Decoder};
use crate::functions::spec_from_signature;
use crate::ParseCtx;

fn s<'a>(t: &'a TraceTree, k: &str) -> Option<&'a str> { t.info.get(k).and_then(Value::as_str) }

fn as_i64(v: Option<&Value>) -> Option<i64> {
    v.and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
}

pub(crate) fn decode_abi_storage_node(t: &mut TraceTree, trace: &Trace, ctx: &ParseCtx) {
    if t.info.contains_key("meta") {
        for c in &mut t.internal_calls { decode_abi_storage_node(c, trace, ctx) }
        return;
    }
    let d = Decoder;
    // ---- part 1: ABI ----
    let mut sel = s(t, "funcSelector").unwrap_or("").to_string();
    if sel.is_empty() {
        if let Some(raw) = s(t, "Raw calldata") { sel = format!("0x{}", py_slice(raw, 0, 8).to_lowercase()) }
    }
    let addr = s(t, "addr").unwrap_or("").to_string();
    let map = ctx.abi_func_sig_map(&addr);
    let calldata = s(t, "Raw calldata").or_else(|| s(t, "calldata")).unwrap_or("").to_string();
    let raw_ret = s(t, "Raw returnvalue").unwrap_or("").to_string();
    if let Some(spec) = map.get(&sel) {
        t.info.insert("name".into(), json!(spec.0));
        // Python lets a decode error propagate (crash); we keep the raw hex.
        let cd = d.decode_simple_abi(&spec.1, py_slice(&calldata, 8, usize::MAX))
            .map(Value::Array).unwrap_or_else(|_| json!(py_slice(&calldata, 8, usize::MAX)));
        t.info.insert("decoded calldata".into(), cd);
        let rd = d.decode_simple_abi(&spec.2, &raw_ret).map(Value::Array).unwrap_or_else(|_| json!(raw_ret));
        t.info.insert("decoded returnvalue".into(), rd);
    } else if let Some(spec) = ctx.extended.then(|| ctx.selectors.get(&sel).and_then(|sig| spec_from_signature(sig))).flatten() {
        // extension: 4byte/openchain text signature for unverified contracts
        t.info.insert("name".into(), json!(spec.0));
        if let Ok(v) = d.decode_simple_abi(&spec.1, py_slice(&calldata, 8, usize::MAX)) {
            t.info.insert("decoded calldata".into(), Value::Array(v));
            t.info.insert("decoded returnvalue".into(), json!(raw_ret));
        }
    } else {
        t.info.insert("name".into(), json!("fallback"));
    }

    // ---- part 2: storage ----
    let sl = &trace.struct_logs;
    let (start, end) = if s(t, "type") == Some("firstCall") {
        (0usize, sl.len())
    } else {
        let st = as_i64(t.info.get("structLogsStart")).unwrap_or(0).max(0) as usize;
        let en = as_i64(t.info.get("structLogsEnd")).map(|e| e.max(0) as usize).unwrap_or(sl.len());
        (st, en.min(sl.len()))
    };
    let ranges: Vec<(i64, i64)> = t.internal_calls.iter()
        .filter_map(|c| Some((as_i64(c.info.get("structLogsStart"))?, as_i64(c.info.get("structLogsEnd"))?)))
        .collect();
    let preimage = track_preimages(&addr, t, trace, start, end, &ranges, ctx);

    let mut decoded = vec![];
    if let Some(Value::Array(list)) = t.info.get("sload/sstore") {
        for e in list {
            let key = e.get(1).and_then(Value::as_str).unwrap_or("");
            let mut e2 = e.clone();
            if let Some((a, b)) = preimage(key) {
                if let Some(arr) = e2.as_array_mut() { arr[1] = json!([a, b]); }
            }
            decoded.push(e2);
        }
    }
    t.info.insert("sload/sstore_decoded".into(), Value::Array(decoded));
    for c in &mut t.internal_calls { decode_abi_storage_node(c, trace, ctx) }
}

type Lookup = Box<dyn Fn(&str) -> Option<(String, String)>>;

#[cfg(feature = "tracking")]
fn track_preimages(addr: &str, t: &TraceTree, trace: &Trace, start: usize, end: usize, ranges: &[(i64, i64)], ctx: &ParseCtx) -> Lookup {
    let sl = &trace.struct_logs;
    let Some(depth) = sl.get(start + 1).map(|x| x.depth) else { return Box::new(|_| None) };
    let mut tr = ot_tracker::Tracker::new(addr);
    tr.python_quirks = !ctx.extended; // exact Python precompile/BALANCE behaviour
    tr.is_vyper = ctx.vyper.contains(&addr.to_lowercase());
    for ii in start..end.saturating_sub(1) {
        let i = ii as i64;
        if ranges.iter().any(|&(a, b)| i >= a && i <= b) { continue }
        if sl[ii].depth == depth && sl[ii + 1].depth == depth {
            tr.stack_track(&sl[ii], Some(&sl[ii + 1]), Some(&t.info));
        }
    }
    let pre: std::collections::HashMap<String, (String, String)> =
        tr.preimage.iter().map(|(k, p)| (k.clone(), (p.1.clone(), p.2.clone()))).collect();
    // Python looks up the raw stack word only, so a slot hash with a leading 0 nibble
    // ("0xd0d5..." vs preimage key "0x0d0d5...") is never decoded. [ext] also tries the padded form.
    let ext = ctx.extended;
    Box::new(move |key: &str| {
        pre.get(key).cloned().or_else(|| if ext { pre.get(&format!("0x{}", ot_core::hex::pad64(key))).cloned() } else { None })
    })
}

#[cfg(not(feature = "tracking"))]
fn track_preimages(_: &str, _: &TraceTree, _: &Trace, _: usize, _: usize, _: &[(i64, i64)], _: &ParseCtx) -> Lookup {
    Box::new(|_| None)
}
