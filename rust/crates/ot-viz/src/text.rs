//! Text renderers, byte-identical to `parserPackage/traceTree.py`.

use crate::pyrepr::{format_e2, gas_str, py_str, repr_info};
use ot_core::{EvmEnv, ForkSource, TraceTree};
use serde_json::Value;
use std::fmt::Write;

/// ANSI palette (used only when `color` is on).
pub(crate) struct Pal<'a> {
    pub on: bool,
    /// Only used by the ANSI renderer (never by the Python-compatible text).
    pub env: Option<&'a EvmEnv>,
}
impl Pal<'_> {
    fn w(&self, code: &str, s: &str) -> String {
        if self.on && !code.is_empty() {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
}

fn type_color(t: &str) -> &'static str {
    match t {
        "CALL" => "1;32",
        "STATICCALL" => "1;36",
        "DELEGATECALL" | "CALLCODE" => "1;34",
        t if t.starts_with("CREATE") || t == "EOFCREATE" => "1;35",
        t if t.starts_with("EXT") => "1;33",
        _ => "1",
    }
}

/// Python `str.lstrip("0")`.
fn lstrip0(s: &str) -> &str {
    s.trim_start_matches('0')
}

/// Python `s[n:]` on chars.
fn skip_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[i..],
        None => "",
    }
}

/// `x[:4] + "..." + x[-4:]` when `len(x) > 8`.
fn trunc8(s: &str) -> String {
    let n = s.chars().count();
    if n > 8 {
        let a: String = s.chars().take(4).collect();
        let b: String = s.chars().skip(n - 4).collect();
        format!("{a}...{b}")
    } else {
        s.to_string()
    }
}

/// Frame itself failed. ot-parser's extended mode propagates `"reverted"` to
/// descendants, so when `"exit"` is present it decides (own failure only).
pub(crate) fn frame_reverted(info: &serde_json::Map<String, Value>) -> bool {
    if let Some(e) = info.get("exit").and_then(Value::as_str) {
        return matches!(e, "revert" | "invalid" | "error");
    }
    info.get("reverted").and_then(Value::as_bool).unwrap_or(false)
        || info.get("isRevert").and_then(Value::as_bool).unwrap_or(false)
        || info.get("status").and_then(Value::as_str) == Some("reverted")
}

fn ase(t: &TraceTree, indent: usize, decoded: bool, p: &Pal, out: &mut String) {
    let info = &t.info;
    if info.contains_key("meta") {
        let reverted = if info.get("status").and_then(Value::as_str) == Some("reverted") {
            p.w("1;31", "{Transaction Reverted!}")
        } else {
            String::new()
        };
        let txh = info.get("txHash").map(py_str).unwrap_or_default();
        let orig = info.get("origin").map(py_str).unwrap_or_default();
        let _ = write!(out, "{} {} TxHash: {}   tx.origin: {}", p.w("2", "[Meta Info]"), reverted, txh, orig);
        if let (true, Some(e)) = (p.on, p.env) {
            let _ = write!(out, "   {}", p.w("1;34", &format!("[{}]", env_badge(e))));
        }
        out.push('\n');
    } else {
        let mut ty = info.get("type").map(py_str).unwrap_or_default();
        if ty == "firstCall" {
            ty = "call".into();
        }
        let ty = ty.to_uppercase();
        let rev = p.on && frame_reverted(info);
        out.push_str(&"  ".repeat(indent));
        let badge = format!("[{ty}]");
        out.push_str(&if rev { p.w("1;31", &badge) } else { p.w(type_color(&ty), &badge) });
        out.push(' ');
        let gas = info.get("gas");
        let val = info.get("msg.value");
        let fe = |v: &Value| format_e2(v).unwrap_or_else(|| py_str(v));
        match (gas, val) {
            (Some(g), Some(v)) => {
                let _ = write!(out, "{{ gas:{}, value:{} }} ", gas_str(g), p.w(if value_nonzero(v) { "33" } else { "" }, &fe(v)));
            }
            (Some(g), None) => {
                let _ = write!(out, "{{ gas:{} }} ", gas_str(g));
            }
            (None, Some(v)) => {
                let _ = write!(out, "{{ value:{} }} ", p.w(if value_nonzero(v) { "33" } else { "" }, &fe(v)));
            }
            _ => {}
        }
        out.push_str(&p.w(if rev { "31" } else { "36" }, &info.get("addr").map(py_str).unwrap_or_default()));
        let pre = match (p.on, p.env) {
            (true, Some(e)) => info.get("addr").and_then(Value::as_str).and_then(|a| e.precompile(a)),
            _ => None,
        };
        if let Some(pn) = pre {
            out.push('.');
            out.push_str(&p.w("1;33", pn));
        } else if let Some(n) = info.get("name") {
            out.push('.');
            out.push_str(&p.w("33", &py_str(n)));
        } else if let Some(s) = info.get("Selector") {
            out.push('.');
            out.push_str(&p.w("33", &py_str(s)));
        }
        if decoded && info.contains_key("decoded calldata") {
            let dc = py_str(&info["decoded calldata"]);
            let dr = info.get("decoded returnvalue").map(py_str).unwrap_or_else(|| "None".into());
            let _ = writeln!(out, "({}) -> {}", dc, dr);
        } else {
            let cd = info
                .get("Raw calldata")
                .or_else(|| info.get("calldata"))
                .map(py_str)
                .unwrap_or_default();
            let cd = trunc8(lstrip0(skip_chars(&cd, 8)));
            let mut rv = match info.get("Raw returnvalue") {
                Some(v) => trunc8(lstrip0(&py_str(v))),
                None => String::new(),
            };
            if rv.is_empty() {
                rv = "None".into();
            }
            let _ = writeln!(out, "({}) -> {}", p.w("2", &cd), rv);
        }
        let pad = "  ".repeat(indent + 1);
        let use_dec = decoded && info.contains_key("sload/sstore_decoded");
        let list = if use_dec {
            info.get("sload/sstore_decoded")
        } else {
            info.get("sload/sstore")
        };
        if let Some(Value::Array(a)) = list {
            for r in a {
                let Some(r) = r.as_array() else { continue };
                let op = r.first().map(py_str).unwrap_or_default();
                let opc = p.w(if op == "sstore" { "35" } else { "32" }, &op);
                let slot = r.get(1).cloned().unwrap_or(Value::Null);
                let value = r.get(2).map(py_str).unwrap_or_default();
                match (&slot, use_dec) {
                    (Value::Array(sl), true) => {
                        let mapping = format!("0x{}", lstrip0(&sl.first().map(py_str).unwrap_or_default()));
                        let key = sl.get(1).map(py_str).unwrap_or_default();
                        let _ = writeln!(out, "{pad}[{opc}] {mapping}[ {key} ]: {value}");
                    }
                    _ => {
                        let _ = writeln!(out, "{pad}[{opc}] {}: {value}", py_str(&slot));
                    }
                }
            }
        }
        if p.on {
            // extras not in Python: transient storage + logs
            // ot-parser: "tload/tstore": [[op, key, value, pc, ii]]
            if let Some(Value::Array(a)) = info.get("tload/tstore") {
                for r in a {
                    let r = r.as_array().cloned().unwrap_or_default();
                    let op = r.first().map(py_str).unwrap_or_default();
                    let key = r.get(1).map(py_str).unwrap_or_default();
                    let v = r.get(2).map(py_str).unwrap_or_default();
                    let _ = writeln!(out, "{pad}[{}] {key}: {v}", p.w(if op == "tstore" { "35" } else { "32" }, &op));
                }
            }
            for (k, c) in [("tload", "32"), ("tstore", "35")] {
                if let Some(Value::Array(a)) = info.get(k) {
                    for r in a {
                        let r = r.as_array().cloned().unwrap_or_default();
                        let key = r.first().map(py_str).unwrap_or_default();
                        let v = r.get(1).map(py_str).unwrap_or_default();
                        let _ = writeln!(out, "{pad}[{}] {key}: {v}", p.w(c, k));
                    }
                }
            }
            if let Some(Value::Array(a)) = info.get("logs") {
                for l in a {
                    let topics = l
                        .get("topics")
                        .and_then(Value::as_array)
                        .map(|t| t.iter().map(|x| trunc_hex(&py_str(x))).collect::<Vec<_>>().join(", "))
                        .unwrap_or_default();
                    let data = l.get("data").map(py_str).unwrap_or_default();
                    let data = if data.starts_with("0x") { data } else { format!("0x{data}") };
                    let _ = writeln!(out, "{pad}[{}] [{topics}] {}", p.w("1;33", "log"), p.w("2", &trunc_hex(&data)));
                }
            }
        }
    }
    for c in &t.internal_calls {
        ase(c, indent + 2, decoded, p, out);
    }
}

fn trunc_hex(s: &str) -> String {
    let n = s.chars().count();
    if n > 18 {
        let a: String = s.chars().take(10).collect();
        let b: String = s.chars().skip(n - 6).collect();
        format!("{a}…{b}")
    } else {
        s.to_string()
    }
}

fn value_nonzero(v: &Value) -> bool {
    match v {
        Value::String(s) => s.trim_start_matches("0x").trim_start_matches('0').chars().next().is_some(),
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        _ => false,
    }
}

/// Python `TraceTree.visualizeASE()` (decoded = false) or
/// `TraceTree.visualizeASE_decoded()` (decoded = true). Byte-identical.
pub fn render_text(tree: &TraceTree, decoded: bool) -> String {
    let mut s = String::new();
    ase(tree, 0, decoded, &Pal { on: false, env: None }, &mut s);
    s
}

/// Colored terminal variant of [`render_text`] (same layout plus
/// tload/tstore/log lines; reverted frames in red).
pub fn render_ansi(tree: &TraceTree, decoded: bool) -> String {
    render_ansi_env(tree, decoded, None)
}

/// [`render_ansi`] adapted to the detected EVM version: fork badge on the
/// meta line, precompile calls labelled by name (`.ecrecover`).
pub fn render_ansi_env(tree: &TraceTree, decoded: bool, env: Option<&EvmEnv>) -> String {
    let mut s = String::new();
    ase(tree, 0, decoded, &Pal { on: true, env }, &mut s);
    s
}

/// "cancun · chain 1 · geth · schedule".
pub fn env_badge(e: &EvmEnv) -> String {
    let mut v = vec![e.fork.to_string()];
    if let Some(c) = e.chain_id {
        v.push(format!("chain {c}"));
    }
    if e.client != ot_core::Client::Unknown {
        v.push(format!("{:?}", e.client).to_lowercase());
    }
    v.push(
        match e.source {
            ForkSource::Override => "override",
            ForkSource::ChainSchedule => "schedule",
            ForkSource::TraceHeuristic => "trace",
            ForkSource::Default => "default",
        }
        .into(),
    );
    v.join(" · ")
}

fn raw(t: &TraceTree, indent: usize, out: &mut String) {
    out.push_str(&" ".repeat(indent));
    out.push_str(&repr_info(&t.info));
    out.push('\n');
    for c in &t.internal_calls {
        raw(c, indent + 2, out);
    }
}

/// Python `TraceTree.visualize()` (also `str(tree)`): `str(info)` per node.
/// Lists under [`crate::pyrepr::TUPLE_LIST_KEYS`] print as tuples, as in a live run.
pub fn render_raw(tree: &TraceTree) -> String {
    let mut s = String::new();
    raw(tree, 0, &mut s);
    s
}

fn simple(t: &TraceTree, addrs: &[String], indent: usize, out: &mut String) {
    if !t.info.contains_key("meta") {
        let addr = t.info.get("addr").map(py_str).unwrap_or_default();
        let pad = "  ".repeat(indent);
        let is_in = t.info.get("addr").and_then(Value::as_str).map(|a| addrs.iter().any(|x| x == a)).unwrap_or(false);
        if is_in {
            let _ = write!(out, "{pad}\x1b[31m{addr}\x1b[0m");
        } else if t.info.get("type").and_then(Value::as_str) == Some("delegatecall") {
            let _ = write!(out, "{pad}\x1b[34m{addr}\x1b[0m");
        } else {
            let _ = write!(out, "{pad}{addr}");
        }
        if let Some(n) = t.info.get("name") {
            let _ = writeln!(out, ".{}", py_str(n));
        } else if let Some(s) = t.info.get("Selector") {
            let _ = writeln!(out, ".{}", py_str(s));
        } else {
            out.push('\n');
        }
    }
    for c in &t.internal_calls {
        simple(c, addrs, indent + 2, out);
    }
}

/// Python `TraceTree.simpleVisualize(addresses)`: address tree, addresses in
/// `addresses` red, delegatecalls blue (ANSI).
pub fn render_simple(tree: &TraceTree, addresses: &[String]) -> String {
    let mut s = String::new();
    simple(tree, addresses, 0, &mut s);
    s
}

/// Python-named alias of [`render_raw`] (`TraceTree.visualize` in traceTree.py).
pub fn visualize(tree: &TraceTree) -> String {
    render_raw(tree)
}
/// Python-named alias of `render_text(tree, false)` (`TraceTree.visualizeASE`).
pub fn visualize_ase(tree: &TraceTree) -> String {
    render_text(tree, false)
}
/// Python-named alias of `render_text(tree, true)` (`TraceTree.visualizeASE_decoded`).
pub fn visualize_ase_decoded(tree: &TraceTree) -> String {
    render_text(tree, true)
}
/// Python-named alias of [`render_simple`] (`TraceTree.simpleVisualize`).
pub fn simple_visualize(tree: &TraceTree, addresses: &[String]) -> String {
    render_simple(tree, addresses)
}
