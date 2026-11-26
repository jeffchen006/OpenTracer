//! Oracle B: ethereum/tests GeneralStateTests (pinned v17.2 subset, fetched by
//! scripts/fetch_statetests.sh) executed under the revm oracle.
//!
//! Each selected (test, fork, data/gas/value index) becomes a transaction; we
//! run the same checks as A2 (oracle consistency, step_effect, tracker heights,
//! parser vs revm tree, prune invariance) and measure opcode coverage against
//! the ot_core table. Post-state roots are NOT checked (revm is the trusted
//! executor; block env differences such as basefee=0 do not matter here).

use crate::oracle::{run_with, Account, BlockParams, Tx};
use revm::primitives::{hardfork::SpecId, Address, U256};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub fn default_dir() -> PathBuf {
    std::env::var_os("OT_STATETESTS").map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/statetests/ethereum-tests/GeneralStateTests"))
}

fn u256(v: &Value) -> U256 {
    let s = v.as_str().unwrap_or("0");
    let h = s.trim_start_matches("0x");
    if s.starts_with("0x") { U256::from_str_radix(if h.is_empty() { "0" } else { h }, 16).unwrap_or_default() } else { U256::from_str_radix(s, 10).unwrap_or_default() }
}
fn u64v(v: &Value) -> u64 { u256(v).try_into().unwrap_or(u64::MAX) }
fn bytes(v: &Value) -> Vec<u8> {
    let s = v.as_str().unwrap_or("").trim_start_matches("0x");
    // some fillers carry ":raw" / labels; filled JSON is plain hex
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect()
}
fn addr(s: &str) -> Option<Address> { s.parse().ok() }

#[derive(Debug, Default, Serialize)]
pub struct BReport {
    pub files: usize,
    pub tests: usize,
    pub runs: usize,
    pub steps: usize,
    pub skipped: usize,
    pub executed_ops: BTreeSet<String>,
    pub check_fail: BTreeMap<String, (usize, String)>,
    pub first_fail: BTreeMap<String, usize>,
}

impl BReport {
    /// ot_core opcodes that are executable in Prague (non-EOF, not Osaka/Amsterdam-only).
    pub fn coverage(&self) -> (usize, usize, Vec<&'static str>) {
        let want: Vec<&'static str> = ot_core::OPCODES.iter().flatten()
            .filter(|o| o.fork <= ot_core::Fork::Cancun)
            .map(|o| o.name).collect();
        // match by byte: geth names 0x44 DIFFICULTY, SHA3 aliases, etc.
        let seen: BTreeSet<u8> = self.executed_ops.iter().filter_map(|n| ot_core::by_name(n)).map(|o| o.byte).collect();
        let missing: Vec<&'static str> = want.iter().copied().filter(|n| !ot_core::by_name(n).map_or(false, |o| seen.contains(&o.byte))).collect();
        (want.len() - missing.len(), want.len(), missing)
    }
    pub fn summary(&self) -> String {
        let (c, n, miss) = self.coverage();
        let undefined = self.executed_ops.iter().filter(|o| o.ends_with("not defined")).count();
        format!("{} files, {} tests, {} runs, {} steps, {} skipped; opcode coverage {}/{} ({:.1}%) missing {:?}; {} distinct undefined bytes executed; checks failing: {:?}",
            self.files, self.tests, self.runs, self.steps, self.skipped, c, n, 100.0 * c as f64 / n as f64, miss, undefined,
            self.first_fail)
    }
    pub fn summary_json(&self) -> Value {
        let (c, n, miss) = self.coverage();
        serde_json::json!({"files": self.files, "tests": self.tests, "runs": self.runs, "steps": self.steps, "coverage": c, "of": n, "missing": miss, "first_fail": self.first_fail, "check_fail": self.check_fail})
    }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    v.sort();
    for p in v { if p.is_dir() { files(&p, out) } else if p.extension().map_or(false, |e| e == "json") { out.push(p) } }
}

/// Run oracle B. `per_test`: max post entries per test (env OT_B_PER_TEST, default 2).
/// `max_files`: env OT_B_MAX_FILES (default all). `OT_B_MAX_GAS`: clamp the tx gas limit.
pub fn run_b(dir: &Path) -> Option<BReport> {
    let mut fs = vec![];
    files(dir, &mut fs);
    if fs.is_empty() { return None }
    let per_test: usize = std::env::var("OT_B_PER_TEST").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
    let max_files: usize = std::env::var("OT_B_MAX_FILES").ok().and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let max_gas: u64 = std::env::var("OT_B_MAX_GAS").ok().and_then(|s| s.parse().ok()).unwrap_or(u64::MAX);
    let stride = (fs.len() / max_files.min(fs.len()).max(1)).max(1);
    let mut rep = BReport::default();
    for f in fs.iter().step_by(stride) {
        let Ok(txt) = std::fs::read_to_string(f) else { continue };
        let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&txt) else { continue };
        rep.files += 1;
        for (_name, t) in m {
            rep.tests += 1;
            let post = &t["post"];
            let (fork, spec) = match ["Prague", "Cancun", "Shanghai"].iter().find(|k| post.get(**k).is_some()) {
                Some(&"Prague") => ("Prague", SpecId::PRAGUE), Some(&"Cancun") => ("Cancun", SpecId::CANCUN),
                Some(_) => ("Shanghai", SpecId::SHANGHAI), None => { rep.skipped += 1; continue }
            };
            let mut world = vec![];
            if let Some(pre) = t["pre"].as_object() {
                for (a, acc) in pre {
                    let Some(address) = addr(a) else { continue };
                    let storage = acc["storage"].as_object().map(|s| s.iter().map(|(k, v)| (u256(&Value::String(k.clone())), u256(v))).collect()).unwrap_or_default();
                    world.push(Account { address, balance: u256(&acc["balance"]), nonce: u64v(&acc["nonce"]), code: bytes(&acc["code"]), storage });
                }
            }
            let tx = &t["transaction"];
            let Some(from) = tx["sender"].as_str().and_then(addr) else { rep.skipped += 1; continue };
            let to = tx["to"].as_str().filter(|s| !s.is_empty()).and_then(addr);
            let env = &t["env"];
            let bp = BlockParams {
                number: u64v(&env["currentNumber"]), timestamp: u64v(&env["currentTimestamp"]),
                gas_limit: u64v(&env["currentGasLimit"]),
                coinbase: env["currentCoinbase"].as_str().and_then(addr).unwrap_or_default(),
                prevrandao: Some(u256(&env["currentRandom"]).to_be_bytes::<32>()), old_geth_names: false,
            };
            for p in post[fork].as_array().into_iter().flatten().take(per_test) {
                let ix = &p["indexes"];
                let g = |k: &str, i: &str| tx[k].as_array().and_then(|a| a.get(ix[i].as_u64().unwrap_or(0) as usize)).cloned().unwrap_or(Value::Null);
                let txv = Tx { from, to, value: u256(&g("value", "value")), input: bytes(&g("data", "data")), gas: u64v(&g("gasLimit", "gas")) };
                // bounded mode: clamp (not skip) the gas limit; revm stays the ground truth
                let mut txv = txv;
                txv.gas = txv.gas.min(max_gas);
                let t0 = std::time::Instant::now();
                let r = run_with(&world, &txv, spec, &bp);
                if r.truncated { rep.skipped += 1; continue }
                rep.runs += 1;
                let logs = &r.trace.struct_logs;
                rep.steps += logs.len();
                for l in logs { if !rep.executed_ops.contains(&l.op) { rep.executed_ops.insert(l.op.clone()); } }
                let next = crate::a2::next_in_frame(logs);
                if std::env::var("OT_B_DUMP").is_ok() {
                    for (i, l) in logs.iter().enumerate() { eprintln!("{i} d{} pc{} {} {:?} {:?}", l.depth, l.pc, l.op, l.stack.as_ref().map(|s| s.iter().rev().take(4).cloned().collect::<Vec<_>>()), l.error) }
                    eprintln!("GT {}", serde_json::to_string_pretty(&r.root).unwrap());
                    let mut ctx = ot_parser::ParseCtx::default(); ctx.nonces = r.nonces.clone();
                    if let Ok(t) = ot_parser::parse(&r.meta, &r.trace, &ctx) { eprintln!("PARSED {}", serde_json::to_string_pretty(&t).unwrap()) }
                }
                let mut fails: Vec<(String, String)> = vec![];
                if let Err(e) = crate::a2::check_oracle(&r) { fails.push(("oracle".into(), e)) }
                if let Err(e) = crate::a2::check_effect(logs, &next) { fails.push(("effect".into(), e)) }
                if let Err(e) = crate::a2::check_tracker(&r, &next) { fails.push(("tracker".into(), e)) }
                fails.extend(crate::treecmp::check_parser(&r));
                let short = f.strip_prefix(dir).unwrap_or(f).display().to_string();
                if let Some((k, _)) = fails.first() { *rep.first_fail.entry(k.clone()).or_default() += 1 }
                let dt = t0.elapsed().as_secs_f64();
                if dt > 2.0 { eprintln!("B slow: {short} {:.1}s {} steps", dt, logs.len()) }
                for (k, m) in fails {
                    let e = rep.check_fail.entry(k).or_insert((0, format!("{short} {:?}: {m}", ix)));
                    e.0 += 1;
                }
            }
        }
    }
    Some(rep)
}
