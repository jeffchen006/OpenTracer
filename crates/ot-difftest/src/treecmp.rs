//! Compare `ot_parser::parse` output with the revm ground-truth tree.
//!
//! Checked per node (pre-order walk, parser `meta` root skipped):
//! `tree`   same number of children everywhere,
//! `type`   firstCall/create/call/staticcall/delegatecall/callcode/create2,
//! `addr`   code address (delegatecall/callcode: implementation), new address for CREATE*,
//! `sender` msg.sender, `value` msg.value,
//! `input`  calldata / init code, `output` returned data (successful frames that copy it),
//! `reverted` (extended) == frame failed or an ancestor failed,
//! `storage` sload/sstore list (op,key,value,step), `transient` tload/tstore list,
//! `range`  structLogsStart == opener step, structLogsEnd == last step of the frame,
//! `logs`   LOG count and topics (extended).
//! Plus `prune`: python_compat parse of pruned logs == python_compat parse of full logs.

use crate::oracle::{GtCall, Run};
use ot_core::{hex::norm, TraceTree};
use serde_json::Value;

fn s(v: Option<&Value>) -> Option<String> {
    match v? { Value::String(x) => Some(x.clone()), Value::Number(n) => Some(n.to_string()), Value::Bool(b) => Some(b.to_string()), x => Some(x.to_string()) }
}
fn hexdata(x: &str) -> String { x.trim_start_matches("0x").to_ascii_lowercase() }
fn numv(v: &Value) -> Option<i64> { v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())) }

struct Cmp<'a> { r: &'a Run, out: Vec<(String, String)>, ext: bool, failed_creates: Vec<String> }

impl Cmp<'_> {
    fn fail(&mut self, k: &str, path: &str, m: String) {
        if !self.out.iter().any(|(kk, _)| kk == k) { self.out.push((k.into(), format!("{path}: {m}"))) }
    }

    fn node(&mut self, t: &TraceTree, g: &GtCall, path: &str, root: bool, anc_failed: bool) {
        let info = &t.info;
        let ty = s(info.get("type")).unwrap_or_default();
        let gty = if root && g.kind.as_str() == "call" { "firstCall" } else { g.kind.as_str() };
        if ty != gty { self.fail("type", path, format!("type {ty:?}, revm {gty:?}")) }
        // address
        let want_addr = match g.kind.as_str() {
            "create" | "create2" => g.target.clone(),
            _ => g.code_address.clone(),
        };
        if let (Some(a), Some(w)) = (s(info.get("addr")), want_addr.as_ref()) {
            if norm(&a) != norm(w) {
                // soft only when the parser could not know it (0x0); a wrong non-zero address is a bug
                let k = if !g.success && matches!(g.kind.as_str(), "create" | "create2") && norm(&a) == "0x0" { "addr.failed_create" } else { "addr" };
                self.fail(k, path, format!("addr {a}, revm {w} ({})", g.result))
            }
        } else if want_addr.is_some() && !g.success && matches!(g.kind.as_str(), "create" | "create2") {
            // failed create: address unknown to the struct log, ok
        } else if s(info.get("addr")).is_none() { self.fail("addr", path, "missing addr".into()) }
        if !root {
            if let Some(m) = s(info.get("msg.sender")) {
                if norm(&m) != norm(&g.caller) {
                    let k = if self.failed_creates.iter().any(|a| norm(a) == norm(&g.caller)) { "sender.failed_create" } else { "sender" };
                    self.fail(k, path, format!("msg.sender {m}, revm {}", g.caller))
                }
            }
        }
        if let Some(v) = s(info.get("msg.value")) {
            if norm(&v) != norm(&g.value) && g.kind.as_str() != "staticcall" { self.fail("value", path, format!("msg.value {v}, revm {}", g.value)) }
        }
        // CREATE nodes keep the init code in "calldata" ("Raw calldata" is the empty msg.data of initcode)
        let is_create = matches!(g.kind.as_str(), "create" | "create2");
        let cd = if is_create && !root && !info.contains_key("calldata") {
            // Python records no init code for inner CREATE/CREATE2 (only "Raw calldata": "")
            if !hexdata(&g.input).is_empty() { self.fail("input.create_initcode_missing", path, format!("inner {} has no init code key ({} bytes)", g.kind.as_str(), hexdata(&g.input).len() / 2)) }
            None
        } else if is_create { s(info.get("calldata")).or_else(|| s(info.get("Raw calldata"))) } else { s(info.get("Raw calldata")).or_else(|| s(info.get("calldata"))) };
        match cd {
            Some(c) if hexdata(&c) != hexdata(&g.input) && hexdata(&g.input).starts_with(&hexdata(&c)) && hexdata(&g.input)[hexdata(&c).len()..].bytes().all(|b| b == b'0') =>
                self.fail("input.unpadded", path, format!("calldata {} bytes, revm {} bytes: read past msize not zero-padded", hexdata(&c).len() / 2, hexdata(&g.input).len() / 2)),
            Some(c) if hexdata(&c) != hexdata(&g.input) => self.fail("input", path, format!("calldata {} bytes, revm {} bytes (first diff at nibble {})", hexdata(&c).len() / 2, hexdata(&g.input).len() / 2, first_diff(&hexdata(&c), &hexdata(&g.input)))),
            None if !root && hexdata(&g.input).len() > 0 && !matches!(g.kind.as_str(), "create" | "create2") => self.fail("input", path, "no calldata key".into()),
            _ => {}
        }
        // output: in a frame with code "Raw returnvalue" is the RETURN data; for a call that
        // opened no frame (EOA/precompile/failed) it is memory[retOffset:retOffset+retLength] after the call.
        if let Some(rv) = s(info.get("Raw returnvalue")) {
            let out = hexdata(&g.output);
            if g.first_step.is_some() {
                if g.success && hexdata(&rv) != out { self.fail("output", path, format!("Raw returnvalue {} bytes, revm RETURN data {} bytes", hexdata(&rv).len() / 2, out.len() / 2)) }
            } else if let Some(rl) = info.get("retLength").and_then(|v| v.as_str()).and_then(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).ok()) {
                let n = (2 * rl as usize).min(out.len());
                if g.success && rl > 0 && !hexdata(&rv).starts_with(&out[..n]) { self.fail("output", path, format!("Raw returnvalue {rv}, revm output {}", &out[..n])) }
            }
        }
        let failed_eff = anc_failed || !g.success;
        if self.ext {
            let rev = info.get("reverted") == Some(&Value::Bool(true));
            if rev != failed_eff { self.fail("reverted", path, format!("reverted={rev}, revm success={} ancestor_failed={anc_failed} ({})", g.success, g.result)) }
        }
        // storage
        let list = |k: &str| -> Vec<(String, String, String, i64)> {
            info.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|e| {
                let e = e.as_array()?;
                Some((s(e.first())?, norm(&s(e.get(1))?), norm(&s(e.get(2))?), numv(e.get(4)?)?))
            }).collect()).unwrap_or_default()
        };
        let gt = |ops: [&str; 2]| -> Vec<(String, String, String, i64)> {
            g.accesses.iter().filter(|a| ops.contains(&a.op)).map(|a| (a.op.to_string(), norm(&a.key), norm(&a.value), a.step as i64)).collect()
        };
        let (ps, gs) = (list("sload/sstore"), gt(["sload", "sstore"]));
        if ps != gs { self.fail("storage", path, format!("sload/sstore {} entries {:?}.., revm {} entries {:?}..", ps.len(), ps.first(), gs.len(), gs.first())) }
        if self.ext {
            let (pt, gtt) = (list("tload/tstore"), gt(["tload", "tstore"]));
            if pt != gtt { self.fail("transient", path, format!("tload/tstore {:?}, revm {:?}", pt, gtt)) }
            let pl = info.get("logs").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            // the parser sees LOGs in this frame; revm logs of a reverted frame are still reported by the inspector
            if pl != g.logs.len() { self.fail("logs", path, format!("{pl} logs, revm {}", g.logs.len())) }
        }
        // ranges
        if !root {
            let st = info.get("structLogsStart").and_then(numv);
            if st != g.opened_at.map(|x| x as i64) { self.fail("range", path, format!("structLogsStart {st:?}, revm opener {:?}", g.opened_at)) }
            let en = info.get("structLogsEnd").and_then(numv);
            let want = g.last_step.or(g.opened_at).map(|x| x as i64);
            if en != want { self.fail("range", path, format!("structLogsEnd {en:?}, revm last step {want:?}")) }
        }
        // children
        let pc = &t.internal_calls;
        if pc.len() != g.children.len() {
            let kinds = |v: Vec<String>| v.join(",");
            self.fail("tree", path, format!("{} children [{}], revm {} [{}]", pc.len(),
                kinds(pc.iter().map(|c| format!("{}@{}", s(c.info.get("type")).unwrap_or_default(), s(c.info.get("structLogsStart")).unwrap_or_default())).collect()),
                g.children.len(), kinds(g.children.iter().map(|c| format!("{}@{:?}:{}", c.kind.as_str(), c.opened_at, c.result)).collect())));
        }
        for (i, (c, gc)) in pc.iter().zip(&g.children).enumerate() {
            self.node(c, gc, &format!("{path}/{i}"), false, failed_eff);
        }
    }
}

fn first_diff(a: &str, b: &str) -> usize { a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len())) }

/// Compare a parsed tree with revm. `ext`: tree from extended mode.
pub fn compare(tree: &TraceTree, r: &Run, ext: bool) -> Vec<(String, String)> {
    let mut failed_creates = vec![];
    r.root.walk(&mut |g: &GtCall, _| if !g.success && matches!(g.kind.as_str(), "create" | "create2") { if let Some(t) = &g.target { failed_creates.push(t.clone()) } });
    let mut c = Cmp { r, out: vec![], ext, failed_creates };
    let _ = c.r;
    match tree.internal_calls.first() {
        Some(first) if tree.internal_calls.len() == 1 => c.node(first, &r.root, "root", true, false),
        _ => c.fail("tree", "meta", format!("{} top-level nodes", tree.internal_calls.len())),
    }
    c.out
}

fn parse_safe(r: &Run, trace: &ot_core::Trace, ctx: &ot_parser::ParseCtx) -> Result<TraceTree, String> {
    let mut ctx = ctx.clone();
    ctx.nonces = r.nonces.clone();
    if r.meta.to.is_none() { ctx.created_address = r.root.target.clone() }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ot_parser::parse(&r.meta, trace, &ctx))) {
        Ok(Ok(t)) => Ok(t),
        Ok(Err(e)) => Err(format!("Err: {e:#}")),
        Err(p) => Err(format!("panic: {}", crate::a2::panic_msg(&p))),
    }
}

/// Check names that are known, accepted limitations of the Python-compatible
/// tree format (reported, not failures). See DIFFTEST.md.
pub const SOFT: &[&str] = &[
    "parse.input.create_initcode_missing", // inner CREATE* nodes carry no init code (Python format)
    "parse.addr.failed_create",            // failed CREATE*: struct log pushes 0, address not derived
    "parse.sender.failed_create",          // msg.sender inside such a frame
    "prune",                               // python_compat on pruned vs full logs (Python sees pruned)
    "compat.error.python_indexerror",      // python_compat raises IndexError on an underflowed frame, as Python does
];
pub fn is_soft(k: &str) -> bool { SOFT.contains(&k) }

/// All parser checks for one run.
pub fn check_parser(r: &Run) -> Vec<(String, String)> { check_parser_with(r, None) }

/// [`check_parser`] with an explicit EVM environment (fork) for the parser.
pub fn check_parser_with(r: &Run, evm: Option<&ot_core::EvmEnv>) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut ext = ot_parser::ParseCtx::default();
    if let Some(e) = evm { ext.evm = e.clone() }
    match parse_safe(r, &r.trace, &ext) {
        Ok(t) => out.extend(compare(&t, r, true).into_iter().map(|(k, m)| (format!("parse.{k}"), m))),
        Err(e) => out.push(("parse.error".into(), e)),
    }
    let compat = ot_parser::ParseCtx::python_compat();
    let full = parse_safe(r, &r.trace, &compat);
    let pruned = parse_safe(r, &crate::a2::prune_trace(&r.trace), &compat);
    match (full, pruned) {
        (Ok(a), Ok(b)) => if a != b {
            let (ja, jb) = (serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap());
            let d = first_diff(&ja, &jb);
            out.push(("prune".into(), format!("full vs pruned differ at char {d}: ...{}... vs ...{}...", &ja[d.saturating_sub(60)..(d + 60).min(ja.len())], &jb[d.saturating_sub(60)..(d + 60).min(jb.len())])));
        },
        // Python raises IndexError on stack[-1] of an underflowed frame too: intended
        (Err(e), _) if e.contains("IndexError") && r.trace.struct_logs.iter().any(|l| l.error.as_ref().and_then(|x| x.as_str()).map_or(false, |x| x.starts_with("stack underflow"))) => out.push(("compat.error.python_indexerror".into(), e)),
        (Err(e), _) => out.push(("compat.error".into(), e)),
        (_, Err(e)) => out.push(("prune.error".into(), e)),
    }
    out
}
