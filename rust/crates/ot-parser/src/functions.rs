//! Port of `parserPackage/functions.py` plus the function-signature map
//! builders of `crawlEtherscan.Contract2funcSigMap2` / `analyzer.contract2funcSigMap`.

use anyhow::{Context, Result};
use indexmap::IndexMap;
use ot_core::Trace;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// Python `addLeadningZeroFuncSelector`: "0x95ea7b3" -> "0x095ea7b3".
pub fn add_leadning_zero_func_selector(s: &str) -> String {
    let head = s.get(0..2).unwrap_or(s);
    let tail = s.get(2..).unwrap_or("");
    let pad = 10usize.saturating_sub(s.len());
    format!("{head}{}{tail}", "0".repeat(pad))
}

/// Correctly spelled alias of [`add_leadning_zero_func_selector`].
pub fn add_leading_zero_func_selector(s: &str) -> String { add_leadning_zero_func_selector(s) }

/// Python `getTrace(jsonFile)`: load a `debug_traceTransaction` result.
pub fn get_trace(path: impl AsRef<Path>) -> Result<Trace> {
    let p = path.as_ref();
    let txt = std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
    let v: Value = serde_json::from_str(&txt)?;
    // accept both the bare result and a JSON-RPC envelope {"result": {...}}
    let v = match v.get("result") { Some(r) if r.get("structLogs").is_some() => r.clone(), _ => v };
    Ok(serde_json::from_value(v)?)
}

/// One entry of a Python funcSigMap: `(name, input_types, output_types, readOnly)`.
/// Serialises as the Python tuple `[name, [inputs], [outputs], readOnly]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuncSpec(pub String, pub Vec<String>, pub Vec<String>, #[serde(default)] pub bool);

impl FuncSpec {
    pub fn name(&self) -> &str { &self.0 }
    pub fn inputs(&self) -> &[String] { &self.1 }
    pub fn outputs(&self) -> &[String] { &self.2 }
}

/// selector ("0xa9059cbb", or "constructor") -> spec. Insertion order = ABI order.
pub type FuncSigMap = IndexMap<String, FuncSpec>;

/// Python `CrawlEtherscan.Contract2funcSigMap2(addr, abi)`: build the map from
/// an Etherscan ABI JSON array. Functions whose FIRST input is a tuple are
/// skipped (same quirk as Python); the constructor is stored under "constructor".
pub fn contract2func_sig_map2(abi: &Value) -> FuncSigMap {
    let mut m = FuncSigMap::new();
    let abi = match abi {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    };
    let Some(items) = abi.as_array() else { return m };
    for f in items {
        let ty = f.get("type").and_then(Value::as_str).unwrap_or("function");
        let types = |k: &str| -> Vec<String> {
            f.get(k).and_then(Value::as_array).map(|a| {
                a.iter().map(|i| i.get("type").and_then(Value::as_str).unwrap_or("").to_string()).collect()
            }).unwrap_or_default()
        };
        if ty == "constructor" {
            m.insert("constructor".into(), FuncSpec("constructor".into(), types("inputs"), vec![], false));
        } else if ty == "function" {
            let read_only = match f.get("stateMutability").and_then(Value::as_str) {
                Some(s) => s == "view" || s == "pure",
                None => f.get("constant").and_then(Value::as_bool).unwrap_or(false),
            };
            let name = f.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let inputs = types("inputs");
            if inputs.first().map_or(false, |t| t.contains("tuple")) {
                continue;
            }
            let sig = format!("{name}({})", inputs.join(","));
            let sel = format!("0x{}", alloy_primitives::hex::encode(&alloy_primitives::keccak256(sig.as_bytes())[..4]));
            m.insert(sel, FuncSpec(name, inputs, types("outputs"), read_only));
        }
    }
    m
}

/// Build a FuncSpec from a text signature "transfer(address,uint256)"
/// (4byte / openchain style; outputs unknown). Rust extension.
pub fn spec_from_signature(sig: &str) -> Option<FuncSpec> {
    let open = sig.find('(')?;
    let name = sig[..open].trim().to_string();
    let inner = sig[open + 1..].strip_suffix(')')?;
    let mut inputs = vec![];
    let (mut depth, mut cur) = (0i32, String::new());
    for c in inner.chars() {
        match c {
            '(' => { depth += 1; cur.push(c) }
            ')' => { depth -= 1; cur.push(c) }
            ',' if depth == 0 => { inputs.push(std::mem::take(&mut cur)) }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() { inputs.push(cur) }
    Some(FuncSpec(name, inputs.into_iter().map(|s| s.trim().to_string()).collect(), vec![], false))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sel() {
        assert_eq!(add_leadning_zero_func_selector("0x95ea7b3"), "0x095ea7b3");
        assert_eq!(add_leadning_zero_func_selector("0xa9059cbb"), "0xa9059cbb");
        let abi = serde_json::json!([
            {"type":"function","name":"transfer","inputs":[{"type":"address"},{"type":"uint256"}],
             "outputs":[{"type":"bool"}],"stateMutability":"nonpayable"},
            {"type":"function","name":"t","inputs":[{"type":"tuple"}],"outputs":[],"constant":true},
            {"type":"constructor","inputs":[{"type":"uint8"}]}
        ]);
        let m = contract2func_sig_map2(&abi);
        assert_eq!(m["0xa9059cbb"].0, "transfer");
        assert_eq!(m.len(), 2);
        assert_eq!(spec_from_signature("f(uint256,(address,bool)[])").unwrap().1, vec!["uint256", "(address,bool)[]"]);
    }
}
