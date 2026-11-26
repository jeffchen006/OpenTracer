//! Turn raw node output (geth, erigon, reth, anvil, nethermind, Python cache files)
//! into `ot_core::Trace` / `TxMeta`.

use anyhow::{anyhow, bail, Context, Result};
use ot_core::{Client, StructLog, Trace, TxMeta};
use serde::Serialize;
use serde_json::{Map, Value};
use std::path::Path;

/// Number from a JSON number, "0x.." hex string, or decimal string.
pub fn as_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)),
        Value::String(s) => parse_u64(s),
        Value::Bool(b) => Some(*b as u64),
        _ => None,
    }
}

/// Parse "0x1a" / "26".
pub fn parse_u64(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        if h.is_empty() { return Some(0) }
        u64::from_str_radix(h, 16).ok()
    } else {
        s.parse().ok()
    }
}

/// How a node writes stack words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum StackFormat {
    /// "0x80" (geth, reth, anvil, erigon >= 2, besu "0x00..80").
    Hex0x,
    /// "0000..0080" without 0x (hardhat, nethermind).
    HexBare,
    /// "128" (old geth / erigon builds; Python converts with `hex(int(x))`).
    Decimal,
}

/// Trace dialect of one node client (from `web3_clientVersion`, refined by sniffing the trace).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Dialect {
    pub client: Client,
    pub stack: StackFormat,
    /// Added to every depth (1 when the node counts from 0).
    pub depth_offset: u64,
    /// Rename ops to geth names (SHA3 -> KECCAK256, SUICIDE -> SELFDESTRUCT, lower case -> upper).
    pub geth_names: bool,
    /// `error: {"message": m}` -> `"m"` (geth writes a string).
    pub error_as_string: bool,
}

impl Dialect {
    /// Defaults for a client; `Unknown` changes nothing (safe for Python cache files).
    pub fn for_client(client: Client) -> Self {
        let foreign = !matches!(client, Client::Geth | Client::Reth | Client::Anvil | Client::Unknown);
        Dialect {
            client,
            stack: if matches!(client, Client::Hardhat | Client::Nethermind) { StackFormat::HexBare } else { StackFormat::Hex0x },
            depth_offset: 0,
            geth_names: foreign,
            error_as_string: foreign,
        }
    }

    /// Client defaults, then sniff stack format and depth base from the trace itself.
    pub fn detect(client: Client, logs: &[Value]) -> Self {
        let mut d = Self::for_client(client);
        // Evidence per bare word (no 0x): a-f or a 64-digit word with a leading zero is hex
        // (decimal has no leading zeros); a shorter all-digit word is decimal. A 64-digit word
        // without a leading zero (e.g. 10^63+7) proves nothing.
        let (mut bare_hex, mut bare_digits, mut prefixed) = (false, false, false);
        let mut min_depth = u64::MAX;
        for l in logs {
            if let Some(dep) = l.get("depth").and_then(as_u64) {
                min_depth = min_depth.min(dep);
            }
            for w in l.get("stack").and_then(|s| s.as_array()).into_iter().flatten() {
                if let Value::String(w) = w {
                    if w.starts_with("0x") || w.starts_with("0X") {
                        prefixed = true;
                    } else if is_bare_hex(w) {
                        bare_hex = true;
                    } else if w.len() < 64 {
                        bare_digits = true;
                    }
                }
            }
        }
        let hex_client = matches!(client, Client::Hardhat | Client::Nethermind);
        if bare_hex {
            d.stack = StackFormat::HexBare;
        } else if bare_digits {
            d.stack = StackFormat::Decimal;
        } else if !prefixed && !hex_client {
            // only ambiguous words (or none): Python reads words without 0x as decimal
            d.stack = StackFormat::Decimal;
        } else if prefixed {
            d.stack = StackFormat::Hex0x;
        }
        if min_depth == 0 {
            d.depth_offset = 1;
        }
        d
    }
}

/// Stack word as minimal "0x.." hex ("0x0" for zero), as geth writes it.
pub fn norm_stack_word_as(v: &Value, f: StackFormat) -> String {
    match v {
        Value::String(s) => {
            let s = s.trim();
            if s.starts_with("0x") || s.starts_with("0X") {
                ot_core::hex::norm(s)
            } else if f == StackFormat::Decimal && s.bytes().all(|c| c.is_ascii_digit()) {
                ot_core::hex::norm(s) // decimal -> hex, like Python hex(int(x))
            } else {
                ot_core::hex::norm(&format!("0x{s}"))
            }
        }
        Value::Number(n) => match n.as_u64() {
            Some(u) => format!("{u:#x}"),
            None => ot_core::hex::norm(&n.to_string()),
        },
        _ => "0x0".into(),
    }
}

/// Bare (no 0x) stack word that can only be hex: has a-f, or is 64 digits with a leading zero.
fn is_bare_hex(w: &str) -> bool {
    w.bytes().any(|c| c.is_ascii_alphabetic()) || (w.len() == 64 && w.starts_with('0'))
}

/// Stack word with the format guessed from the word alone (see [`is_bare_hex`]; else decimal).
pub fn norm_stack_word(v: &Value) -> String {
    let f = match v.as_str() {
        Some(s) if !s.starts_with("0x") && is_bare_hex(s) => StackFormat::HexBare,
        _ => StackFormat::Decimal,
    };
    norm_stack_word_as(v, f)
}

fn geth_op_name(op: &str) -> String {
    let up = op.to_ascii_uppercase();
    match up.as_str() {
        "SHA3" => "KECCAK256".into(),
        "SUICIDE" => "SELFDESTRUCT".into(),
        "RANDOM" => "PREVRANDAO".into(),
        _ if up.starts_with("OPCODE ") || up.starts_with("0X") => op.to_string(),
        _ => up,
    }
}

/// Memory as 32-byte words without 0x. Accepts a list of words or one hex string.
fn memory_words(m: &Value) -> Option<Vec<String>> {
    match m {
        Value::Array(a) => Some(
            a.iter()
                .map(|w| {
                    let s = w.as_str().unwrap_or("");
                    s.strip_prefix("0x").unwrap_or(s).to_ascii_lowercase()
                })
                .collect(),
        ),
        Value::String(s) => {
            let h = s.strip_prefix("0x").unwrap_or(s).to_ascii_lowercase();
            Some(h.as_bytes().chunks(64).map(|c| format!("{:0<64}", String::from_utf8_lossy(c))).collect())
        }
        _ => None,
    }
}

fn struct_log(v: &Value, d: &Dialect) -> Result<StructLog> {
    let o = v.as_object().ok_or_else(|| anyhow!("structLog is not an object"))?;
    let num = |k: &str| o.get(k).and_then(as_u64);
    let mut op = match o.get("op") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => {
            let b = n.as_u64().unwrap_or(0xfe) as u8;
            ot_core::by_byte(b).map(|i| i.name.to_string()).unwrap_or_else(|| format!("opcode {b:#x}"))
        }
        _ => o.get("opName").and_then(|x| x.as_str()).unwrap_or("INVALID").to_string(),
    };
    if d.geth_names {
        op = geth_op_name(&op);
    }
    let stack = o.get("stack").and_then(|s| s.as_array()).map(|a| a.iter().map(|w| norm_stack_word_as(w, d.stack)).collect());
    let memory = o.get("memory").and_then(memory_words);
    let storage = o.get("storage").and_then(|s| s.as_object()).cloned();
    let return_data = o.get("returnData").and_then(|s| s.as_str()).map(String::from);
    let error = match o.get("error") {
        None | Some(Value::Null) => None,
        Some(Value::String(e)) if e.is_empty() => None,
        Some(Value::Object(e)) if d.error_as_string && e.get("message").map_or(false, |m| m.is_string()) => Some(e["message"].clone()),
        Some(e) => Some(e.clone()),
    };
    Ok(StructLog {
        pc: num("pc").unwrap_or(0),
        op,
        gas: num("gas").unwrap_or(0),
        gas_cost: num("gasCost"),
        depth: num("depth").ok_or_else(|| anyhow!("structLog without depth"))? + d.depth_offset,
        stack,
        memory,
        storage,
        return_data,
        refund: num("refund"),
        error,
    })
}

/// Build a `Trace` from any of: a `debug_traceTransaction` result, a full JSON-RPC
/// response (`{"result": ...}`), or a dict read from a Python `.json.gz` cache.
/// The dialect is sniffed from the trace (client unknown).
pub fn trace_from_value(v: &Value) -> Result<Trace> {
    Ok(trace_from_value_client(v, Client::Unknown)?.0)
}

/// Like [`trace_from_value`], with the node client known (from `web3_clientVersion`).
pub fn trace_from_value_client(v: &Value, client: Client) -> Result<(Trace, Dialect)> {
    let mut v = v;
    if let Some(err) = v.get("error").filter(|_| v.get("structLogs").is_none()) {
        bail!("RPC error: {err}")
    }
    while v.get("structLogs").is_none() {
        match v.get("result") {
            Some(r) => v = r,
            None => bail!("no structLogs in trace (is the node's struct logger enabled?)"),
        }
    }
    let o = v.as_object().unwrap();
    let logs = o["structLogs"].as_array().ok_or_else(|| anyhow!("structLogs is not a list"))?;
    let d = Dialect::detect(client, logs);
    let struct_logs =
        logs.iter().enumerate().map(|(i, l)| struct_log(l, &d).with_context(|| format!("structLogs[{i}]"))).collect::<Result<_>>()?;
    let return_value = match o.get("returnValue") {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let trace = Trace {
        gas: o.get("gas").and_then(as_u64).unwrap_or(0),
        failed: o.get("failed").and_then(|f| f.as_bool()).unwrap_or(false),
        return_value,
        struct_logs,
    };
    Ok((trace, d))
}

/// Trace → JSON value in Python's cache layout (no `gasCost: null` keys).
pub fn trace_to_value(t: &Trace) -> Value {
    let mut v = serde_json::to_value(t).expect("trace serializes");
    if let Some(logs) = v.get_mut("structLogs").and_then(|l| l.as_array_mut()) {
        for l in logs {
            if let Some(o) = l.as_object_mut() {
                // `remove` is swap_remove under preserve_order: it would reorder keys.
                o.retain(|k, v| !(k == "gasCost" && v.is_null()));
            }
        }
    }
    v
}

/// Read a trace from a file: `.json.gz` (Python cache, gzip+pickle; plain gzip JSON is
/// accepted too) or `.json` (RPC result or response).
pub fn read_trace_file(path: impl AsRef<Path>) -> Result<Trace> {
    let v = read_any_json(path)?;
    trace_from_value(&v)
}

/// Read `.json.gz` (pickle or JSON inside), `.pickle`, or plain JSON.
pub fn read_any_json(path: impl AsRef<Path>) -> Result<Value> {
    let path = path.as_ref();
    let raw = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let raw = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut out = vec![];
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&raw[..]), &mut out)?;
        out
    } else {
        raw
    };
    if raw.first() == Some(&0x80) {
        crate::compressor::pickle_loads(&raw)
    } else {
        Ok(serde_json::from_slice(&raw).with_context(|| format!("parse JSON {}", path.display()))?)
    }
}

/// Build `TxMeta` from `eth_getTransactionByHash` (+ optional receipt) objects.
pub fn tx_meta_from_rpc(tx: &Value, receipt: Option<&Value>) -> Result<TxMeta> {
    let o = tx.as_object().ok_or_else(|| anyhow!("transaction not found"))?;
    let s = |m: &Map<String, Value>, k: &str| m.get(k).and_then(|x| x.as_str()).map(|x| x.to_ascii_lowercase());
    let value = match o.get("value") {
        Some(Value::Number(n)) => format!("{:#x}", n.as_u64().unwrap_or(0)),
        Some(Value::String(v)) if !v.starts_with("0x") => ot_core::hex::norm(v),
        Some(Value::String(v)) => v.clone(),
        _ => "0x0".into(),
    };
    let input = o.get("input").or_else(|| o.get("data")).and_then(|x| x.as_str()).unwrap_or("0x").to_string();
    let status = receipt.and_then(|r| r.get("status")).and_then(as_u64);
    let block_number = o
        .get("blockNumber")
        .and_then(as_u64)
        .or_else(|| receipt.and_then(|r| r.get("blockNumber")).and_then(as_u64))
        .unwrap_or(0);
    Ok(TxMeta {
        hash: s(o, "hash").or_else(|| receipt.and_then(|r| r.as_object()).and_then(|r| s(r, "transactionHash"))).unwrap_or_default(),
        from: s(o, "from").unwrap_or_default(),
        to: s(o, "to"),
        input,
        value,
        gas: o.get("gas").and_then(as_u64).unwrap_or(0),
        block_number,
        status,
    })
}

/// Read a meta file: a `TxMeta` JSON, `{"tx": .., "receipt": ..}`, or a raw
/// `eth_getTransactionByHash` object / response.
pub fn read_tx_meta_file(path: impl AsRef<Path>) -> Result<TxMeta> {
    let v = read_any_json(path)?;
    tx_meta_from_value(&v)
}

/// See [`read_tx_meta_file`].
pub fn tx_meta_from_value(v: &Value) -> Result<TxMeta> {
    let v = v.get("result").unwrap_or(v);
    if let (Some(tx), r) = (v.get("tx").or_else(|| v.get("transaction")), v.get("receipt")) {
        return tx_meta_from_rpc(tx, r);
    }
    if v.get("blockNumber").map_or(false, |b| b.is_number()) && v.get("gas").map_or(false, |g| g.is_number()) {
        if let Ok(m) = serde_json::from_value::<TxMeta>(v.clone()) { return Ok(m) }
    }
    tx_meta_from_rpc(v, Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn words() {
        assert_eq!(norm_stack_word(&json!("255")), "0xff");
        assert_eq!(norm_stack_word(&json!("0xAB")), "0xab");
        assert_eq!(norm_stack_word(&json!(16)), "0x10");
        assert_eq!(norm_stack_word(&json!(format!("{:0>64}", "ff"))), "0xff");
        assert_eq!(norm_stack_word(&json!(format!("{:0>64}", "80"))), "0x80", "padded hex, digits only");
        // 64-digit decimal (10^63+7): decimal, like Python hex(int(x))
        let d = "1000000000000000000000000000000000000000000000000000000000000007";
        assert_eq!(norm_stack_word(&json!(d)), "0x26e4d30eccc3215dd8f3157d27e23acbdcfe68000000000000007");
        let logs = vec![json!({"depth": 1, "stack": [d, "5"]})];
        let dl = Dialect::detect(Client::Erigon, &logs);
        assert_eq!(dl.stack, StackFormat::Decimal);
        assert_eq!(norm_stack_word_as(&json!(d), dl.stack), "0x26e4d30eccc3215dd8f3157d27e23acbdcfe68000000000000007");
        // only the ambiguous word: decimal (Python)
        assert_eq!(Dialect::detect(Client::Unknown, &[json!({"depth": 1, "stack": [d]})]).stack, StackFormat::Decimal);
    }
}
