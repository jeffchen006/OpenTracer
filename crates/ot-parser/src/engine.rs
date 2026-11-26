//! Shared opcode loop for `VmtraceParserGlobal.parseLogsGlobal`
//! (parserGlobal.py, [`Mode::Global`]) and `VmtraceParser.parseLogs`
//! (parser.py, [`Mode::Local`]). Each branch cites the Python it ports;
//! intentional differences are in DEVIATIONS.md.

use anyhow::{anyhow, Result};
use ot_core::{hex::norm, StructLog, Trace, TraceTree, TxMeta};
use serde_json::{json, Map, Value};

use crate::decoder::{hex_to_json_int, py_slice, Decoder};
use crate::functions::{add_leadning_zero_func_selector, FuncSigMap};
use crate::trace_tree::TraceTreeExt;
use crate::ParseCtx;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// parserGlobal.py: whole tx, target = tx.to.
    Global,
    /// parser.py: only frames inside `contract`.
    Local(String),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CallData {
    pub calldata: String,
    pub fixed: bool,
    pub calldatasize: Option<String>,
}

/// Python stack words to address: `'0x'+a[-40:]` if long, then `zfill(40)`.
pub fn py_addr(word: &str, truncate: bool) -> String {
    let w = if truncate && word.len() > 42 { format!("0x{}", &word[word.len() - 40..]) } else { word.to_string() };
    let body = w.get(2..).unwrap_or("");
    format!("0x{:0>40}", body)
}

fn num(addr: &str) -> Option<u128> {
    let n = norm(addr);
    let h = n.trim_start_matches("0x");
    if h.len() > 32 { None } else { u128::from_str_radix(h, 16).ok() }
}

/// Python skips CALL/STATICCALL/... to 0x1..0x4 (ECREC, SHA256, RIP160, IDENTITY).
fn is_low_precompile(addr: &str) -> bool { matches!(num(addr), Some(1..=4)) }

/// All precompiles through Osaka: 0x01..0x11 (incl. Prague BLS12-381) and 0x100 (P256VERIFY).
/// Precompile at the latest fork (0x01..0x11, 0x100). Fork-aware: `ot_core::EvmEnv::precompile`.
pub fn is_precompile(addr: &str) -> bool { matches!(num(addr), Some(1..=0x11) | Some(0x100)) }

fn eqh(a: &str, b: &str) -> bool { a == b || norm(a) == norm(b) }

const TERMINATING: [&str; 6] = ["STOP", "RETURN", "REVERT", "INVALID", "SELFDESTRUCT", "RETURNCONTRACT"];

pub(crate) struct Engine<'a> {
    ctx: &'a ParseCtx,
    sl: &'a [StructLog],
    mode: Mode,
    #[allow(dead_code)]
    ext: bool,
    contract: String,
    logging: usize,
    msg_sender: Vec<String>,
    contracts: Vec<String>,
    is_delegate: Vec<bool>,
    calldata: Vec<CallData>,
    func_selector: Vec<String>,
    tree: TraceTree,
    d: Decoder,
    origin: String,
    has_memory: bool,
    /// [ext] account nonces, for addresses of failed CREATEs
    nonces: std::collections::HashMap<String, u64>,
    /// [ext] EVM version the trace ran under (fork rules)
    env: ot_core::EvmEnv,
    /// [ext] contracts created in this tx (EIP-6780)
    created: std::collections::HashSet<String>,
    /// [ext] nonce journal: `nonces` at each frame entry; restored when the frame reverts
    nonce_snaps: Vec<std::collections::HashMap<String, u64>>,
    last_snap: Option<std::collections::HashMap<String, u64>>,
}

fn obj(v: Value) -> Map<String, Value> {
    match v { Value::Object(m) => m, _ => Map::new() }
}

impl<'a> Engine<'a> {
    fn st(&self, i: usize, k: usize) -> Result<String> {
        let s = self.sl.get(i).and_then(|s| s.stack.as_ref()).ok_or_else(|| anyhow!("KeyError: 'stack' at step {i}"))?;
        if k == 0 || k > s.len() { return Err(anyhow!("IndexError: stack[-{k}] at step {i}")) }
        Ok(s[s.len() - k].clone())
    }
    fn top_next(&self, i: usize) -> Result<String> { self.st(i + 1, 1) }
    fn op(&self, i: usize) -> &str { self.sl.get(i).map(|s| s.op.as_str()).unwrap_or("") }
    fn mem(&self, i: usize) -> Option<&'a [String]> { self.sl.get(i).and_then(|s| s.memory.as_deref()) }
    fn depth(&self, i: usize) -> Option<u64> { self.sl.get(i).map(|s| s.depth) }
    /// Python `extractMemory` (truncates at msize); [ext] zero-pads like EVM memory expansion.
    fn xmem(&self, i: usize, off: &str, len: &str) -> Result<String> {
        if !self.ext { return self.d.extract_memory(self.mem(i), off, len) }
        // a step without "memory" in a trace that records memory = empty memory
        let empty: [String; 0] = [];
        let m = self.mem(i).or(if self.has_memory { Some(&empty[..]) } else { None });
        self.d.extract_memory_padded(m, off, len)
    }

    /// Python `getMsgSender(isDelegate)`.
    fn get_msg_sender(&self, is_delegate: bool) -> String {
        if is_delegate { return self.msg_sender.last().cloned().unwrap_or_default() }
        match self.is_delegate.last() {
            Some(false) => self.contracts.last().cloned().unwrap_or_default(),
            _ => {
                for j in (0..self.is_delegate.len()).rev() {
                    if !self.is_delegate[j] { return self.contracts[j].clone() }
                }
                String::new()
            }
        }
    }
    /// Python `incrementLogging(addr)`.
    fn increment_logging(&mut self, addr: &str) {
        if self.logging > 0 { self.logging += 1 } else if eqh(addr, &self.contract) { self.logging += 1 }
    }
    /// Drop the nonce bumps of the frame just popped (it and its children reverted).
    fn rollback_nonces(&mut self) {
        if let Some(snap) = self.last_snap.take() { self.nonces = snap }
    }
    /// Python `decrementLogging()`.
    fn decrement_logging(&mut self) { if self.logging > 0 { self.logging -= 1 } }

    fn push_frame(&mut self, sender: String, addr: String, delegate: bool, cd: CallData, sel: &mut String, new_sel: &str) {
        if self.ext { self.nonce_snaps.push(self.nonces.clone()); }
        self.msg_sender.push(sender);
        self.func_selector.push(std::mem::replace(sel, new_sel.to_string()));
        self.calldata.push(cd);
        self.contracts.push(addr);
        self.is_delegate.push(delegate);
    }
    fn pop_frame(&mut self, sel: &mut String) {
        if self.ext { self.last_snap = self.nonce_snaps.pop(); }
        *sel = self.func_selector.pop().unwrap_or_default();
        self.contracts.pop();
        self.msg_sender.pop();
        self.is_delegate.pop();
        self.calldata.pop();
        self.decrement_logging();
    }
    fn update(&mut self, m: Value, depth: usize) -> Result<()> { self.tree.update_info(obj(m), depth, false) }
    fn update_ok(&mut self, m: Value, depth: usize) { let _ = self.update(m, depth); }
    fn add(&mut self, info: Value, depth: usize) { let _ = self.tree.add_internal_call(TraceTree::new(obj(info)), depth); }
    fn cur_cd(&self) -> CallData { self.calldata.last().cloned().unwrap_or_default() }
    fn sig_map(&self) -> FuncSigMap {
        self.contracts.last().map(|a| self.ctx.func_sig_map(a)).unwrap_or_default()
    }
    fn global(&self) -> bool { self.mode == Mode::Global }
    /// Python node-adding rule `addr == contractAddress and logging == 1 / elif logging > 1`.
    fn add_rule(&mut self, info: Value, addr: &str) {
        if (eqh(addr, &self.contract) && self.logging == 1) || self.logging > 1 {
            let l = self.logging;
            self.add(info, l);
        }
    }
    /// Extended: leaf node for a call/create that did not open a frame
    /// (precompile, EOA, failed call). Python only does this for CALL.
    fn leaf(&mut self, i: usize, mut info: Map<String, Value>, ret: Option<(&str, &str)>, addr: &str) {
        if self.logging == 0 { return }
        info.insert("structLogsEnd".into(), json!(i));
        let pre = self.env.precompile(addr);
        if let Some(name) = pre {
            info.insert("precompile".into(), json!(true));
            info.insert("precompileName".into(), json!(name));
        }
        // success flag (or created address) pushed by the call/create; 0 = failed
        let failed = self.sl.get(i + 1).and_then(|s| s.stack.as_ref()).and_then(|s| s.last()).map_or(false, |v| norm(v) == "0x0");
        if let Some((o, l)) = ret {
            // only a precompile produces return data without a frame (EOA / failed call: none)
            let r = if pre.is_some() && !failed { self.xmem(i + 1, o, l).unwrap_or_default() } else { String::new() };
            info.insert("Raw returnvalue".into(), json!(r));
        }
        if failed { info.insert("reverted".into(), json!(true)); }
        info.insert("exit".into(), json!("noframe"));
        let l = self.logging + 1;
        self.add(Value::Object(reorder_end(info)), l);
    }

    fn get_func_specs(&self, map: &FuncSigMap, sel: &str, calldata: &str, ret: Option<(Option<&[String]>, &str, &str)>) -> [Value; 5] {
        get_func_specs_pub(map, sel, calldata, ret)
    }
}

/// parser.py `getFuncSpecs(...)` -> (name, Ctypes, Cdecoded, Rtypes, Rdecoded).
pub(crate) fn get_func_specs_pub(map: &FuncSigMap, sel: &str, calldata: &str, ret: Option<(Option<&[String]>, &str, &str)>) -> [Value; 5] {
    let none = || json!("None");
    if map.is_empty() { return [json!("fallback"), none(), none(), none(), none()] }
    let (name, ctypes, cdec);
    let spec = if sel.is_empty() { None } else { map.get(sel) };
    if let Some(spec) = spec {
        let ct = spec.1.clone();
        if ct.iter().any(|t| t == "BZxObjects.LoanOrder" || t == "BZxObjects.LoanPosition" || t == "IterableMapping.itmap storage") {
            return [json!("Undecoded"), none(), none(), none(), none()];
        }
        name = json!(spec.0);
        match Decoder.decode_simple_abi(&ct, py_slice(calldata, 8, usize::MAX)) {
            Ok(v) => { ctypes = json!(ct); cdec = Value::Array(v) }
            Err(_) => { ctypes = none(); cdec = none() }
        }
    } else {
        name = json!("fallback");
        ctypes = none();
        cdec = json!(py_slice(calldata, 8, usize::MAX));
    }
    let Some((mem, off, len)) = ret else { return [name, ctypes, cdec, none(), none()] };
    let (rtypes, rdec);
    if let Some(spec) = spec {
        let mut rt = spec.2.clone();
        if sel == "0xe8177dcf" { rt = vec!["uint".into()] }
        rdec = Decoder.decode_return(&rt, mem, off, len).map(Value::Array).unwrap_or_else(|_| none());
        rtypes = json!(rt);
    } else {
        rtypes = none();
        rdec = json!(Decoder.extract_memory(mem, off, len).unwrap_or_default());
    }
    [name, ctypes, cdec, rtypes, rdec]
}

/// Run the parser. `meta` gives tx.from/to/input/value/status.
pub(crate) fn run(meta: &TxMeta, trace: &Trace, ctx: &ParseCtx, mode: Mode) -> Result<TraceTree> {
    let sl = trace.struct_logs.as_slice();
    let ext = ctx.extended;
    let origin = meta.from.to_lowercase();
    let failed = match meta.status { Some(s) => s == 0, None => trace.failed };
    let bound = ctx.logging_upper_bound;

    // setupGlobalState
    let (root_addr, create) = match &meta.to {
        Some(t) => (t.to_lowercase(), false),
        None => (created_address(meta, trace, ctx), true),
    };
    let contract = match &mode { Mode::Global => root_addr.clone(), Mode::Local(c) => c.to_lowercase() };
    let mut e = Engine {
        ctx, sl, mode: mode.clone(), ext, contract: contract.clone(), logging: 0,
        msg_sender: vec![origin.clone()], contracts: vec![root_addr.clone()], is_delegate: vec![false],
        calldata: vec![CallData::default()], func_selector: vec![String::new()],
        tree: TraceTree::default(), d: Decoder, origin: origin.clone(),
        has_memory: sl.iter().any(|s| s.memory.is_some()),
        nonces: ctx.nonces.iter().map(|(k, v)| (py_addr(&k.to_lowercase(), true), *v)).collect(),
        env: resolve_env(meta, trace, ctx),
        created: Default::default(),
        nonce_snaps: vec![],
        last_snap: None,
    };

    let mut is_first_call = false;
    match &mode {
        Mode::Global => {
            e.tree = TraceTree::new(obj(json!({"meta": true, "txHash": meta.hash, "origin": origin})));
            let root = if create {
                json!({"type": "create", "structLogsStart": -1, "addr": root_addr, "calldata": meta.input})
            } else {
                json!({"type": "firstCall", "structLogsStart": -1, "addr": root_addr, "calldata": meta.input, "msg.value": meta.value})
            };
            e.add(root, 1);
            if failed {
                e.tree.info.insert("status".into(), json!("reverted"));
                if !ext { return Ok(e.tree) }
            }
            e.increment_logging(&root_addr.clone());
        }
        Mode::Local(_) => {
            let status = ctx.tx_type.clone().unwrap_or_else(|| json!(if failed { 0 } else { 1 }));
            e.tree = TraceTree::new(obj(json!({"meta": true, "txHash": meta.hash, "status": status, "origin": origin})));
            if failed && ext { e.tree.info.insert("reverted".into(), json!(true)); }
            if eqh(&root_addr, &contract) {
                e.increment_logging(&root_addr.clone());
                is_first_call = true;
            }
            if create {
                e.add(json!({"type": "create(2)", "structLogsStart": 0, "addr": root_addr, "msg.sender": origin, "name": "constructor"}), 1);
            }
        }
    }
    let global = e.global();
    if create {
        e.created.insert(root_addr.clone());
        // [ext] EIP-161: the created contract starts at nonce 1 (pre-state value is stale),
        // also during an init that later reverts
        if ext {
            let start = if e.env.fork >= ot_core::Fork::SpuriousDragon { 1 } else { 0 };
            e.nonces.insert(py_addr(&root_addr, true), start);
        }
    }
    if ext {
        e.tree.info.insert("evmVersion".into(), json!(e.env.fork.as_str()));
        e.tree.info.insert("client".into(), serde_json::to_value(e.env.client).unwrap_or(Value::Null));
    }
    if ext && !create {
        // [ext] the root calldata is the tx input (Python rebuilds it from CALLDATALOADs)
        e.calldata[0] = CallData { calldata: meta.input.trim_start_matches("0x").to_lowercase(), fixed: true, calldatasize: None };
    }

    let n = sl.len();
    let mut ii: i64 = -1;
    let mut sel = String::new();
    let mut py_offset: Option<String> = None;
    let mut py_length: Option<String> = None;
    let mut py_calldata = String::new();

    'steps: while ii < n as i64 - 1 {
        ii += 1;
        let i = ii as usize;
        let s = &sl[i];
        let pc = s.pc;
        let depth = s.depth;

        // non-payable check: PUSH1 PUSH1 MSTORE CALLVALUE DUP1 ISZERO -> skip 8 steps
        if i + 7 < n && e.op(i) == "PUSH1" && e.op(i + 1) == "PUSH1" && e.op(i + 2) == "MSTORE"
            && e.op(i + 3) == "CALLVALUE" && e.op(i + 4) == "DUP1" && e.op(i + 5) == "ISZERO" {
            ii += 7;
            continue;
        }
        // selector extraction PUSH1 CALLDATALOAD PUSH1 SHR(0xe0) -> skip 4 steps
        if i + 3 < n && e.op(i) == "PUSH1" && e.op(i + 1) == "CALLDATALOAD" && e.op(i + 2) == "PUSH1"
            && e.op(i + 3) == "SHR" && e.st(i + 3, 1).map_or(false, |v| eqh(&v, "0xe0")) {
            ii += 3;
            continue;
        }
        // Solidity dispatcher match: DUP1 PUSH4 EQ PUSHn JUMPI(taken)
        if i + 4 < n && e.op(i) == "DUP1" && e.op(i + 1) == "PUSH4" && e.op(i + 2) == "EQ"
            && e.op(i + 3).contains("PUSH") && e.op(i + 4) == "JUMPI" {
            let cond = e.st(i + 4, 2).unwrap_or_default();
            let taken = (eqh(&cond, "0x1") && e.op(i + 5) == "JUMPDEST")
                || (global && eqh(&cond, "0x0") && e.op(i + 5) == "PUSH2" && e.op(i + 6) == "JUMP" && e.op(i + 7) == "JUMPDEST");
            if taken {
                sel = add_leadning_zero_func_selector(&e.st(i + 2, 1)?);
                if !global && e.logging > 0 && is_first_call {
                    let info = json!({"type": "call", "structLogsStart": -1, "addr": contract, "gas": s.gas, "msg.sender": e.msg_sender[0]});
                    let l = e.logging;
                    e.add(info, l);
                    is_first_call = false;
                }
            }
        }
        // Vyper dispatcher match: PUSH4 PUSH1 MLOAD EQ ISZERO(=1) PUSH2 JUMPI
        if i + 4 < n && e.op(i) == "PUSH4" && e.op(i + 1) == "PUSH1" && e.op(i + 2) == "MLOAD" && e.op(i + 3) == "EQ"
            && e.op(i + 4) == "ISZERO" && e.st(i + 4, 1).map_or(false, |v| eqh(&v, "0x1"))
            && e.op(i + 5) == "PUSH2" && e.op(i + 6) == "JUMPI" {
            sel = add_leadning_zero_func_selector(&e.st(i + 3, 1)?);
        }

        let has_err = s.error.is_some();
        let next_deeper = e.depth(i + 1) == Some(depth + 1);
        // [ext] an opcode not defined at the fork executes as INVALID (only when the
        // trace agrees: the frame ends at this step)
        let mut op = s.op.as_str();
        if ext && (i + 1 == n || sl[i + 1].depth < depth) {
            // "invalid opcode: DELEGATECALL" (known but inactive op) or a hex form
            // ("opcode 0x5f not defined") = the op did not execute
            let undefined = ot_core::fork::is_invalid_opcode_step(s) || match ot_core::fork::step_executed_op(s) {
                Some(info) => !ot_core::fork::is_active(info, e.env.fork),
                None => ot_core::by_name(op).is_some() || op.starts_with("opcode ") || op.starts_with("0x"),
            };
            if undefined { op = "INVALID" }
        }
        // [ext] an op that failed on stack underflow did not execute: handle it only
        // as an exceptional halt (its operands are missing)
        if ext && has_err && op != "INVALID"
            && ot_core::by_name(op).map_or(false, |o| s.stack.as_ref().map_or(0, |v| v.len()) < o.inputs as usize)
        {
            op = "(stack underflow)";
        }

        // ---------- chain 1: frame entry ----------
        // [ext] an op that fails AND leaves the frame (next depth lower) must still reach chain 2
        let drop_next = e.depth(i + 1).map_or(false, |d| d < depth);
        'c1: {
        match op {
            "CREATE" | "CREATE2" | "EOFCREATE" if i + 1 < n => {
                let (value, offset, salt) = if op == "EOFCREATE" {
                    (e.st(i, 1)?, e.st(i, 3)?, Some(e.st(i, 2)?))
                } else {
                    (e.st(i, 1)?, e.st(i, 2)?, if op == "CREATE2" { Some(e.st(i, 4)?) } else { None })
                };
                py_offset = Some(offset);
                let mut addr = "0x0".to_string();
                for j in i + 1..n {
                    if sl[j].depth == depth { addr = e.st(j, 1).unwrap_or_else(|_| "0x0".into()); break }
                }
                let mut addr = py_addr(&addr, false);
                if ext && !has_err {
                    // address(this) of the creating frame (not the code address in a delegatecall)
                    let creator = py_addr(&e.get_msg_sender(false), true);
                    let size = if op == "EOFCREATE" { e.st(i, 4)? } else { e.st(i, 3)? };
                    if norm(&addr) == "0x0" {
                        // failed create: the address is still defined
                        if op == "CREATE2" {
                            let init = e.xmem(i, py_offset.as_deref().unwrap_or("0x0"), &size)?;
                            if let Some(a) = create2_address(&creator, salt.as_deref().unwrap_or("0x0"), &init) { addr = a }
                        } else if op == "CREATE" {
                            if let Some(&nonce) = e.nonces.get(&creator) { addr = create_address(&creator, nonce) }
                        }
                    }
                    // nonce bump: create ran (frame) or empty initcode deployed
                    let empty_ok = norm(&size) == "0x0" && e.st(i + 1, 1).map_or(false, |v| norm(&v) != "0x0");
                    if next_deeper || empty_ok {
                        if let Some(n) = e.nonces.get_mut(&creator) { *n += 1 }
                        // EIP-161 (Spurious Dragon): new contracts start at nonce 1
                        let start = if e.env.fork >= ot_core::Fork::SpuriousDragon { 1 } else { 0 };
                        // (an address that existed with nonce 0 and no code also gets it)
                        e.nonces.insert(addr.clone(), start);
                    }
                }
                let mut info = json!({"type": op.to_lowercase(), "structLogsStart": i, "addr": addr});
                if !next_deeper {
                    // no init frame (empty initcode / failed before execution);
                    // an op that itself errored (OOG, write protection) did nothing: no leaf
                    if ext && !has_err {
                        let mut m = obj(info);
                        m.insert("msg.sender".into(), json!(e.get_msg_sender(false)));
                        m.insert("msg.value".into(), json!(value));
                        e.leaf(i, m, None, &addr);
                    }
                    if ext && drop_next { break 'c1; }
                    continue 'steps;
                }
                e.increment_logging(&addr);
                let sender = e.get_msg_sender(false);
                info["msg.sender"] = json!(sender);
                if !global { info["name"] = json!("constructor") }
                if ext {
                    info["msg.value"] = json!(value);
                    if let Some(sa) = salt { info["salt"] = json!(sa) }
                    // init code, like the root create's "calldata" (EOFCREATE: the input data)
                    let size = if op == "EOFCREATE" { e.st(i, 4)? } else { e.st(i, 3)? };
                    let init = e.xmem(i, py_offset.as_deref().unwrap_or("0x0"), &size)?;
                    info["calldata"] = json!(format!("0x{init}"));
                }
                if global { e.add_rule(info, &addr) } else if e.logging > 0 { let l = e.logging; e.add(info, l) }
                e.created.insert(addr.clone());
                e.push_frame(sender, addr, false, CallData::default(), &mut sel, "constructor");
            }
            "CALL" | "CALLCODE" if !has_err => {
                let gas = hex_to_json_int(&e.st(i, 1)?)?;
                let raw_addr = e.st(i, 2)?;
                let value = e.st(i, 3)?;
                let (ao, al, ro, rl) = (e.st(i, 4)?, e.st(i, 5)?, e.st(i, 6)?, e.st(i, 7)?);
                let calldata = e.xmem(i, &ao, &al)?;
                let stale = py_calldata.clone();
                py_calldata = calldata.clone();
                let addr = py_addr(&raw_addr, true);
                let ty = op.to_lowercase();
                let leaf_info = |e: &Engine| {
                    let mut m = obj(json!({"type": ty, "structLogsStart": i, "gas": gas, "addr": addr,
                        "msg.value": value, "msg.sender": e.get_msg_sender(false), "retOffset": ro, "retLength": rl}));
                    if op == "CALL" { m.insert("name".into(), json!("fallback")); m.insert("inputs".into(), json!([])); }
                    m.insert("Raw calldata".into(), json!(calldata));
                    m
                };
                if is_low_precompile(&raw_addr) {
                    if ext { let m = leaf_info(&e); e.leaf(i, m, Some((&ro, &rl)), &addr); }
                    if ext && drop_next { break 'c1; }
                    continue 'steps;
                }
                if !next_deeper {
                    if op == "CALL" {
                        // Python: CALL without depth increase -> "fallback" leaf
                        let mut m = leaf_info(&e);
                        if !global { m.shift_remove("Raw calldata"); }
                        if ext { e.leaf(i, m, Some((&ro, &rl)), &addr) } else if e.logging > 0 {
                            m.insert("structLogsEnd".into(), json!(i));
                            // keep Python key order: structLogsEnd right after structLogsStart
                            let m = reorder_end(m);
                            let l = e.logging + 1;
                            e.add(Value::Object(m), l);
                        }
                    } else if ext {
                        let m = leaf_info(&e);
                        e.leaf(i, m, Some((&ro, &rl)), &addr);
                    }
                    if ext && drop_next { break 'c1; }
                    continue 'steps;
                }
                e.increment_logging(&addr);
                let sender = e.get_msg_sender(false);
                let mut info = json!({"type": ty, "structLogsStart": i, "gas": gas, "addr": addr,
                    "msg.value": value, "msg.sender": sender, "retOffset": ro, "retLength": rl});
                if global { info["Raw calldata"] = json!(calldata) } else if op == "CALLCODE" { info["Raw calldata"] = json!(stale) }
                e.add_rule(info, &addr);
                e.push_frame(sender, addr, op == "CALLCODE", CallData { calldata, fixed: true, calldatasize: None }, &mut sel, "");
            }
            "STATICCALL" | "DELEGATECALL" if !has_err => {
                let gas = hex_to_json_int(&e.st(i, 1)?)?;
                let raw_addr = e.st(i, 2)?;
                let (ao, al, ro, rl) = (e.st(i, 3)?, e.st(i, 4)?, e.st(i, 5)?, e.st(i, 6)?);
                let calldata = e.xmem(i, &ao, &al)?;
                py_calldata = calldata.clone();
                let addr = py_addr(&raw_addr, true);
                let delegate = op == "DELEGATECALL";
                let ty = op.to_lowercase();
                if is_low_precompile(&raw_addr) || !next_deeper {
                    if ext {
                        let mut m = obj(json!({"type": ty, "structLogsStart": i, "gas": gas, "addr": addr,
                            "msg.sender": e.get_msg_sender(delegate), "retOffset": ro, "retLength": rl}));
                        if delegate { m.insert("proxy".into(), json!(e.contracts.last().cloned().unwrap_or_default())); }
                        m.insert("Raw calldata".into(), json!(calldata));
                        e.leaf(i, m, Some((&ro, &rl)), &addr);
                    }
                    if ext && drop_next { break 'c1; }
                    continue 'steps;
                }
                e.increment_logging(&addr);
                let sender = e.get_msg_sender(delegate);
                let mut info = json!({"type": ty, "structLogsStart": i, "gas": gas, "addr": addr, "msg.sender": sender,
                    "retOffset": ro, "retLength": rl});
                if delegate { info["proxy"] = json!(e.contracts.last().cloned().unwrap_or_default()) }
                if global { info["Raw calldata"] = json!(calldata) }
                if !global && delegate && e.logging == 2 && is_first_call && !eqh(&addr, &contract) {
                    // parser.py: origin -> proxy, proxy frame missing from the tree
                    let ci = json!({"type": "call", "structLogsStart": 0, "gas": sl[0].gas, "addr": e.contracts.last().cloned().unwrap_or_default(),
                        "msg.sender": e.origin, "retOffset": ro, "retLength": rl});
                    let l = e.logging - 1;
                    e.add(ci, l);
                }
                e.add_rule(info, &addr);
                e.push_frame(sender, addr, delegate, CallData { calldata, fixed: true, calldatasize: None }, &mut sel, "");
            }
            "EXTCALL" | "EXTDELEGATECALL" | "EXTSTATICCALL" if !has_err => {
                // EIP-7069: target, input_offset, input_size[, value]; no gas arg
                let raw_addr = e.st(i, 1)?;
                let (ao, al) = (e.st(i, 2)?, e.st(i, 3)?);
                let value = if op == "EXTCALL" { Some(e.st(i, 4)?) } else { None };
                let calldata = e.xmem(i, &ao, &al)?;
                py_calldata = calldata.clone();
                let addr = py_addr(&raw_addr, true);
                let delegate = op == "EXTDELEGATECALL";
                let mut info = obj(json!({"type": op.to_lowercase(), "structLogsStart": i, "addr": addr}));
                if let Some(v) = &value { info.insert("msg.value".into(), json!(v)); }
                if !next_deeper {
                    if ext {
                        info.insert("msg.sender".into(), json!(e.get_msg_sender(delegate)));
                        info.insert("Raw calldata".into(), json!(calldata));
                        e.leaf(i, info, None, &addr);
                    }
                    if ext && drop_next { break 'c1; }
                    continue 'steps;
                }
                e.increment_logging(&addr);
                let sender = e.get_msg_sender(delegate);
                info.insert("msg.sender".into(), json!(sender));
                if delegate { info.insert("proxy".into(), json!(e.contracts.last().cloned().unwrap_or_default())); }
                info.insert("Raw calldata".into(), json!(calldata));
                e.add_rule(Value::Object(info), &addr);
                e.push_frame(sender, addr, delegate, CallData { calldata, fixed: true, calldatasize: None }, &mut sel, "");
            }
            _ => {}
        }
        }

        // ---------- chain 2: frame exit ----------
        let mut abnormal = false;
        let l = e.logging;
        let in_bound = l > 0 && (l as i64) < bound;
        let mut exit_kind: Option<&str> = None;
        let end_info = |e: &mut Engine, gasless: bool| {
            if e.logging > 0 {
                let l = e.logging;
                e.update_ok(json!({"structLogsEnd": i}), l);
                e.update_ok(json!({"gasEnd": s.gas}), l);
                if gasless && global { e.update_ok(json!({"gasless": true}), l) }
            }
        };
        if op == "RETURN" || op == "RETURNCONTRACT" {
            let cd = e.cur_cd();
            py_calldata = cd.calldata.clone();
            end_info(&mut e, false);
            if in_bound && sel != "constructor" && op == "RETURN" {
                let (off, len) = (e.st(i, 1)?, e.st(i, 2)?);
                py_offset = Some(off.clone());
                py_length = Some(len.clone());
                if cd.fixed { sel = format!("0x{}", py_slice(&cd.calldata, 0, 8)) }
                if global {
                    let r = e.xmem(i, &off, &len)?;
                    e.update_ok(json!({"Selector": sel, "Raw returnvalue": r, "Raw calldata": cd.calldata}), l);
                } else {
                    let map = e.sig_map();
                    let name = if map.is_empty() { None } else { Some(map.get(&sel).map(|s| s.0.clone()).unwrap_or_else(|| "fallback".into())) };
                    if !e.tree.internal_calls.is_empty() {
                        let special = ["getTokenRecord", "getFNFT", "getEthToTokenInputPrice", "getTokenToEthInputPrice", "ethToTokenSwapInput"];
                        if name.as_deref().map_or(false, |n| special.contains(&n)) {
                            let _ = e.tree.update_info(obj(json!({"name": name})), l, true);
                        } else {
                            let [nm, ct, cdv, rt, rd] = e.get_func_specs(&map, &sel, &cd.calldata, Some((e.mem(i), &off, &len)));
                            e.update_ok(json!({"name": nm, "Selector": sel, "Decoded returnvalue types": rt, "Decoded returnvalue": rd,
                                "Decoded calldata types": ct, "Decoded calldata": cdv}), l);
                        }
                    }
                }
            }
            exit_kind = Some(if op == "RETURN" { "return" } else { "returncontract" });
            e.pop_frame(&mut sel);
        } else if matches!(op, "STOP" | "REVERT" | "SELFDESTRUCT" | "INVALID") {
            let cd = e.cur_cd();
            py_calldata = cd.calldata.clone();
            end_info(&mut e, false);
            if in_bound {
                if cd.fixed { sel = format!("0x{}", py_slice(&cd.calldata, 0, 8)) }
                if global {
                    e.update_ok(json!({"Selector": sel, "Raw returnvalue": "", "Raw calldata": cd.calldata}), l);
                } else {
                    let map = e.sig_map();
                    let [nm, ct, cdv, _, _] = e.get_func_specs(&map, &sel, &cd.calldata, None);
                    let nm = if op == "SELFDESTRUCT" { json!("selfdestruct") } else { nm };
                    e.update_ok(json!({"name": nm, "Selector": sel, "Decoded returnvalue types": null, "Decoded returnvalue": null,
                        "Decoded calldata types": ct, "Decoded calldata": cdv}), l);
                }
            }
            if ext && op == "SELFDESTRUCT" && l > 0 {
                let this = py_addr(&e.get_msg_sender(false), true);
                let beneficiary = e.st(i, 1).map(|b| py_addr(&b, true)).unwrap_or_default();
                let destroyed = ot_core::fork::selfdestruct_deletes(e.env.fork, e.created.contains(&this));
                e.update_ok(json!({"selfdestruct": {"address": this, "beneficiary": beneficiary, "destroyed": destroyed}}), l);
            }
            abnormal = op == "REVERT" || op == "INVALID";
            exit_kind = Some(match op { "STOP" => "stop", "REVERT" => "revert", "SELFDESTRUCT" => "selfdestruct", _ => "invalid" });
            e.pop_frame(&mut sel);
        } else if i + 1 < n && sl[i + 1].depth < depth && !TERMINATING.contains(&op) {
            // gasless: out of gas / stack error / any abnormal exit
            let cd = e.cur_cd();
            py_calldata = cd.calldata.clone();
            end_info(&mut e, true);
            if in_bound {
                if global {
                    if s.memory.is_none() && !ext {
                        e.update_ok(json!({"Selector": sel, "Raw calldata": cd.calldata}), l);
                    } else {
                        let r = if ext { String::new() } else {
                            match (&py_offset, &py_length) {
                                (Some(o), Some(le)) => e.xmem(i, o, le).unwrap_or_default(),
                                _ => String::new(), // Python: NameError
                            }
                        };
                        e.update_ok(json!({"Selector": sel, "Raw returnvalue": r, "Raw calldata": cd.calldata}), l);
                    }
                } else {
                    let map = e.sig_map();
                    let [nm, ct, cdv, _, _] = e.get_func_specs(&map, &sel, &cd.calldata, None);
                    let nm = json!(format!("{}(gasless)", crate::py_str(&nm)));
                    e.update_ok(json!({"name": nm, "Selector": sel, "Decoded returnvalue types": null, "Decoded returnvalue": null,
                        "Decoded calldata types": ct, "Decoded calldata": cdv}), l);
                }
            }
            abnormal = true;
            exit_kind = Some("gasless");
            e.pop_frame(&mut sel);
        } else if has_err {
            if global { e.tree.info.insert("isRevert".into(), json!(true)); }
            if ext { end_info(&mut e, false) }
            abnormal = true;
            exit_kind = Some("error");
            e.pop_frame(&mut sel);
            if i + 1 == n {
                if ext && l > 0 { mark_exit(&mut e.tree, l, "error", s, true) }
                break;
            }
        }
        if ext && !abnormal && exit_kind.is_some() && i + 1 < n && sl[i + 1].depth + 1 == depth {
            // the parent's next step holds the success flag / created address
            if e.st(i + 1, 1).map_or(false, |v| norm(&v) == "0x0") { abnormal = true; }
        }
        if ext && l > 0 {
            if let Some(k) = exit_kind { mark_exit(&mut e.tree, l, k, s, abnormal) }
        }
        if ext && exit_kind.is_some() {
            if abnormal { e.rollback_nonces() } else { e.last_snap = None }
        }
        if ext {
            // close every frame deeper than the next step (exceptional halt of any op,
            // or trace end); geth never skips this for us
            let want = if i + 1 < n { e.depth(i + 1).unwrap_or(0) as usize } else { 0 };
            while e.contracts.len() > want {
                let l = e.logging;
                if l > 0 {
                    e.update_ok(json!({"structLogsEnd": i}), l);
                    e.update_ok(json!({"gasEnd": s.gas}), l);
                    mark_exit(&mut e.tree, l, "error", s, true);
                }
                e.pop_frame(&mut sel);
                e.rollback_nonces();
                abnormal = true;
                if exit_kind.is_none() { exit_kind = Some("error") }
            }
        }
        if ext && abnormal && exit_kind.map_or(false, |k| k == "gasless" || k == "error") {
            continue; // the faulting op did not execute; do not record its effects
        }

        // ---------- chain 3: state access ----------
        let l = e.logging;
        match op {
            "SLOAD" => {
                let key = e.st(i, 1)?;
                let value = e.top_next(i)?;
                if global && l > 0 {
                    let _ = e.tree.update_info_list("sload/sstore", json!(["sload", key, value, pc, i]), l);
                }
            }
            "SSTORE" => {
                let (key, value) = (e.st(i, 1)?, e.st(i, 2)?);
                if l > 0 {
                    let _ = if global {
                        e.tree.update_info_list("sload/sstore", json!(["sstore", key, value, pc, i]), l)
                    } else {
                        e.tree.update_info_list("sstore", json!([key, value, pc]), l)
                    };
                }
            }
            "TLOAD" | "TSTORE" if ext => {
                let key = e.st(i, 1)?;
                let value = if op == "TLOAD" { e.top_next(i)? } else { e.st(i, 2)? };
                if l > 0 {
                    let _ = e.tree.update_info_list("tload/tstore", json!([op.to_lowercase(), key, value, pc, i]), l);
                }
            }
            "LOG0" | "LOG1" | "LOG2" | "LOG3" | "LOG4" if ext => {
                let k = (op.as_bytes()[3] - b'0') as usize;
                let (off, len) = (e.st(i, 1)?, e.st(i, 2)?);
                let topics: Vec<String> = (0..k).map(|t| e.st(i, 3 + t)).collect::<Result<_>>()?;
                let data = e.xmem(i, &off, &len)?;
                if l > 0 {
                    let _ = e.tree.update_info_list("logs", json!({"op": op, "topics": topics, "data": data, "pc": pc, "ii": i}), l);
                }
            }
            "CALLDATASIZE" => {
                let size = e.top_next(i)?;
                if let Some(c) = e.calldata.last_mut() {
                    if c.calldatasize.is_none() { c.calldatasize = Some(size) }
                }
            }
            "CALLDATACOPY" => {
                py_offset = Some(e.st(i, 2)?);
                py_length = Some(e.st(i, 3)?);
            }
            "CALLDATALOAD" => {
                let index = e.st(i, 1)?;
                let value = e.top_next(i)?;
                if let Some(c) = e.calldata.last_mut() {
                    if !global || !c.fixed {
                        let size = match &c.calldatasize {
                            Some(sz) => crate::decoder::hex_to_u128(sz)?.min(i64::MAX as u128) as i128,
                            None => -1,
                        };
                        c.calldata = e.d.get_calldata_hex(&c.calldata, size, &index, &value)?;
                    }
                }
            }
            "ADDRESS" | "CALLER" if ext => {
                let v = py_addr(&e.top_next(i)?, true);
                let zero = |a: &str| norm(a) == "0x0";
                let k = e.contracts.len();
                if op == "ADDRESS" && k > 0 && zero(&e.contracts[k - 1]) {
                    e.contracts[k - 1] = v.clone();
                    if l > 0 { e.update_ok(json!({"addr": v}), l) }
                } else if op == "CALLER" && k > 0 && zero(e.msg_sender.last().map(String::as_str).unwrap_or("x")) {
                    *e.msg_sender.last_mut().unwrap() = v.clone();
                    if l > 0 { e.update_ok(json!({"msg.sender": v}), l) }
                    if k > 1 && !e.is_delegate[k - 1] && zero(&e.contracts[k - 2]) {
                        e.contracts[k - 2] = v.clone();
                        if l > 1 { e.update_ok(json!({"addr": v}), l - 1) }
                    }
                }
            }
            "CALLVALUE" => {
                let v = e.top_next(i)?;
                if l > 0 { e.update_ok(json!({"msg.value": v}), l) }
            }
            "SELFBALANCE" if global => {
                let v = e.top_next(i)?;
                if l > 0 { let _ = e.tree.update_info_list("selfbalance", json!([v, i]), l); }
            }
            "BALANCE" if global => {
                let a = py_addr(&e.st(i, 1)?, false);
                let b = e.top_next(i)?;
                if l > 0 { let _ = e.tree.update_info_list("balance", json!([a, b, i]), l); }
            }
            _ => {}
        }
    }
    let _ = py_calldata;

    if ext {
        if failed {
            if let Some(r) = e.tree.internal_calls.first_mut() { r.info.insert("reverted".into(), json!(true)); }
        }
        for c in &mut e.tree.internal_calls { propagate_revert(c, false) }
    }
    Ok(e.tree)
}

fn reorder_end(m: Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let end = m.get("structLogsEnd").cloned();
    for (k, v) in m {
        if k == "structLogsEnd" { continue }
        let is_start = k == "structLogsStart";
        out.insert(k, v);
        if is_start { if let Some(e) = &end { out.insert("structLogsEnd".into(), e.clone()); } }
    }
    out
}

/// Extended keys on the node at `depth`: "exit", "reverted", "error".
fn mark_exit(t: &mut TraceTree, depth: usize, kind: &str, s: &StructLog, abnormal: bool) {
    let mut node = t;
    for _ in 0..depth {
        let Some(last) = node.internal_calls.last_mut() else { return };
        node = last;
    }
    if node.info.contains_key("meta") { return }
    node.info.insert("exit".into(), json!(kind));
    if abnormal { node.info.insert("reverted".into(), json!(true)); }
    if let Some(err) = &s.error { node.info.insert("error".into(), err.clone()); }
}

fn propagate_revert(t: &mut TraceTree, parent: bool) {
    let r = parent || t.info.get("reverted") == Some(&Value::Bool(true));
    if r && !t.info.contains_key("reverted") { t.info.insert("reverted".into(), json!(true)); }
    for c in &mut t.internal_calls { propagate_revert(c, r) }
}

/// Address of the contract created by a creation tx: ctx override, else the
/// value of ADDRESS at depth 1, else "0x" + 40 zeros.
fn created_address(_meta: &TxMeta, trace: &Trace, ctx: &ParseCtx) -> String {
    if let Some(a) = &ctx.created_address { return a.to_lowercase() }
    let sl = &trace.struct_logs;
    for (i, s) in sl.iter().enumerate() {
        if s.depth == 1 && s.op == "ADDRESS" {
            if let Some(v) = sl.get(i + 1).and_then(|n| n.stack.as_ref()).and_then(|st| st.last()) {
                return py_addr(v, true);
            }
        }
    }
    format!("0x{}", "0".repeat(40))
}

/// EIP-1014 address: keccak256(0xff ++ sender ++ salt ++ keccak256(init))[12..].
pub fn create2_address(sender: &str, salt: &str, init_hex: &str) -> Option<String> {
    use alloy_primitives::{hex, Address, B256, U256};
    let sender: Address = py_addr(sender, true).parse().ok()?;
    let h = salt.trim_start_matches("0x");
    let salt = B256::from(U256::from_str_radix(if h.is_empty() { "0" } else { h }, 16).ok()?);
    let init = hex::decode(init_hex).ok()?;
    Some(format!("{:#x}", sender.create2_from_code(salt, init)))
}

/// CREATE address: keccak256(rlp([sender, nonce]))[12..].
pub fn create_address(sender: &str, nonce: u64) -> String {
    let sender: alloy_primitives::Address = py_addr(sender, true).parse().unwrap_or_default();
    let mut n: Vec<u8> = match nonce {
        0 => vec![0x80],
        1..=0x7f => vec![nonce as u8],
        _ => {
            let be: Vec<u8> = nonce.to_be_bytes().iter().copied().skip_while(|&b| b == 0).collect();
            let mut v = vec![0x80 + be.len() as u8];
            v.extend(be);
            v
        }
    };
    let mut rlp = vec![0xc0 + (21 + n.len()) as u8, 0x94];
    rlp.extend_from_slice(sender.as_slice());
    rlp.append(&mut n);
    let h = alloy_primitives::keccak256(&rlp);
    format!("0x{}", alloy_primitives::hex::encode(&h[12..]))
}

#[cfg(test)]
mod addr_tests {
    use super::*;
    #[test]
    fn create_addrs() {
        // well-known: 0x6ac7ea33f8831ea9dcc53393aaa88b25a785dbf0 nonce 0/1
        assert_eq!(create_address("0x6ac7ea33f8831ea9dcc53393aaa88b25a785dbf0", 0), "0xcd234a471b72ba2f1ccf0a70fcaba648a5eecd8d");
        assert_eq!(create_address("0x6ac7ea33f8831ea9dcc53393aaa88b25a785dbf0", 1), "0x343c43a37d37dff08ae8c4a11544c718abb4fcf8");
        // EIP-1014 example 0
        assert_eq!(create2_address("0x0000000000000000000000000000000000000000", "0x0", "00").unwrap(), "0x4d1a2e2bb4f88f0250f26ffff098b0b30b26bf38");
    }
}

/// `ctx.evm`, or (when the caller left the default) detection from the trace alone.
fn resolve_env(meta: &TxMeta, trace: &Trace, ctx: &ParseCtx) -> ot_core::EvmEnv {
    let _ = meta;
    if ctx.evm.source != ot_core::ForkSource::Default { return ctx.evm.clone() }
    let mut env = ot_core::EvmEnv::detect(ot_core::DetectInput { trace: Some(trace), ..Default::default() });
    env.client = ctx.evm.client;
    env
}
