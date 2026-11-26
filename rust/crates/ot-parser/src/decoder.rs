//! Port of `parserPackage/decoder.py` (class `decoder`).
//!
//! ABI decoding uses `alloy-dyn-abi` with eth_abi 6 output conventions:
//! ints -> JSON numbers (arbitrary precision), `bytes`/`bytesN` -> hex
//! without `0x`, addresses -> lower-case "0x.." strings, tuples/arrays -> lists.

use alloy_dyn_abi::{DynSolType, DynSolValue};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;

/// Python `decoder` class. Stateless.
#[derive(Debug, Clone, Copy, Default)]
pub struct Decoder;

/// Python `int(s, 16)` for "0x.." / ".." hex strings. Saturates at u128::MAX
/// (memory offsets that large are never real).
pub fn hex_to_u128(s: &str) -> Result<u128> {
    let h = s.trim();
    let h = h.strip_prefix("0x").or_else(|| h.strip_prefix("0X")).unwrap_or(h);
    if h.is_empty() {
        bail!("invalid literal for int() with base 16: {s:?}");
    }
    let t = h.trim_start_matches('0');
    if t.len() > 32 {
        if t.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(u128::MAX);
        }
        bail!("invalid hex {s:?}");
    }
    if t.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(t, 16).map_err(|e| anyhow!("invalid hex {s:?}: {e}"))
}

/// Python `int(s, 16)` as a JSON number (arbitrary precision, up to 2^256).
pub fn hex_to_json_int(s: &str) -> Result<Value> {
    let h = s.trim();
    let h = h.strip_prefix("0x").or_else(|| h.strip_prefix("0X")).unwrap_or(h);
    let u = alloy_primitives::U256::from_str_radix(if h.is_empty() { "0" } else { h }, 16)
        .map_err(|e| anyhow!("invalid hex {s:?}: {e}"))?;
    Ok(json_int(&u.to_string()))
}

/// Decimal digit string -> JSON number (needs serde_json `arbitrary_precision`).
pub fn json_int(dec: &str) -> Value {
    serde_json::from_str(dec).unwrap_or_else(|_| Value::String(dec.to_string()))
}

/// Python `s[a:b]` on an ASCII string with clamping.
pub(crate) fn py_slice(s: &str, a: usize, b: usize) -> &str {
    let n = s.len();
    let a = a.min(n);
    let b = b.min(n).max(a);
    s.get(a..b).unwrap_or("")
}

impl Decoder {
    pub fn new() -> Self { Decoder }

    /// Python `formatCalldataArray`.
    pub fn format_calldata_array(&self, arr: &[String]) -> String {
        arr.iter().map(|c| self.format_calldata(c)).collect()
    }

    /// Python `formatCalldata`: pad to a multiple of 64 nibbles, upper-case.
    pub fn format_calldata(&self, calldata: &str) -> String {
        self.add_padding(calldata).to_uppercase()
    }

    /// Python `addPaddingUINT256`.
    pub fn add_padding_uint256(&self, data: &str) -> String { self.add_padding(data) }

    /// Python `addPadding`: strip "0x", left-pad with '0' to a multiple of 64.
    pub fn add_padding(&self, data: &str) -> String {
        let d = data.strip_prefix("0x").unwrap_or(data);
        let r = d.len() % 64;
        if r != 0 { format!("{}{}", "0".repeat(64 - r), d) } else { d.to_string() }
    }

    /// Python `getCalldataHex(old, size, startIndexHex, calldataRead)`.
    pub fn get_calldata_hex(&self, old: &str, size: i128, start_index_hex: &str, read: &str) -> Result<String> {
        let start = hex_to_u128(start_index_hex)?;
        Ok(self.get_calldata(old, size, start.min(i64::MAX as u128) as i128, read))
    }

    /// Python `getCalldata`: splice one 32-byte CALLDATALOAD result into the
    /// reconstructed calldata hex string (no "0x", upper-case words).
    pub fn get_calldata(&self, old: &str, calldata_size: i128, start_index: i128, read: &str) -> String {
        let mut size = calldata_size;
        if size == -1 {
            size = ((old.len() / 2) as i128).max(start_index.saturating_add(32));
        }
        let old_owned;
        let old = if old.is_empty() {
            old_owned = "0".repeat((size.max(0) as usize).saturating_mul(2).min(1 << 26));
            old_owned.as_str()
        } else {
            old
        };
        let start_hex = usize::try_from((start_index.saturating_mul(2)).max(0)).unwrap_or(usize::MAX);
        let read_hex = self.format_calldata(read);
        let end_hex = start_hex.saturating_add(64);
        if end_hex as i128 > size.saturating_mul(2) {
            format!("{}{}", py_slice(old, 0, start_hex), read_hex)
        } else {
            // Python sys.exit()s when end > len(old) and size is known; we splice anyway.
            format!("{}{}{}", py_slice(old, 0, start_hex), read_hex, py_slice(old, end_hex, usize::MAX))
        }
    }

    /// Python `decodeSimpleABI(types, data)` (eth_abi.decode).
    pub fn decode_simple_abi(&self, types: &[String], data: &str) -> Result<Vec<Value>> {
        let tys = types
            .iter()
            .map(|t| DynSolType::parse(t).map_err(|e| anyhow!("bad type {t}: {e}")))
            .collect::<Result<Vec<_>>>()?;
        let d = data.strip_prefix("0x").unwrap_or(data);
        let bytes = alloy_primitives::hex::decode(d).map_err(|e| anyhow!("fromhex: {e}"))?;
        let tuple = DynSolType::Tuple(tys);
        let v = tuple.abi_decode_params(&bytes).map_err(|e| anyhow!("abi decode: {e}"))?;
        match v {
            DynSolValue::Tuple(items) => Ok(items.iter().map(sol_to_json).collect()),
            other => Ok(vec![sol_to_json(&other)]),
        }
    }

    /// Python `decodeReturn(types, memory, offset, length)`.
    pub fn decode_return(&self, types: &[String], memory: Option<&[String]>, offset: &str, length: &str) -> Result<Vec<Value>> {
        let snip = self.extract_memory(memory, offset, length)?;
        self.decode_simple_abi(types, &snip)
    }

    /// Python `extractMemory(memoryList, offset, length)` -> hex (no 0x).
    /// A missing `memory` (geth `disableMemory`) behaves like an empty list.
    pub fn extract_memory(&self, memory: Option<&[String]>, offset: &str, length: &str) -> Result<String> {
        let o = hex_to_u128(offset)?;
        let l = hex_to_u128(length)?;
        let Some(mem) = memory else { return Ok(String::new()) };
        let total: usize = mem.iter().map(|w| w.strip_prefix("0x").unwrap_or(w).len()).sum();
        let a = (o.saturating_mul(2)).min(total as u128) as usize;
        let b = (o.saturating_mul(2).saturating_add(l.saturating_mul(2))).min(total as u128) as usize;
        if a >= b {
            return Ok(String::new());
        }
        let mut out = String::with_capacity(b - a);
        let mut pos = 0usize;
        for w in mem {
            let w = w.strip_prefix("0x").unwrap_or(w);
            let (ws, we) = (pos, pos + w.len());
            pos = we;
            if we <= a { continue }
            if ws >= b { break }
            out.push_str(&w[a.saturating_sub(ws)..(b.min(we) - ws)]);
        }
        Ok(out)
    }

    /// Like [`Self::extract_memory`] but zero-pads past msize (EVM memory expansion).
    /// Padding is capped at 4 MiB; a missing `memory` still gives "".
    pub fn extract_memory_padded(&self, memory: Option<&[String]>, offset: &str, length: &str) -> Result<String> {
        let mut s = self.extract_memory(memory, offset, length)?;
        if memory.is_none() { return Ok(s) }
        let want = hex_to_u128(length)?.min(4 << 20) as usize * 2;
        if s.len() < want { s.push_str(&"0".repeat(want - s.len())) }
        Ok(s)
    }

    /// Python `get_memory_lengths(param_types, length)`: only uint/uint256/address.
    pub fn get_memory_lengths(&self, types: &[String], length: u128) -> Result<Vec<u128>> {
        let mut v = vec![];
        for t in types {
            match t.as_str() {
                "uint" | "uint256" | "address" => v.push(32),
                _ => bail!("decoder.py: Error: unknown type: {t}"),
            }
        }
        if v.iter().sum::<u128>() != length {
            bail!("decoder.py: Error: sum of memory lengths is not equal to length");
        }
        Ok(v)
    }
}

/// eth_abi 6 value -> JSON (Python `json.dumps` of the decoded list).
pub fn sol_to_json(v: &DynSolValue) -> Value {
    match v {
        DynSolValue::Bool(b) => Value::Bool(*b),
        DynSolValue::Int(i, _) => json_int(&i.to_string()),
        DynSolValue::Uint(u, _) => json_int(&u.to_string()),
        DynSolValue::FixedBytes(w, n) => Value::String(alloy_primitives::hex::encode(&w[..*n])),
        // eth_abi 6 returns lower-case hex addresses (verified against Python goldens)
        DynSolValue::Address(a) => Value::String(format!("{a:#x}")),
        DynSolValue::Function(f) => Value::String(alloy_primitives::hex::encode(f.as_slice())),
        DynSolValue::Bytes(b) => Value::String(alloy_primitives::hex::encode(b)),
        DynSolValue::String(s) => Value::String(s.clone()),
        DynSolValue::Array(a) | DynSolValue::FixedArray(a) | DynSolValue::Tuple(a) => {
            Value::Array(a.iter().map(sol_to_json).collect())
        }
        #[allow(unreachable_patterns)]
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extract() {
        let d = Decoder;
        let mem: Vec<String> = vec![
            "0".repeat(64), "0".repeat(64), format!("{:0>64}", "80"), "0".repeat(64),
            "0000000000000000000000000000000000000000047887633ebc2f527e747ec1".into(),
        ];
        let s = d.extract_memory(Some(&mem), "0x80", "0x20").unwrap();
        assert_eq!(s, mem[4]);
        let v = d.decode_simple_abi(&["uint256".into()], &s).unwrap();
        assert_eq!(serde_json::to_string(&v).unwrap(), "[1383650487862526632541847233]");
        assert_eq!(d.extract_memory(Some(&mem), "0x9f", "0x10").unwrap(), "c1");
        assert_eq!(d.extract_memory(None, "0x0", "0x20").unwrap(), "");
    }
    #[test]
    fn calldata() {
        let d = Decoder;
        let s = d.get_calldata("", 0x44, 4, "0x830eba02481b20f07cbb988312e23f3ade93cc1e");
        assert_eq!(s.len(), 8 + 64 + 64);
        assert!(s[8..72].ends_with("830EBA02481B20F07CBB988312E23F3ADE93CC1E"));
        let addr = d.decode_simple_abi(&["address".into(), "uint".into()], &s[8..]).unwrap();
        assert_eq!(addr[0], "0x830eba02481b20f07cbb988312e23f3ade93cc1e");
    }
}
