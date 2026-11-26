//! Single-file offline HTML viewer (no Python equivalent; Python OpenTracer
//! only had text output).
//!
//! Layout of the embedded data, chosen so that 1M+ structLogs stay small and
//! load fast:
//! * `<script type="application/json" id="ot-meta">`: frames (flattened call
//!   tree, derived fields + raw `info`), opcode name/arity table from
//!   `ot_core`, sparse per-step errors, value dictionary.
//! * `<script type="text/plain" id="ot-COL">`: base64 little-endian columns
//!   `op` (u8 opcode byte), `pc` (u16|u32), `gas` (u32|f64), `cost` (u32),
//!   `dep` (u16), `stk` / `mem` (LEB128 diff streams against the previous
//!   step; values are ids into the dictionary).

use crate::pyrepr::{hex_to_dec, py_str};
use crate::text::frame_reverted;
use ot_core::fork::{display_name, is_active, is_invalid_opcode_step, precompile, LATEST_LIVE};
use ot_core::{by_byte, by_name, hex, EvmEnv, Fork, Trace, TraceTree};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const TEMPLATE: &str = include_str!("viewer.html");

/// One frame of the flattened call tree.
struct F<'a> {
    t: &'a TraceTree,
    parent: Option<usize>,
    depth: u64,
    kids: Vec<usize>,
    first: Option<usize>,
    last: Option<usize>,
}

fn flatten<'a>(t: &'a TraceTree, parent: Option<usize>, depth: u64, out: &mut Vec<F<'a>>) {
    let id = out.len();
    out.push(F { t, parent, depth, kids: vec![], first: None, last: None });
    if let Some(p) = parent {
        out[p].kids.push(id);
    }
    for c in &t.internal_calls {
        flatten(c, Some(id), depth + 1, out);
    }
}

fn as_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => {
            let s = s.trim();
            match s.strip_prefix("0x") {
                Some(h) => i64::from_str_radix(h, 16).ok(),
                None => s.parse().ok(),
            }
        }
        _ => None,
    }
}

fn opt_str(info: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| info.get(*k)).filter(|v| !v.is_null()).map(py_str)
}

/// Value as decimal string (hex string or integer), None if absent/unparseable.
fn dec(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => hex_to_dec(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

// ---------------------------------------------------------------- encoding

fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(A[(n >> 18) as usize & 63] as char);
        s.push(A[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    s
}

fn leb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

#[derive(Default)]
struct Dict {
    map: HashMap<String, u32>,
    vals: Vec<String>,
}
impl Dict {
    fn id(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.map.get(s) {
            return i;
        }
        let i = self.vals.len() as u32;
        self.vals.push(s.to_string());
        self.map.insert(s.to_string(), i);
        i
    }
}

fn mem_word(w: &str) -> String {
    w.trim_start_matches("0x").to_ascii_lowercase()
}

/// Encoded columns for the stepper.
struct Cols {
    json: Value,
    blobs: Vec<(&'static str, String)>,
}

fn encode_trace(tr: &Trace, dict: &mut Dict) -> Cols {
    let logs = &tr.struct_logs;
    let n = logs.len();
    let mut ops = Vec::with_capacity(n);
    let mut unk = Map::new();
    let mut err = Map::new();
    // known mnemonic, but the client says it is inactive ("invalid opcode: X")
    let mut inv = Map::new();
    let (mut max_pc, mut max_gas) = (0u64, 0u64);
    for (i, l) in logs.iter().enumerate() {
        match by_name(&l.op) {
            Some(o) => ops.push(o.byte),
            None => {
                ops.push(0xfe);
                unk.insert(i.to_string(), json!(l.op));
            }
        }
        if is_invalid_opcode_step(l) {
            inv.insert(i.to_string(), json!(1));
        }
        if let Some(e) = &l.error {
            if !e.is_null() {
                err.insert(i.to_string(), json!(py_str(e)));
            }
        }
        max_pc = max_pc.max(l.pc);
        max_gas = max_gas.max(l.gas);
    }
    let pc16 = max_pc <= u16::MAX as u64;
    let gas32 = max_gas <= u32::MAX as u64;
    let mut pc = Vec::with_capacity(n * if pc16 { 2 } else { 4 });
    let mut gas = Vec::with_capacity(n * if gas32 { 4 } else { 8 });
    let mut cost = Vec::with_capacity(n * 4);
    let mut dep = Vec::with_capacity(n * 2);
    for l in logs {
        if pc16 { pc.extend_from_slice(&(l.pc as u16).to_le_bytes()) } else { pc.extend_from_slice(&(l.pc as u32).to_le_bytes()) }
        if gas32 { gas.extend_from_slice(&(l.gas as u32).to_le_bytes()) } else { gas.extend_from_slice(&(l.gas as f64).to_le_bytes()) }
        cost.extend_from_slice(&(l.gas_cost.unwrap_or(0).min(u32::MAX as u64) as u32).to_le_bytes());
        dep.extend_from_slice(&(l.depth.min(u16::MAX as u64) as u16).to_le_bytes());
    }
    let has_stk = logs.iter().any(|l| l.stack.is_some());
    let has_mem = logs.iter().any(|l| l.memory.is_some());
    let mut blobs = vec![("op", b64(&ops)), ("pc", b64(&pc)), ("gas", b64(&gas)), ("cost", b64(&cost)), ("dep", b64(&dep))];

    if has_stk {
        // per step: keep, count, ids... (diff vs previous step's stack)
        let mut s = Vec::with_capacity(n * 4);
        let mut prev: Vec<u32> = vec![];
        let mut prev_raw: Vec<&str> = vec![];
        for l in logs {
            let cur_raw: Vec<&str> = l.stack.as_deref().unwrap_or(&[]).iter().map(String::as_str).collect();
            let mut keep = 0;
            while keep < cur_raw.len() && keep < prev_raw.len() && cur_raw[keep] == prev_raw[keep] {
                keep += 1;
            }
            let mut cur: Vec<u32> = prev[..keep].to_vec();
            for r in &cur_raw[keep..] {
                cur.push(dict.id(&hex::norm(r)));
            }
            leb(&mut s, keep as u64);
            leb(&mut s, (cur.len() - keep) as u64);
            for &id in &cur[keep..] {
                leb(&mut s, id as u64);
            }
            prev = cur;
            prev_raw = cur_raw;
        }
        blobs.push(("stk", b64(&s)));
    }
    if has_mem {
        // per step: 0 = unchanged, else len+1, count, (index delta, id)*
        let mut m = Vec::with_capacity(n * 2);
        let mut prev_raw: Vec<&str> = vec![];
        for l in logs {
            let cur_raw: Vec<&str> = l.memory.as_deref().unwrap_or(&[]).iter().map(String::as_str).collect();
            if cur_raw == prev_raw {
                m.push(0);
                continue;
            }
            let changed: Vec<usize> =
                (0..cur_raw.len()).filter(|&i| i >= prev_raw.len() || prev_raw[i] != cur_raw[i]).collect();
            leb(&mut m, cur_raw.len() as u64 + 1);
            leb(&mut m, changed.len() as u64);
            let mut last = 0usize;
            for i in changed {
                leb(&mut m, (i - last) as u64);
                last = i;
                leb(&mut m, dict.id(&mem_word(cur_raw[i])) as u64);
            }
            prev_raw = cur_raw;
        }
        blobs.push(("mem", b64(&m)));
    }
    Cols {
        json: json!({"n": n, "used": tr.gas, "pc16": pc16, "gas32": gas32, "stk": has_stk, "mem": has_mem, "unk": unk, "err": err, "inv": inv}),
        blobs,
    }
}

// ---------------------------------------------------------------- frames

/// Assign each frame its structLog segment `[first, last]` (steps at the
/// frame's own depth or deeper).
fn segments(frames: &mut [F], tr: &Trace) {
    let logs = &tr.struct_logs;
    let n = logs.len();
    if n == 0 {
        return;
    }
    let dep = |i: usize| logs[i].depth;
    for id in 0..frames.len() {
        let d = frames[id].depth;
        if frames[id].t.info.contains_key("meta") {
            frames[id].first = Some(0);
            frames[id].last = Some(n - 1);
            continue;
        }
        let first = if d <= 1 {
            (0..n).find(|&i| dep(i) == 1)
        } else {
            let st = as_i64(frames[id].t.get("structLogsStart"));
            match st {
                Some(c) if c >= 0 && (c as usize) + 1 < n => {
                    let c = c as usize;
                    if dep(c) + 1 == d && dep(c + 1) == d {
                        Some(c + 1)
                    } else if dep(c) == d && (c == 0 || dep(c - 1) + 1 == d) {
                        Some(c)
                    } else {
                        None
                    }
                }
                Some(_) => None,
                None => {
                    // no index: next depth increase after previous sibling
                    let p = frames[id].parent;
                    let (lo, hi) = match p.and_then(|p| frames[p].first.zip(frames[p].last)) {
                        Some(r) => r,
                        None => (0, n - 1),
                    };
                    let after = p
                        .and_then(|p| frames[p].kids.iter().take_while(|&&k| k != id).filter_map(|&k| frames[k].last).max())
                        .map_or(lo, |l| l + 1);
                    (after.max(lo)..hi.min(n - 1)).find(|&i| dep(i) + 1 == d && dep(i + 1) == d).map(|i| i + 1)
                }
            }
        };
        if let Some(f) = first {
            let mut i = f;
            while i + 1 < n && dep(i + 1) >= d {
                i += 1;
            }
            frames[id].first = Some(f);
            frames[id].last = Some(i);
        }
    }
}

/// Storage / transient storage / log events of one frame, derived from the
/// trace (covers TLOAD/TSTORE and LOGn which Python never recorded).
fn trace_events(f: &F, tr: &Trace) -> (Vec<Value>, Vec<Value>) {
    let (Some(a), Some(b)) = (f.first, f.last) else { return (vec![], vec![]) };
    let logs = &tr.struct_logs;
    let mut ev = vec![];
    let mut lg = vec![];
    for i in a..=b {
        let l = &logs[i];
        if l.depth != f.depth {
            continue;
        }
        let Some(o) = by_name(&l.op) else { continue };
        let Some(st) = l.stack.as_ref() else { continue };
        let top = |k: usize| st.len().checked_sub(k + 1).map(|j| hex::norm(&st[j]));
        let next_top = || {
            logs.get(i + 1)
                .filter(|n| n.depth == l.depth)
                .and_then(|n| n.stack.as_ref())
                .and_then(|s| s.last())
                .map(|s| hex::norm(s))
        };
        match o.byte {
            0x54 | 0x5c => ev.push(json!([if o.byte == 0x54 { "sload" } else { "tload" }, top(0), next_top(), l.pc, i])),
            0x55 | 0x5d => ev.push(json!([if o.byte == 0x55 { "sstore" } else { "tstore" }, top(0), top(1), l.pc, i])),
            0xa0..=0xa4 => {
                let nt = (o.byte - 0xa0) as usize;
                let topics: Vec<Value> = (0..nt).map(|k| json!(top(2 + k).map(|t| format!("0x{}", hex::pad64(&t))))).collect();
                let data = match (top(0), top(1), l.memory.as_ref()) {
                    (Some(off), Some(sz), Some(mem)) => {
                        let off = u64::from_str_radix(off.trim_start_matches("0x"), 16).ok();
                        let sz = u64::from_str_radix(sz.trim_start_matches("0x"), 16).ok();
                        match (off, sz) {
                            (Some(off), Some(sz)) if sz <= 1 << 20 => {
                                let flat: String = mem.iter().map(|w| mem_word(w)).collect();
                                let (s, e) = ((off * 2) as usize, ((off + sz) * 2) as usize);
                                let mut d = flat.get(s.min(flat.len())..e.min(flat.len())).unwrap_or("").to_string();
                                while d.len() < e - s {
                                    d.push('0');
                                }
                                Some(format!("0x{d}"))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                lg.push(json!({"topics": topics, "data": data, "pc": l.pc, "ii": i}));
            }
            _ => {}
        }
    }
    (ev, lg)
}

fn is_reverted_status(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => s == "reverted" || s == "0x0" || s == "0",
        Some(Value::Number(n)) => n.as_u64() == Some(0),
        Some(Value::Bool(b)) => !b,
        _ => false,
    }
}

fn frame_json(f: &F, tr: Option<&Trace>, fork: Fork) -> Value {
    let info = &f.t.info;
    let ty = opt_str(info, &["type"]).unwrap_or_default();
    let ty = if ty == "firstCall" { "call".to_string() } else { ty };
    let cd = opt_str(info, &["Raw calldata", "calldata"]).unwrap_or_default();
    let cd = cd.trim_start_matches("0x").to_string();
    let sel = opt_str(info, &["Selector", "funcSelector", "functionSelector"])
        .or_else(|| (cd.len() >= 8).then(|| format!("0x{}", &cd[..8])));
    let name = opt_str(info, &["name"]);
    let dc = opt_str(info, &["decoded calldata", "Decoded calldata"]);
    let dr = opt_str(info, &["decoded returnvalue", "Decoded returnvalue"]);
    let rv = opt_str(info, &["Raw returnvalue", "returnValue", "returnvalue"]);
    let mut rev = frame_reverted(info) || is_reverted_status(info.get("status")) && info.contains_key("meta");
    let mut gu: Option<u64> = None;
    let mut steps = 0u64;
    let (mut ev, mut lg) = (vec![], vec![]);
    if let (Some(tr), Some(a), Some(b)) = (tr, f.first, f.last) {
        let logs = &tr.struct_logs;
        let la = &logs[a];
        let lb = &logs[b];
        gu = Some(la.gas.saturating_sub(lb.gas) + lb.gas_cost.unwrap_or(0).min(la.gas));
        steps = (b - a + 1) as u64;
        let last_own = (a..=b).rev().find(|&i| logs[i].depth == f.depth).map(|i| &logs[i]);
        if let Some(l) = last_own {
            if l.op == "REVERT" || l.error.as_ref().is_some_and(|e| !e.is_null()) {
                rev = true;
            }
        }
        if f.depth <= 1 && !info.contains_key("meta") && tr.failed {
            rev = true;
        }
        (ev, lg) = trace_events(f, tr);
    } else {
        // gas forwarded minus gas left, only when the forwarded value is sane
        let g = as_i64(info.get("gas"));
        let ge = as_i64(info.get("gasEnd"));
        if let (Some(g), Some(ge)) = (g, ge) {
            if g >= ge && g < 1_000_000_000 {
                gu = Some((g - ge) as u64);
            }
        }
    }
    if ev.is_empty() {
        if let Some(Value::Array(a)) = info.get("sload/sstore") {
            ev.extend(a.iter().cloned());
        }
        if let Some(Value::Array(a)) = info.get("tload/tstore") {
            ev.extend(a.iter().cloned());
        }
        // local parser.py form: "sstore": [[key, value, pc]]
        if !info.contains_key("sload/sstore") {
            if let Some(Value::Array(a)) = info.get("sstore") {
                for r in a.iter().filter_map(Value::as_array) {
                    let mut r2 = vec![json!("sstore")];
                    r2.extend(r.iter().cloned());
                    ev.push(Value::Array(r2));
                }
            }
        }
        for k in ["tload", "tstore"] {
            if let Some(Value::Array(a)) = info.get(k) {
                for r in a {
                    let mut r2 = vec![json!(k)];
                    match r {
                        Value::Array(x) => r2.extend(x.iter().cloned()),
                        Value::Object(o) => {
                            r2.extend([o.get("key").or(o.get("slot")), o.get("value")].map(|v| v.cloned().unwrap_or(Value::Null)))
                        }
                        x => r2.push(x.clone()),
                    }
                    ev.push(Value::Array(r2));
                }
            }
        }
    }
    // after decode_abi_storage: show decoded slots ([mappingSlot, keyDesc]) by step index
    if let Some(Value::Array(dl)) = info.get("sload/sstore_decoded") {
        let by_ii: HashMap<i64, &Value> =
            dl.iter().filter_map(|r| Some((as_i64(r.get(4))?, r.get(1)?))).filter(|(_, k)| k.is_array()).collect();
        for e in ev.iter_mut() {
            if let Some(k) = as_i64(e.get(4)).and_then(|ii| by_ii.get(&ii)) {
                e[1] = (*k).clone();
            }
        }
    }
    if lg.is_empty() {
        if let Some(Value::Array(a)) = info.get("logs") {
            lg = a.clone();
        }
    }
    json!({
        "p": f.parent, "d": f.depth, "k": f.kids,
        "t": ty.to_uppercase(), "a": opt_str(info, &["addr"]),
        "nm": name, "sel": sel, "v": dec(info.get("msg.value")),
        "g": dec(info.get("gas")), "gu": gu, "n": steps,
        "s": f.first, "e": f.last, "r": rev,
        "cd": cd, "rv": rv, "dc": dc, "dr": dr,
        "ev": ev, "lg": lg, "i": info,
        "pk": opt_str(info, &["addr"]).and_then(|a| precompile(&a, fork)),
        "x": opt_str(info, &["exit"]), "err": opt_str(info, &["error"]),
        "pre": info.get("precompile").and_then(Value::as_bool).unwrap_or(false),
        "salt": opt_str(info, &["salt"]),
    })
}

/// Escape for embedding inside `<script>`.
fn script_safe(s: &str) -> String {
    s.replace("</", "<\\/").replace("<!--", "<\\!--")
}

/// Render a self-contained offline HTML viewer for `tree` (and, when
/// `trace` is given, a virtualized opcode stepper over its structLogs).
pub fn render_html(tree: &TraceTree, trace: Option<&Trace>) -> String {
    render_html_env(tree, trace, None)
}

/// [`render_html`] adapted to the detected EVM version: header fork badge
/// (warnings on click), fork-era mnemonics (DIFFICULTY before Paris),
/// precompile names, opcodes undefined at the fork greyed and flagged.
/// `None` = latest live fork, no badge.
pub fn render_html_env(tree: &TraceTree, trace: Option<&Trace>, env: Option<&EvmEnv>) -> String {
    let fork = env.map_or(LATEST_LIVE, |e| e.fork);
    let mut frames = vec![];
    // meta root: its children are EVM depth 1
    let root_depth = if tree.info.contains_key("meta") { 0 } else { 1 };
    flatten(tree, None, root_depth, &mut frames);
    if let Some(tr) = trace {
        segments(&mut frames, tr);
    }
    let meta = tree.info.contains_key("meta").then(|| {
        json!({
            "tx": opt_str(&tree.info, &["txHash"]), "from": opt_str(&tree.info, &["origin", "tx.origin"]),
            "status": tree.info.get("status"),
            "r": is_reverted_status(tree.info.get("status")) || trace.is_some_and(|t| t.failed),
        })
    });
    let fj: Vec<Value> = frames.iter().map(|f| frame_json(f, trace, fork)).collect();
    let mut dict = Dict::default();
    let cols = trace.map(|t| encode_trace(t, &mut dict));
    let opn: Vec<String> =
        (0..=255u8).map(|b| by_byte(b).map_or(format!("0x{b:02x}"), |o| display_name(o, fork).to_string())).collect();
    // 1 = undefined at this fork (executes as INVALID), 2 = not an opcode at all
    let opu: Vec<u8> = (0..=255u8)
        .map(|b| match by_byte(b) {
            None => 2,
            Some(o) if env.is_some() && !is_active(o, fork) => 1,
            _ => 0,
        })
        .collect();
    let envj = env.map(|e| {
        json!({"badge": crate::text::env_badge(e), "fork": e.fork.to_string(), "chain": e.chain_id,
               "block": e.block_number, "ts": e.timestamp, "warn": e.warnings})
    });
    let opi: Vec<u8> = (0..=255u8).map(|b| by_byte(b).map_or(0, |o| o.inputs)).collect();
    let data = json!({
        "meta": meta, "frames": fj, "opn": opn, "opi": opi, "opu": opu, "env": envj,
        "trace": cols.as_ref().map(|c| c.json.clone()),
        "vals": dict.vals.join(","),
    });
    let mut blobs = String::new();
    if let Some(c) = &cols {
        for (k, v) in &c.blobs {
            blobs.push_str(&format!("<script type=\"text/plain\" id=\"ot-{k}\">{v}</script>\n"));
        }
    }
    let title = meta
        .as_ref()
        .and_then(|m| m["tx"].as_str().map(str::to_string))
        .unwrap_or_else(|| "trace".into());
    TEMPLATE
        .replace("__TITLE__", &html_escape(&title))
        .replace("/*__DATA__*/", &script_safe(&data.to_string()))
        .replace("<!--__BLOBS__-->", &blobs)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn b64_ok() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }
    #[test]
    fn leb_ok() {
        let mut v = vec![];
        leb(&mut v, 300);
        assert_eq!(v, vec![0xac, 0x02]);
    }
}
