//! Port of `VmtraceParser.track(contractAddress, traceTree, locator, trace)`.

use anyhow::Result;
use ot_core::{Trace, TraceTree};
use ot_tracker::{DataSource, Source, Tracker};
use serde_json::{json, Map, Value};

use crate::decoder::{hex_to_json_int, hex_to_u128, Decoder};
use crate::engine::py_addr;
use crate::locator::{Locator, FALLBACK, FUNCTION, SELFCALLVALUE};

fn st(t: &Trace, i: usize, k: usize) -> String {
    t.struct_logs.get(i).and_then(|s| s.stack.as_ref()).and_then(|s| s.len().checked_sub(k).map(|j| s[j].clone())).unwrap_or_default()
}
fn as_usize(v: Option<&Value>) -> Option<usize> { v.and_then(Value::as_i64).map(|x| x.max(0) as usize) }

pub(crate) fn track(contract: &str, tree: &mut TraceTree, loc: &Locator, trace: &Trace, python_quirks: bool) -> Result<Vec<DataSource>> {
    let sl = &trace.struct_logs;
    let mut out: Vec<DataSource> = vec![];

    if loc.r#type == SELFCALLVALUE {
        // Python appends to DataSourceList before defining it (NameError); we return it.
        let ii = as_usize(tree.info.get("structLogsStart")).unwrap_or(0) + 1;
        if sl.get(ii).map(|s| s.op.as_str()) == Some("CALL") {
            let mut ds = DataSource::with(Source::Func(tree.info.clone()));
            ds.meta_data.insert("value".into(), json!(st(trace, ii, 3)));
            ds.meta_data.insert("type".into(), json!("msg.value"));
            ds.meta_data.insert("gas".into(), hex_to_json_int(&st(trace, ii, 1)).unwrap_or(Value::Null));
            out.push(ds);
        }
    }

    // handle delegate call: fallback proxy with exactly one child takes the child's spec
    for c in &mut tree.internal_calls {
        if c.info.get("name").and_then(Value::as_str) == Some("fallback") && c.internal_calls.len() == 1 {
            let ci = c.internal_calls[0].info.clone();
            for k in ["name", "Selector", "Decoded returnvalue types", "Decoded returnvalue", "Decoded calldata types", "Decoded calldata"] {
                c.info.insert(k.into(), ci.get(k).cloned().unwrap_or(Value::Null));
            }
            c.info.insert("DelegateConverted".into(), json!(true));
        }
    }

    let breakpoints: Vec<usize> = tree.internal_calls.iter().map(|c| as_usize(c.info.get("structLogsStart")).unwrap_or(0)).collect();
    let ii_end = as_usize(tree.info.get("structLogsEnd")).unwrap_or(sl.len().saturating_sub(1)).min(sl.len().saturating_sub(1));
    let mut bpi = 0usize;
    let mut tr = Tracker::new(contract);
    tr.python_quirks = python_quirks;
    let mut ii = as_usize(tree.info.get("structLogsStart")).unwrap_or(0) + 1;
    let d = Decoder;

    while ii < ii_end + 1 {
        let pc = sl[ii].pc;
        if (loc.r#type == FUNCTION || loc.r#type == FALLBACK) && bpi < breakpoints.len() && ii == breakpoints[bpi]
            && sl[ii].op == "CALL" && sl[ii].error.is_none() {
            let gas = hex_to_json_int(&st(trace, ii, 1)).unwrap_or(Value::Null);
            let addr = py_addr(&st(trace, ii, 2), true);
            let value = st(trace, ii, 3);
            let args_off = hex_to_u128(&st(trace, ii, 4)).unwrap_or(0);
            let args_len = hex_to_u128(&st(trace, ii, 5)).unwrap_or(0);
            let child = &tree.internal_calls[bpi];
            let mut info = child.info.clone();
            let gs = |k: &str, m: &Map<String, Value>| m.get(k).and_then(Value::as_str).map(str::to_string);
            if loc.r#type == FALLBACK {
                if gs("name", &info).as_deref() == Some("fallback")
                    && addr != "0x3f2d1bc6d02522dbcdb216b2e75edddafe04b16f" && addr != "0x4ef29407a8dbca2f37b7107eab54d6f2a3f2ad60" {
                    if let Some(e) = tr.stack_tracker.stack.len().checked_sub(3).map(|j| &tr.stack_tracker.stack[j]) {
                        let mut ds = e.get_interval_all();
                        ds.meta_data.insert("value".into(), json!(value));
                        ds.meta_data.insert("gas".into(), gas.clone());
                        ds.meta_data.insert("pc".into(), json!(pc));
                        out.push(ds);
                    }
                }
            } else if gs("name", &info).as_deref() == loc.func_name.as_deref()
                && loc.func_address.as_ref().map_or(true, |fa| *fa == addr) {
                let dec = info.get("Decoded calldata").and_then(Value::as_array).cloned().unwrap_or_default();
                let is_match = loc.func_para.iter().all(|(pos, v)| dec.get(*pos) == Some(v));
                if is_match {
                    let pos = loc.arg_position.unwrap_or(0);
                    let val = dec.get(pos).cloned().unwrap_or(Value::Null);
                    let types: Vec<String> = info.get("Decoded calldata types").and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                    let ty = types.get(pos).cloned();
                    if let Ok(lengths) = d.get_memory_lengths(&types, args_len.saturating_sub(4)) {
                        let a = args_off + 4 + lengths[..pos.min(lengths.len())].iter().sum::<u128>();
                        let b = args_off + 4 + lengths[..(pos + 1).min(lengths.len())].iter().sum::<u128>();
                        let mut ds = tr.memory_tracker.get_interval(a as f64, b as f64);
                        ds.meta_data.insert("value".into(), val);
                        ds.meta_data.insert("type".into(), json!(ty));
                        ds.meta_data.insert("gas".into(), gas.clone());
                        ds.meta_data.insert("pc".into(), json!(pc));
                        if child.internal_calls.len() == 1 && gs("type", &child.internal_calls[0].info).as_deref() == Some("delegatecall") {
                            info = child.internal_calls[0].info.clone();
                        }
                        let name = loc.func_name.clone().unwrap_or_default();
                        if name == "transfer" || name == "transferFrom" {
                            if let Some(v) = transfer_sstore(&info, &name) { ds.meta_data.insert("sstore".into(), v); }
                        }
                        out.push(ds);
                    }
                }
            }
        }
        if bpi < breakpoints.len() && ii == breakpoints[bpi] {
            let info = tree.internal_calls[bpi].info.clone();
            tr.track_call(&sl[ii], &info);
            ii = as_usize(info.get("structLogsEnd")).unwrap_or(ii) + 1;
            bpi += 1;
        }
        if ii >= ii_end || ii + 1 >= sl.len() {
            return Ok(out);
        }
        let err = tr.stack_track(&sl[ii], Some(&sl[ii + 1]), Some(&tree.info));
        if err == Some("Error") { return Ok(vec![]) }
        ii += 1;
    }
    Ok(out)
}

/// Python's per-token `metaData["sstore"]` heuristics for transfer/transferFrom.
fn transfer_sstore(info: &Map<String, Value>, name: &str) -> Option<Value> {
    let ss = info.get("sstore").and_then(Value::as_array);
    let addr = info.get("addr").and_then(Value::as_str).unwrap_or("");
    let n = ss.map_or(0, |s| s.len());
    let g = |i: usize| ss.and_then(|s| s.get(i)).cloned().unwrap_or(Value::Null);
    let all = |pre: Vec<Value>| { let mut v = pre; if let Some(s) = ss { v.extend(s.iter().cloned()) } Value::Array(v) };
    let tf = name == "transferFrom";
    let pick = |a: usize, b: usize| json!([name, g(a), g(b)]);
    Some(match addr {
        "0xff20817765cb7f73d4bde2e66e067e58d11095c2" => {
            if n == 9 && !tf { pick(0, 5) } else if n == 7 && tf { pick(1, 4) } else { all(vec![json!("len(sstore) != 9")]) }
        }
        "0x2260fac5e5542a773aa44fbcfedf7c193bc2c599" => {
            if (n == 3 && tf) || (n == 2 && !tf) { pick(0, 1) } else { all(vec![json!("WBTC")]) }
        }
        "0x6c3f90f043a72fa612cbac8115ee7e52bde6e490" | "0xf938424f7210f31df2aee3011291b658f872e91e" => {
            let tag = if addr.starts_with("0x6c3f") { "3CRV" } else { "Visor" };
            if tf || n == 2 { pick(0, 1) } else { all(vec![json!(tag)]) }
        }
        _ if info.get("proxy").and_then(Value::as_str) == Some("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48") => {
            if tf || n == 2 { pick(0, 1) } else { all(vec![json!("USDC")]) }
        }
        "0x1f9840a85d5af5bf1d1762f925bdaddc4201f984" => {
            if n == 4 && tf { pick(1, 2) } else if n == 3 && tf { pick(0, 1) } else if !tf { pick(0, 1) } else { return None }
        }
        _ => {
            ss?;
            if n == 2 && !tf { pick(0, 1) } else if n == 3 && tf { pick(1, 2) } else if n == 2 && tf { pick(0, 1) } else { all(vec![json!("wrong"), json!(name)]) }
        }
    })
}
