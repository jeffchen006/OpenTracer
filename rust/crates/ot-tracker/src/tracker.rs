//! Port of `trackerPackage/tracker.py` (class `tracker`).

use crate::datasource::{Atom, DataSource, Source, SrcRef};
use crate::effect::{infer_dupn, infer_swapped, step_effect};
use crate::memory_tracker::MemoryTracker;
use crate::stack_tracker::{Bound, StackEntry, StackTracker};
use crate::storage_tracker::StorageTracker;
use indexmap::IndexMap;
use num_bigint::{BigInt, BigUint};
use num_traits::{ToPrimitive, Zero};
use ot_core::{by_name, StructLog};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Python preimage tuple `(compiler, mapPositionHex, mappingSlot[, shift])`,
/// e.g. `("Solc", "00..03", "CALLER-00..addr")`. Index like Python: `.0 .1 .2 .3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preimage(pub String, pub String, pub String, pub Option<i64>);

/// One SSTORE seen by the tracker: Python `(key, value, keySrcInfo, valueSrcInfo)`.
#[derive(Debug, Clone)]
pub struct StateChange {
    pub key: String,
    pub value: String,
    pub key_src: Option<StackEntry>,
    pub value_src: Option<StackEntry>,
}

/// Python `decoder.extractMemory(memoryList, offset, length)`: hex snippet
/// (no 0x) of memory[offset:offset+length]; clamped to available memory.
pub fn extract_memory(memory: &[String], offset: &str, length: &str) -> String {
    let whole: String = memory.iter().map(|w| w.trim_start_matches("0x")).collect();
    let o = h2f(offset).min(whole.len() as f64 / 2.0) as usize * 2;
    let l = h2f(length).min(whole.len() as f64) as usize * 2;
    let e = (o + l).min(whole.len());
    whole.get(o..e).unwrap_or("").to_string()
}

/// Parse a hex stack word ("0x..") to BigUint (invalid -> 0).
pub(crate) fn h2b(s: &str) -> BigUint {
    let h = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    if h.is_empty() { return BigUint::zero() }
    BigUint::parse_bytes(h.as_bytes(), 16).unwrap_or_default()
}
fn h2f(s: &str) -> f64 { h2b(s).to_f64().unwrap_or(f64::MAX) }
fn h2i(s: &str) -> i64 { h2b(s).to_i64().unwrap_or(i64::MAX) }
fn pad64(s: &str) -> String { format!("0x{}", ot_core::hex::pad64(s)) }

/// Top-of-stack word `i` (0 = top) of a StructLog, "0x0" when absent.
fn word(sl: &StructLog, i: usize) -> String {
    sl.stack.as_ref().and_then(|s| s.len().checked_sub(i + 1).map(|j| s[j].clone())).unwrap_or_else(|| "0x0".into())
}
fn next_top(next: Option<&StructLog>) -> String { next.map(|n| word(n, 0)).unwrap_or_else(|| "0x0".into()) }

fn tup(v: Vec<Atom>) -> SrcRef { DataSource::with(Source::Tuple(v)).shared() }

/// Ops whose value is pushed as `(opcode, value, pc)` (Python list + Cancun/Osaka).
const ENV_OPS: &[&str] = &[
    "TIMESTAMP", "NUMBER", "PREVRANDAO", "GASLIMIT", "BASEFEE", "CHAINID", "SELFBALANCE", "CALLVALUE",
    "CALLDATASIZE", "CODESIZE", "GASPRICE", "RETURNDATASIZE", "MSIZE", "GAS", "PC", "BLOBBASEFEE", "DATASIZE",
    "DATALOADN", "SLOTNUM",
];

/// Python `tracker`: one tracker for one function call (excluding internal calls).
#[derive(Debug, Clone, Default)]
pub struct Tracker {
    pub current_contract: String,
    pub indent: usize,
    pub preimage: IndexMap<String, Preimage>,
    pub storage_tracker: StorageTracker,
    pub memory_tracker: MemoryTracker,
    pub stack_tracker: StackTracker,
    pub caller: Option<String>,
    pub origin: Option<String>,
    pub address: Option<String>,
    pub info: Option<Map<String, Value>>,
    /// depth -> (retLength, dataSource of the call)
    pub returndata: HashMap<u64, (i64, SrcRef)>,
    pub state_changes: Vec<StateChange>,
    /// TSTORE writes (Rust addition, same shape as `state_changes`).
    pub transient_changes: Vec<StateChange>,
    /// Python `Analyzer.isVyper(currentContract)` (set by the caller; default false).
    pub is_vyper: bool,
    /// Python `Analyzer.contract2storageMapping(currentContract)` keys
    /// (positions in bytes). `None` = unknown (no warning printed).
    pub storage_mapping: Option<HashSet<BigUint>>,
    /// Replicate Python stack bugs (BALANCE pushes without pop; CALL/STATICCALL
    /// to precompile 0x1 merges 6 words, 0x2..0x4 leave the stack unchanged).
    pub python_quirks: bool,
    /// Messages where Python would print a warning or `sys.exit`.
    pub warnings: Vec<String>,
    /// Set after STOP/REVERT (Python `stackTrack` returns "Error").
    pub halted: bool,
    /// EVM version gate. `None` (from `new`) accepts every opcode in the
    /// `ot_core` table like Python does; `Some(fork)` (from `with_env`) treats
    /// opcodes undefined at that fork as INVALID and names sources with the
    /// geth mnemonic (`ot_core::fork::geth_name`: 0x44 is always DIFFICULTY).
    pub fork: Option<ot_core::Fork>,
}

impl Tracker {
    /// Python `tracker(currentContract)`.
    ///
    /// No fork gate: every opcode in the `ot_core` table is accepted and
    /// source names are the trace's op strings, as in Python. Use
    /// [`Tracker::with_env`] to apply an EVM version.
    pub fn new(current_contract: &str) -> Self {
        Self { current_contract: current_contract.to_string(), ..Default::default() }
    }

    /// Tracker for an explicit / detected EVM version (`ot_core::fork::EvmEnv`).
    pub fn with_env(current_contract: &str, env: &ot_core::fork::EvmEnv) -> Self {
        Self { fork: Some(env.fork), ..Self::new(current_contract) }
    }

    /// Track one step (any opcode). Same as `stack_track(sl, next, None)`.
    pub fn step(&mut self, sl: &StructLog, next: Option<&StructLog>) {
        let _ = self.stack_track(sl, next, None);
    }

    /// Data source of every stack word (bottom..top); Python
    /// `stackTracker.stack[i].getInterval()`.
    pub fn stack(&self) -> Vec<DataSource> { self.stack_tracker.stack.iter().map(|e| e.get_interval_all()).collect() }
    /// Raw stack entries (byte intervals per word).
    pub fn stack_entries(&self) -> &[StackEntry] { &self.stack_tracker.stack }
    /// Data sources of the memory intervals overlapping [off, off+len), in memory order.
    pub fn memory_source(&self, off: u64, len: u64) -> Vec<DataSource> {
        self.memory_tracker
            .get_interval_details(off as f64, (off + len) as f64)
            .into_iter()
            .map(|(_, _, d)| d.borrow().clone())
            .collect()
    }

    /// Python `find(name)`: name in any stack word or memory range.
    pub fn find(&self, name: &str) -> bool {
        self.stack_tracker.stack.iter().any(|e| e.find(name)) || self.memory_tracker.find(name)
    }
    /// Python `printStack()` as a string.
    pub fn print_stack(&self) -> String {
        let mut s = String::from("{\n");
        for e in &self.stack_tracker.stack { s += &format!("\t {}\n", e) }
        s + "}"
    }
    /// Python `getStack()`: `str(stackEntry)` of every word.
    pub fn get_stack(&self) -> Vec<String> { self.stack_tracker.stack.iter().map(|e| e.to_string()).collect() }

    fn warn(&mut self, m: String) { self.warnings.push(m) }

    /// Python `trackCall(structLog, info)`: a CALL/STATICCALL/DELEGATECALL
    /// whose callee is described by `info` (TraceTree.info).
    pub fn track_call(&mut self, sl: &StructLog, info: &Map<String, Value>) {
        self.info = Some(info.clone());
        let op = by_name(&sl.op).map(|o| o.name).unwrap_or("");
        let pc = sl.pc;
        let depth = sl.depth;
        let g = |k: &str| info.get(k).cloned();
        let s = |i| word(sl, i);
        let has_value = matches!(op, "CALL" | "CALLCODE");
        if !matches!(op, "CALL" | "CALLCODE" | "STATICCALL" | "DELEGATECALL") {
            self.warn(format!("Tracker Error: trackCall() called with opcode {}", sl.op));
            self.generic(sl, None);
            return;
        }
        let (gas, addr) = (s(0), s(1));
        let k = if has_value { 1 } else { 0 };
        let (args_off, args_len, ret_off, ret_len) = (s(2 + k), s(3 + k), s(4 + k), s(5 + k));
        let infos = |k: &str| g(k).and_then(|v| v.as_str().map(String::from));
        if infos("retOffset").as_deref() != Some(&ret_off)
            || infos("retLength").as_deref() != Some(&ret_len)
            || (has_value && infos("msg.value").as_deref() != Some(&s(2)))
        {
            self.warn(format!("Tracker Error: retOffset {ret_off} retLength {ret_len} not equal to info"));
        }
        let mut f = Map::new();
        let put = |f: &mut Map<String, Value>, k: &str, v: Option<Value>| { if let Some(v) = v { f.insert(k.into(), v); } };
        if has_value {
            put(&mut f, "name", g("name"));
            put(&mut f, "msg.value", g("msg.value"));
            put(&mut f, "structLogsStart", g("structLogsStart"));
            put(&mut f, "structLogsEnd", g("structLogsEnd"));
            f.insert("addr".into(), Value::String(addr.clone()));
            put(&mut f, "inputs", g("Decoded calldata"));
            put(&mut f, "inputTypes", g("Decoded calldata types"));
            put(&mut f, "outputs", g("Decoded returnvalue"));
            put(&mut f, "outputTypes", g("Decoded returnvalue types"));
            put(&mut f, "Selector", g("Selector"));
            put(&mut f, "inputs", g("inputs"));
            f.insert("gas".into(), Value::String(gas));
            f.insert("pc".into(), Value::from(pc));
        } else {
            put(&mut f, "name", g("name"));
            put(&mut f, "inputs", g("Decoded calldata"));
            put(&mut f, "inputTypes", g("Decoded calldata types"));
            put(&mut f, "outputs", g("Decoded returnvalue"));
            put(&mut f, "outputTypes", g("Decoded returnvalue types"));
            put(&mut f, "Selector", g("Selector"));
            put(&mut f, "structLogsStart", g("structLogsStart"));
            put(&mut f, "structLogsEnd", g("structLogsEnd"));
            f.insert("addr".into(), Value::String(addr));
            f.insert("gas".into(), Value::String(gas));
            f.insert("pc".into(), Value::from(pc));
        }
        let a0 = h2f(&args_off);
        let src = self.memory_tracker.get_interval(a0, a0 + h2f(&args_len));
        // Python mutates funcSpec['inputs'] after building dataS (same dict object).
        let mut removes = vec![];
        if let Some(Value::Array(inputs)) = f.get_mut("inputs") {
            for v in inputs.iter_mut() {
                for (who, val) in [("CALLER", &self.caller), ("ADDRESS", &self.address), ("ORIGIN", &self.origin)] {
                    if let Some(c) = val {
                        if v.as_str() == Some(c.as_str()) && src.any_contains(who) {
                            *v = Value::String(format!("{who}-{c}"));
                            removes.push(who);
                        }
                    }
                }
            }
        }
        let mut ds = DataSource::with(Source::Func(f));
        ds.merge(&src);
        for r in removes { ds.remove(r) }
        let ds = ds.shared();
        let (r0, rl) = (h2f(&ret_off), h2i(&ret_len));
        if info.get("name").and_then(Value::as_str) != Some("fallback") {
            self.memory_tracker.overwrite_interval(Bound::int(r0 as i64), Bound::int(r0 as i64 + rl), ds.clone());
        }
        if rl != 0 {
            self.returndata.insert(depth, (rl, ds.clone()));
        }
        self.stack_tracker.pop(if has_value { 7 } else { 6 });
        let mut e = StackEntry::new(32);
        e.add_interval(Bound::int(31), Bound::int(32), ds);
        self.stack_tracker.push(e);
    }

    /// Generic stack effect: merge popped sources into a single output, or
    /// push empty words.
    fn generic(&mut self, sl: &StructLog, next: Option<&StructLog>) {
        let eff = step_effect(sl, next);
        if eff.pops > 0 && eff.pushes == 1 {
            self.stack_tracker.merge_last_n(eff.pops, 32);
        } else {
            for _ in 0..eff.pops { self.stack_tracker.pop_entry(); }
            for _ in 0..eff.pushes { self.stack_tracker.push(StackEntry::new(32)) }
        }
    }

    fn copy_to_memory(&mut self, dst: &str, len: &str, ds: SrcRef) {
        let d = h2i(dst);
        self.memory_tracker.overwrite_interval(Bound::int(d), Bound::int(d.saturating_add(h2i(len))), ds);
    }

    /// Python `stackTrack(structLog, nextStructLog, tags, info)`.
    /// Returns `Some("Error")` for STOP/REVERT like Python.
    pub fn stack_track(&mut self, sl: &StructLog, next: Option<&StructLog>, _info: Option<&Map<String, Value>>) -> Option<&'static str> {
        let opcode = sl.op.as_str();
        let pc = BigInt::from(sl.pc);
        let depth = sl.depth;
        let Some(oi) = by_name(opcode) else {
            self.warn(format!("Unknown opcode: {opcode}"));
            self.generic(sl, next);
            return None;
        };
        // geth names an inactive op by its mnemonic with error "invalid opcode: X":
        // it did not execute, so it is INVALID (no stack effect, frame ends).
        if !self.python_quirks && ot_core::fork::is_invalid_opcode_step(sl) {
            self.warn(format!("{opcode} at pc {pc} failed with invalid opcode: treated as INVALID"));
            self.halted = true;
            return None;
        }
        // Fork gate: an opcode not yet defined executes as INVALID (no stack effect, frame ends).
        let mut src_name = opcode.to_string();
        if let Some(f) = self.fork {
            if !ot_core::fork::is_active(oi, f) {
                self.warn(format!("{opcode} at pc {pc} is undefined at {f}: treated as INVALID"));
                self.halted = true;
                return None;
            }
            src_name = ot_core::fork::geth_name(oi).to_string();
        }
        let opcode = src_name.as_str();
        let name = oi.name;
        let s = |i| word(sl, i);
        let st = &mut self.stack_tracker;
        match name {
            "AND" => {
                let (first, second) = (s(0), s(1));
                st.ensure(2);
                let l = st.stack.len();
                let first_e = st.stack[l - 1].clone();
                let second_e = st.stack[l - 2].clone();
                match and_mask(&first, &second) {
                    Some((use_second, ranges)) => {
                        st.pop(2);
                        let mut e = if use_second { second_e } else { first_e };
                        for (a, b) in ranges { e.remove_interval(Bound::int(a), Bound::int(b)) }
                        st.push(e);
                    }
                    None => st.merge_last_n(2, 32),
                }
            }
            "OR" | "XOR" | "ADD" | "MUL" | "SUB" | "DIV" | "SDIV" | "MOD" | "SMOD" | "EXP" | "SIGNEXTEND" | "LT"
            | "GT" | "SLT" | "SGT" | "EQ" | "SAR" => st.merge_last_n(2, 32),
            "ADDMOD" | "MULMOD" => st.merge_last_n(3, 32),
            "ISZERO" | "NOT" | "CLZ" => st.merge_last_n(1, 32),
            "BYTE" => {
                let i = h2f(&s(0));
                st.ensure(2);
                let second = st.stack[st.stack.len() - 2].clone();
                st.pop(2);
                let src = second.get_interval(i, i + 1.0);
                let mut e = StackEntry::new(32);
                e.add_interval(Bound::int(31), Bound::int(32), src.shared());
                st.push(e);
            }
            "SHL" | "SHR" => {
                let sh = h2f(&s(0)) / 8.0;
                st.ensure(2);
                let mut second = st.stack[st.stack.len() - 2].clone();
                st.pop(2);
                second.shift_interval(Bound::flt(if name == "SHL" { -sh } else { sh }));
                st.push(second);
            }
            "KECCAK256" => self.keccak(sl, next, pc),
            n if ENV_OPS.contains(&n) => {
                let ds = tup(vec![Atom::s(opcode), Atom::s(next_top(next)), Atom::Int(pc)]);
                st.push(StackEntry::with_source(32, ds));
            }
            "BALANCE" | "BLOBHASH" | "DATALOAD" => {
                if !(name == "BALANCE" && self.python_quirks) { st.pop_entry(); }
                let ds = tup(vec![Atom::s(opcode), Atom::s(next_top(next)), Atom::Int(pc)]);
                st.push(StackEntry::with_source(32, ds));
            }
            "CALLER" | "ORIGIN" | "ADDRESS" | "COINBASE" => {
                let v = next_top(next);
                let address = format!("0x{:0>40}", v.trim_start_matches("0x"));
                match name {
                    "CALLER" => self.caller = Some(address.clone()),
                    "ORIGIN" => self.origin = Some(address.clone()),
                    "ADDRESS" => self.address = Some(address.clone()),
                    _ => {}
                }
                let mut e = StackEntry::new(32);
                e.add_interval(Bound::int(12), Bound::int(32), tup(vec![Atom::s(opcode), Atom::s(address), Atom::Int(pc)]));
                self.stack_tracker.push(e);
            }
            "CALLDATALOAD" => {
                let idx = h2b(&s(0));
                let v = h2b(&next_top(next));
                st.pop(1);
                let ds = tup(vec![Atom::s("msg.data"), Atom::i(idx.clone()), Atom::i(idx + 32u32), Atom::i(v), Atom::Int(pc)]);
                st.push(StackEntry::with_source(32, ds));
            }
            "CALLDATACOPY" => {
                let (dst, off, len) = (s(0), s(1), s(2));
                if len != "0x0" {
                    let mem = next.and_then(|n| n.memory.clone()).unwrap_or_default();
                    let v = h2b(&extract_memory(&mem, &dst, &len));
                    let o = h2b(&off);
                    let ds = tup(vec![Atom::s("msg.data"), Atom::i(o.clone()), Atom::i(o + h2b(&len)), Atom::i(v), Atom::Int(pc)]);
                    self.copy_to_memory(&dst, &len, ds);
                }
                self.stack_tracker.pop(3);
            }
            "CODECOPY" | "DATACOPY" => {
                let (dst, off, len) = (s(0), s(1), s(2));
                let o = h2b(&off);
                let what = if name == "CODECOPY" { "address(this).code" } else { "address(this).data" };
                let ds = tup(vec![Atom::s(what), Atom::i(o.clone()), Atom::i(o + h2b(&len)), Atom::Int(pc)]);
                self.copy_to_memory(&dst, &len, ds);
                self.stack_tracker.pop(3);
            }
            "EXTCODECOPY" => {
                let (addr, dst, off, len) = (s(0), s(1), s(2), s(3));
                let o = h2b(&off);
                let ds = tup(vec![Atom::s("EXTCODECOPY"), Atom::s(addr), Atom::i(o.clone()), Atom::i(o + h2b(&len)), Atom::Int(pc)]);
                self.copy_to_memory(&dst, &len, ds);
                self.stack_tracker.pop(4);
            }
            "EXTCODESIZE" | "EXTCODEHASH" | "BLOCKHASH" => {} // source keeps
            "RETURNDATACOPY" => {
                let (dst, _off, len) = (s(0), s(1), s(2));
                let ds = match self.returndata.get(&depth) {
                    Some((_, d)) => d.clone(),
                    None => tup(vec![Atom::s("RETURNDATACOPY"), Atom::s("could be wrong"), Atom::Int(pc)]),
                };
                self.copy_to_memory(&dst, &len, ds);
                self.stack_tracker.pop(3);
            }
            "RETURNDATALOAD" => {
                st.pop_entry();
                let ds = match self.returndata.get(&depth) {
                    Some((_, d)) => d.clone(),
                    None => tup(vec![Atom::s("RETURNDATALOAD"), Atom::s("could be wrong"), Atom::Int(pc)]),
                };
                self.stack_tracker.push(StackEntry::with_source(32, ds));
            }
            "POP" => { st.pop(1); }
            "MLOAD" => {
                st.pop(1);
                let o = h2f(&s(0));
                let v = self.memory_tracker.get_interval_details(o, o + 32.0);
                self.stack_tracker.push(StackEntry::with_list(32, &v));
            }
            "MSTORE" | "MSTORE8" => {
                let o = h2i(&s(0));
                st.ensure(2);
                let l = st.stack.len();
                let w = if name == "MSTORE" { 32 } else { 1 };
                let entry = &mut self.stack_tracker.stack[l - 2];
                self.memory_tracker.overwrite_stack_entry(Bound::int(o), Bound::int(o + w), entry);
                self.stack_tracker.pop(2);
            }
            "MCOPY" => {
                let (dst, src, len) = (h2i(&s(0)), h2f(&s(1)), h2i(&s(2)));
                if len > 0 {
                    let parts = self.memory_tracker.get_interval_details(src, src + len as f64);
                    let (d, e) = (Bound::int(dst), Bound::int(dst + len));
                    self.memory_tracker.overwrite_interval(d, e, DataSource::new().shared());
                    for (a, b, ds) in parts {
                        let a = Bound::int(0).py_max(a).add(d);
                        let b = Bound::int(len).py_min(b).add(d);
                        self.memory_tracker.add_interval(a, b, ds);
                    }
                }
                self.stack_tracker.pop(3);
            }
            "SLOAD" => self.sload(sl, next, pc),
            "TLOAD" => {
                let key = pad64(&s(0));
                let key_e = st.pop(1);
                let mut e = StackEntry::new(32);
                if let Some(k) = key_e { e.merge(&k) }
                let ds = tup(vec![Atom::s(self.current_contract.clone()), Atom::s("TLOAD"), Atom::s(key), Atom::s(next_top(next)), Atom::Int(pc)]);
                e.overwrite_interval(Bound::int(0), Bound::int(32), ds);
                self.stack_tracker.push(e);
            }
            "SSTORE" | "TSTORE" => {
                // Python pop(1) returns None when the stack becomes empty; keep that for SSTORE.
                let (key_src, value_src) = if name == "SSTORE" { (st.pop(1), st.pop(1)) } else { (Some(st.pop_entry()), Some(st.pop_entry())) };
                let key = pad64(&s(0));
                let value = s(1);
                if name == "SSTORE" {
                    let k = BigInt::from(h2b(&key));
                    if key_src.is_some() { if let Some(v) = &value_src { self.storage_tracker.store(k.clone(), v.clone()) } }
                    if let Some(v) = &value_src { self.storage_tracker.store(k, v.clone()) }
                    self.state_changes.push(StateChange { key, value, key_src, value_src });
                } else {
                    self.transient_changes.push(StateChange { key, value, key_src, value_src });
                }
            }
            "JUMP" | "RJUMPI" | "RJUMPV" => { st.pop(1); }
            "JUMPI" => { st.pop(2); }
            "JUMPDEST" | "RJUMP" => {}
            _ if oi.is_push() => st.push(StackEntry::new(32)),
            _ if oi.is_dup() => st.dup((oi.byte - 0x7f) as usize),
            _ if oi.is_swap() => st.swap((oi.byte - 0x8f) as usize),
            _ if oi.is_log() => { st.pop((oi.byte - 0xa0) as usize + 2); }
            "DUPN" => match infer_dupn(sl, next) {
                Some(i) => st.dup(i + 1),
                None => { st.push(StackEntry::new(32)); self.warn(format!("DUPN at pc {pc}: immediate unknown")) }
            },
            "SWAPN" | "EXCHANGE" => match infer_swapped(sl, next) {
                Some((a, b)) => {
                    st.ensure(b + 1);
                    let l = st.stack.len();
                    st.stack.swap(l - 1 - a, l - 1 - b);
                }
                None => self.warn(format!("{name} at pc {pc}: immediate unknown")),
            },
            "STATICCALL" | "CALL" | "CALLCODE" => {
                let k = if name == "STATICCALL" { 0 } else { 1 };
                let mut addr = s(1);
                if addr.len() > 42 { addr = format!("0x{}", &addr[addr.len() - 40..]) }
                let ret_len = h2i(&s(5 + k));
                if self.python_quirks {
                    match addr.as_str() {
                        "0x1" => st.merge_last_n(6, ret_len),
                        "0x2" | "0x3" | "0x4" => {}
                        _ => { self.warn(format!("StackTracker: {name} should not be touched")); self.generic(sl, next) }
                    }
                } else {
                    // precompile / untracked call: return data comes from the arguments
                    let a0 = h2f(&s(2 + k));
                    let src = self.memory_tracker.get_interval(a0, a0 + h2f(&s(3 + k)));
                    if !src.is_empty() {
                        let r0 = h2i(&s(4 + k));
                        let ds = src.shared();
                        self.memory_tracker.overwrite_interval(Bound::int(r0), Bound::int(r0.saturating_add(ret_len)), ds.clone());
                        if ret_len != 0 { self.returndata.insert(depth, (ret_len, ds)); }
                    }
                    // success word depends on all inputs (Python merges them too)
                    self.stack_tracker.merge_last_n(6 + k, 32);
                }
            }
            "REVERT" | "STOP" => {
                self.halted = true;
                return Some("Error");
            }
            _ => {
                // CREATE, CREATE2, DELEGATECALL, RETURN, SELFDESTRUCT, INVALID, EOF ops:
                // Python calls sys.exit ("should not be touched"); Rust applies the arity.
                if matches!(name, "RETURN" | "SELFDESTRUCT" | "INVALID" | "RETURNCONTRACT") { self.halted = true }
                self.generic(sl, next);
            }
        }
        None
    }

    fn keccak(&mut self, sl: &StructLog, next: Option<&StructLog>, pc: BigInt) {
        let (offset, length) = (word(sl, 0), word(sl, 1));
        if length == "0x0" { self.warn("tracker: Error! SHA3 with length 0x0".into()) }
        let mem = sl.memory.clone().unwrap_or_default();
        let key = extract_memory(&mem, &offset, &length);
        let o = h2f(&offset);
        let src = self.memory_tracker.get_interval(o, o + h2f(&length));
        let hash = pad64(&next_top(next));
        self.stack_tracker.pop(2);
        if key.len() == 128 {
            let (pos, slot) = if self.is_vyper { (&key[..64], &key[64..]) } else { (&key[64..], &key[..64]) };
            let kind = if self.is_vyper { "Vyper" } else { "Solc" };
            let mut special: Option<String> = None;
            let slot_i = h2b(slot);
            let eq = |v: &Option<String>| v.as_ref().map_or(false, |c| h2b(c) == slot_i);
            if eq(&self.caller) && src.any_contains("CALLER") {
                special = Some(format!("CALLER-{slot}"));
            } else if eq(&self.address) && src.any_contains("ADDRESS") {
                special = Some(format!("ADDRESS-{slot}"));
            } else if eq(&self.origin) && src.any_contains("ORIGIN") {
                special = Some(format!("ORIGIN-{slot}"));
            }
            if src.sources.len() == 1 {
                if let Source::Tuple(t) = &src.sources[0] {
                    if t.first().and_then(Atom::as_str) == Some("msg.data") {
                        special = Some(format!("msg.data[{}:{}]-{}", t[1], t[2], slot));
                    }
                }
            }
            self.preimage.insert(hash, Preimage(kind.into(), pos.into(), special.unwrap_or_else(|| slot.into()), None));
            if let Some(m) = &self.storage_mapping {
                let map_pos = h2b(pos) * 32u32;
                if !m.contains(&map_pos) && !self.preimage.contains_key(&format!("0x{pos}")) {
                    self.warnings.push(format!("warning: mapPosition {pos} not in storageMappingMap and not in preimage"));
                }
            }
            self.stack_tracker.push(StackEntry::with_source(32, tup(vec![Atom::s("SHA3"), Atom::Int(pc)])));
        } else {
            let tag = format!("SHA3-{}", key.len());
            self.stack_tracker.push(StackEntry::with_source(32, tup(vec![Atom::s(tag), Atom::s(key), Atom::Int(pc)])));
        }
    }

    fn sload(&mut self, sl: &StructLog, next: Option<&StructLog>, pc: BigInt) {
        let key = pad64(&word(sl, 0));
        let key_e = self.stack_tracker.pop(1);
        let value = next_top(next);
        let mut entry = StackEntry::new(32);
        if let Some(k) = &key_e { entry.merge(k) }
        let is_sha3 = key_e.as_ref().map_or(false, |k| k.data_src_map.iter().any(|(_, _, d)| d.borrow().find("SHA3")));
        let similar = self.preimage.keys().any(|p| p.get(..10) == key.get(..10));
        let mut found: Option<(i64, Preimage)> = None;
        if similar {
            let k = BigInt::from(h2b(&key));
            let w = key.len() - 2;
            let mut shifts = vec![0i64];
            for i in 1..32 { shifts.push(i); shifts.push(-i) }
            for sh in shifts {
                let v = &k + sh;
                let hs = if v < BigInt::zero() { format!("0x-{:0w$x}", -v, w = w - 1) } else { format!("0x{:0w$x}", v, w = w) };
                if let Some(p) = self.preimage.get(&hs).cloned() {
                    self.preimage.insert(key.clone(), Preimage(p.0.clone(), p.1.clone(), p.2.clone(), Some(-sh)));
                    found = Some((sh, p));
                    break;
                }
            }
        }
        let cc = self.current_contract.clone();
        let ds = if let Some((sh, p)) = found {
            tup(vec![Atom::s(cc), Atom::s("Mapping"), Atom::s(p.1), Atom::s(p.2), Atom::i(-sh), Atom::s(value), Atom::Int(pc)])
        } else {
            if is_sha3 { self.warn("Tracker Error: Key is computed by SHA3 but not found in preimage".into()) }
            tup(vec![Atom::s(cc), Atom::s("SLOAD"), Atom::s(key), Atom::s(value), Atom::Int(pc)])
        };
        entry.overwrite_interval(Bound::int(0), Bound::int(32), ds);
        self.stack_tracker.push(entry);
    }
}

/// AND masking rules of Python `stackTrack`. Returns (keep second operand?,
/// byte ranges to clear) or None (merge both).
fn and_mask(first: &str, second: &str) -> Option<(bool, Vec<(i64, i64)>)> {
    let only = |s: &str, set: &str| s.chars().all(|c| set.contains(c));
    let (f, s) = (&first[first.len().min(2)..], &second[second.len().min(2)..]);
    if only(f, "f") { return Some((true, vec![(0, (32.0 - f.len() as f64 / 2.0) as i64)])) }
    if only(s, "f") { return Some((false, vec![(0, (32.0 - s.len() as f64 / 2.0) as i64)])) }
    const FIXED: &[(&str, i64, i64)] = &[
        ("0xffffffff00000000000000000000000000000000000000000000000000000000", 4, 32),
        ("0xffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff00", 31, 32),
        ("0xffffffffffffffffffffffffff000000000000000000000000ffffffffffffff", 13, 25),
        ("0xffffffffffffffffffffffffffffffffffffffffffffffffff0000000000ffff", 25, 30),
        ("0xffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff00ff", 30, 31),
        ("0xffffffffffffffffffffffff0000000000000000000000000000000000000000", 12, 32),
        ("0xff000000000000000000000000ffffffffffffffffffffffffffffffffffffff", 1, 13),
    ];
    for (m, a, b) in FIXED {
        if first == *m { return Some((true, vec![(*a, *b)])) }
        if second == *m { return Some((false, vec![(*a, *b)])) }
    }
    let runs = |h: &str| -> Vec<(i64, i64)> {
        // zero runs in nibbles -> byte ranges int(start/2), int((end+1)/2)
        let mut out: Vec<(usize, usize)> = vec![];
        let mut last = 'f';
        for (i, c) in h.chars().enumerate() {
            if c == '0' && last == 'f' { out.push((i, i)) }
            last = c;
            if c == '0' { if let Some(l) = out.last_mut() { l.1 = i } }
        }
        out.into_iter().map(|(a, b)| ((a / 2) as i64, ((b + 1) / 2) as i64)).collect()
    };
    if only(f, "f0") { return Some((true, runs(f))) }
    if only(s, "f0") { return Some((false, runs(s))) }
    None
}
