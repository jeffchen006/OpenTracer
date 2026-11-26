//! Port of `TxSpectorTranslator/translator.py` (`TxSpectorTranslator.parseLogs`) and
//! `main.py feature2()`.
//!
//! Deviation: Python exits on opcodes it does not list (TLOAD, BLOBHASH, PUSH0
//! is listed, ...). Here every opcode that pushes one value prints that value,
//! all others print nothing, so every EVM opcode is supported. Output for
//! traces Python can translate is unchanged.

use crate::app::App;
use anyhow::{bail, Context, Result};
use num_bigint::BigUint;
use serde_json::Value;
use std::collections::HashMap;

fn big(h: &str) -> Result<BigUint> {
    let h = h.trim_start_matches("0x");
    if h.is_empty() {
        bail!("invalid literal for int() with base 16: ''")
    }
    BigUint::parse_bytes(h.as_bytes(), 16).with_context(|| format!("invalid hex {h:?}"))
}

fn uint(h: &str) -> Result<usize> {
    let b = big(h)?;
    usize::try_from(&b).map_err(|_| anyhow::anyhow!("offset too large: {h}"))
}

/// Python `decoder.extractMemory(memoryList, offset, length)` → hex snippet (no 0x).
pub fn extract_memory(memory: Option<&Value>, offset: &str, length: &str) -> Result<String> {
    let whole: String = memory
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .map(|w| w.as_str().unwrap_or("").trim_start_matches("0x").to_string())
        .collect();
    let (o, l) = (uint(offset)? * 2, uint(length)? * 2);
    let start = o.min(whole.len());
    let end = (o.saturating_add(l)).min(whole.len());
    Ok(whole[start..end].to_string())
}

fn mem_value(memory: Option<&Value>, offset: &str, length: &str) -> Result<BigUint> {
    let h = extract_memory(memory, offset, length)?;
    if h.is_empty() { Ok(BigUint::default()) } else { big(&h) }
}

fn stack(l: &Value, k: usize) -> Result<&str> {
    let s = l["stack"].as_array().context("structLog without stack")?;
    s.len().checked_sub(k).and_then(|i| s[i].as_str()).with_context(|| format!("stack[-{k}] missing at pc {}", l["pc"]))
}

fn depth(l: &Value) -> u64 { l["depth"].as_u64().unwrap_or(0) }

/// Python `TxSpectorTranslator().parseLogs(trace)`.
pub fn parse_logs(trace: &Value) -> Result<String> {
    let logs = trace["structLogs"].as_array().context("no structLogs")?;
    let mut reserved: HashMap<u64, (String, String, Option<String>, Option<String>)> = HashMap::new();
    let mut last_return: (u64, BigUint) = (0, BigUint::default());
    let mut out = String::new();
    let n = logs.len() as i64;
    let (mut ii, mut handled): (i64, i64) = (-1, -1);
    while ii < n - 1 {
        ii += 1;
        let i = ii as usize;
        let l = &logs[i];
        let pc = &l["pc"];
        let mut op = l["op"].as_str().unwrap_or("").to_string();
        if op == "KECCAK256" {
            op = "SHA3".into();
        }
        if ii != 0 && ii != handled {
            let (ld, d) = (depth(&logs[i - 1]), depth(l));
            if ld > d {
                if let Some((to_add, rop, ro, rl)) = reserved.get(&d).cloned() {
                    let call_result = big(stack(l, 1)?)?;
                    if matches!(rop.as_str(), "CALL" | "STATICCALL" | "CALLCODE" | "DELEGATECALL") {
                        let mut rv = mem_value(l.get("memory"), ro.as_deref().unwrap(), rl.as_deref().unwrap())?;
                        if rv == BigUint::default() && last_return.0 == ld && logs[i - 1]["op"] == "RETURN" {
                            rv = last_return.1.clone();
                        }
                        out.push_str(&format!("{to_add}{call_result},{rv}\n"));
                    } else {
                        out.push_str(&format!("{to_add}{}\n", stack(l, 1)?));
                    }
                    handled = ii;
                    reserved.remove(&d);
                    ii -= 1;
                    continue;
                } else {
                    bail!("Error: depth mismatch, pc = {pc}, ii = {ii}, lastDepth = {ld}, depth = {d}")
                }
            }
        }
        let mut to_add = format!("{pc};{op};");
        let next = logs.get(i + 1);
        let next_top = || -> Result<BigUint> { big(stack(next.context("no next structLog")?, 1)?) };
        match op.as_str() {
            "CALLDATACOPY" | "CODECOPY" | "RETURNDATACOPY" => {
                let v = mem_value(next.and_then(|x| x.get("memory")), stack(l, 1)?, stack(l, 3)?)?;
                to_add += &v.to_string();
            }
            "EXTCODECOPY" => {
                let v = mem_value(next.and_then(|x| x.get("memory")), stack(l, 2)?, stack(l, 4)?)?;
                to_add += &v.to_string();
            }
            "CREATE" | "CREATE2" => {
                reserved.insert(depth(l), (to_add, op.clone(), None, None));
                continue;
            }
            "CALL" | "CALLCODE" | "STATICCALL" | "DELEGATECALL" => {
                let (ro, rl) = if op == "CALL" || op == "CALLCODE" { (stack(l, 6)?, stack(l, 7)?) } else { (stack(l, 5)?, stack(l, 6)?) };
                let nx = next.context("call is the last structLog")?;
                if depth(l) == depth(nx) {
                    // precompile / no code: result is on the next step
                    let ok = big(stack(nx, 1)?)?;
                    let rv = mem_value(nx.get("memory"), ro, rl)?;
                    to_add += &format!("{ok},{rv}");
                } else {
                    if reserved.contains_key(&depth(l)) {
                        println!("Error: depth {} is already reserved", depth(l));
                    }
                    reserved.insert(depth(l), (to_add, op.clone(), Some(ro.to_string()), Some(rl.to_string())));
                    continue;
                }
            }
            "RETURN" | "REVERT" => {
                let v = mem_value(l.get("memory"), stack(l, 1)?, stack(l, 2)?)?;
                to_add += &v.to_string();
                last_return = (depth(l), v);
            }
            o if o.starts_with("PUSH") => to_add += &next_top()?.to_string(),
            // Pure stack/arith ops: Python prints nothing.
            "ADD" | "MUL" | "SUB" | "DIV" | "SDIV" | "MOD" | "SMOD" | "ADDMOD" | "MULMOD" | "EXP" | "SIGNEXTEND" | "LT" | "GT"
            | "SLT" | "SGT" | "EQ" | "ISZERO" | "AND" | "OR" | "XOR" | "NOT" | "BYTE" | "SHL" | "SHR" | "SAR" | "POP"
            | "MSTORE" | "MSTORE8" | "SSTORE" | "JUMP" | "JUMPI" | "JUMPDEST" | "STOP" | "SELFDESTRUCT" => {}
            o if o.starts_with("DUP") || o.starts_with("SWAP") || o.starts_with("LOG") => {}
            o => {
                // SHA3, ADDRESS, ..., GAS (Python list) and every newer opcode that pushes one word.
                let info = ot_core::by_name(if o == "SHA3" { "KECCAK256" } else { o });
                let pushes = match info {
                    Some(i) => i.outputs == 1 && !i.is_dup(),
                    None => matches!(o, "TXGASPRICE"),
                };
                if pushes && next.is_some() {
                    to_add += &next_top()?.to_string();
                }
            }
        }
        out.push_str(&to_add);
        out.push('\n');
    }
    Ok(out)
}

/// Python `feature2()`.
pub async fn feature2(app: &App, tx_hash: &str) -> Result<()> {
    // step 1: fetch the trace
    app.store_a_trace(tx_hash).await?;
    // step 2: read the trace and translate it to TxSpector desired format
    let trace = ot_fetch::read_a_trace(&app.root, tx_hash)?.context("trace not cached")?;
    let translated = parse_logs(&ot_fetch::trace_to_value(&trace))?;
    let dir = app.root.join("TxSpectorTranslator");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("Trace2InvTranslated.txt"), &translated)?;
    // step 3: compare with the ground truth (demo input of TxSpector)
    let gt = dir.join(format!("{tx_hash}.txt"));
    let ground = std::fs::read_to_string(&gt).with_context(|| format!("read ground truth {}", gt.display()))?;
    if translated == ground.clone() + "\n" {
        println!("The translated result of Trace2Inv is the same as the input required by TxSpector");
    } else {
        println!("The translated result of Trace2Inv is different from the input required by TxSpector");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn simple() {
        let t = json!({"structLogs": [
            {"pc":0,"op":"PUSH1","gas":1,"depth":1,"stack":[]},
            {"pc":2,"op":"TLOAD","gas":1,"depth":1,"stack":["0x60"]},
            {"pc":3,"op":"STOP","gas":1,"depth":1,"stack":["0x7"]}
        ]});
        assert_eq!(parse_logs(&t).unwrap(), "0;PUSH1;96\n2;TLOAD;7\n3;STOP;\n");
    }
}
