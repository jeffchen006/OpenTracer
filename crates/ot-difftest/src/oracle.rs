//! Oracle A: revm as ground truth.
//!
//! [`GethInspector`] turns a revm execution into
//! 1. geth-identical `debug_traceTransaction` struct logs (pc, op, gas, gasCost,
//!    depth from 1, stack as minimal "0x" hex bottom..top, memory as 32-byte
//!    hex words without 0x, `storage` on SLOAD/SSTORE, `error` on the failing step), and
//! 2. a ground-truth call tree ([`GtCall`]) with kind, caller, target, code
//!    address, value, input, output, success, storage/transient accesses, logs.

use ot_core::{StructLog, Trace, TxMeta};
use revm::{
    context::{BlockEnv, CfgEnv, ContextTr, TxEnv},
    database::{CacheDB, EmptyDB},
    interpreter::{
        interpreter::EthInterpreter, interpreter_types::{InputsTr, Jumps, LoopControl, MemoryTr},
        CallInputs, CallOutcome, CallScheme, CreateInputs, CreateOutcome, CreateScheme, Interpreter,
    },
    primitives::{hardfork::SpecId, Address, Bytes, Log, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, InspectEvm, Inspector, MainBuilder, MainContext,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Kind of a ground-truth frame (lowercase, same strings as Python `info["type"]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind { Call, Callcode, Delegatecall, Staticcall, Create, Create2 }

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Call => "call", Kind::Callcode => "callcode", Kind::Delegatecall => "delegatecall",
            Kind::Staticcall => "staticcall", Kind::Create => "create", Kind::Create2 => "create2",
        }
    }
}

/// One storage-like access inside a frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GtAccess {
    /// "sload" | "sstore" | "tload" | "tstore"
    pub op: &'static str,
    /// Account whose storage is accessed (the executing context address).
    pub address: String,
    /// Minimal hex ("0x..").
    pub key: String,
    pub value: String,
    pub pc: u64,
    /// Index into struct logs.
    pub step: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GtLog { pub address: String, pub topics: Vec<String>, pub data: String, pub step: Option<usize> }

/// Ground-truth call frame.
#[derive(Debug, Clone, Serialize)]
pub struct GtCall {
    pub kind: Kind,
    /// msg.sender as seen by the callee.
    pub caller: String,
    /// Context (storage) address; for CREATE the new contract (None if failed early).
    pub target: Option<String>,
    /// Address whose code runs (delegatecall/callcode: the implementation).
    pub code_address: Option<String>,
    /// msg.value (apparent value for delegatecall), minimal hex.
    pub value: String,
    pub input: String,
    pub output: String,
    pub success: bool,
    pub reverted: bool,
    /// revm InstructionResult as text.
    pub result: String,
    pub gas_limit: u64,
    /// 1-based depth of steps executed inside this frame.
    pub depth: u64,
    /// Struct-log index of the opcode (CALL/CREATE/..) that opened this frame; None for the root.
    pub opened_at: Option<usize>,
    /// First and last struct-log index executed in this frame (None: no code ran, e.g. EOA/precompile).
    pub first_step: Option<usize>,
    pub last_step: Option<usize>,
    pub is_precompile: bool,
    pub accesses: Vec<GtAccess>,
    pub logs: Vec<GtLog>,
    pub selfdestruct: Option<(String, String)>,
    pub children: Vec<GtCall>,
}

impl GtCall {
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a GtCall, usize)) { self.walk_d(f, 0) }
    fn walk_d<'a>(&'a self, f: &mut impl FnMut(&'a GtCall, usize), d: usize) {
        f(self, d);
        for c in &self.children { c.walk_d(f, d + 1) }
    }
    pub fn count(&self) -> usize { let mut n = 0; self.walk(&mut |_, _| n += 1); n }
}

pub fn hx(u: U256) -> String { format!("{u:#x}") }
pub fn addr(a: Address) -> String { format!("{a:#x}") }
pub fn bytes_hex(b: &[u8]) -> String { let mut s = String::with_capacity(2 + 2 * b.len()); s.push_str("0x"); for x in b { s.push_str(&format!("{x:02x}")) } s }
fn pad(u: U256) -> String { format!("{u:064x}") }

struct Pending {
    idx: usize,
    gas_before: u64,
    op: u8,
    stack_top: Vec<U256>,
    storage_addr: Address,
}

/// revm inspector producing geth struct logs + ground-truth tree.
#[derive(Default)]
pub struct GethInspector {
    pub logs: Vec<StructLog>,
    /// Stack length at step_end for each struct log (for terminating ops).
    pub stack_len_after: Vec<usize>,
    pub with_memory: bool,
    pub with_storage: bool,
    stack: Vec<GtCall>,
    pub root: Option<GtCall>,
    pending: Option<Pending>,
    storage: BTreeMap<Address, Map<String, Value>>,
    /// Fork the tx runs under (op names as geth prints them at that fork, e.g. DIFFICULTY pre-Paris).
    pub fork: Option<ot_core::Fork>,
    /// Dialect of a geth binary older than the fork that added an op: such ops print as
    /// "opcode 0xNN not defined". Default (false): modern geth, which names every known op
    /// and reports "invalid opcode: TLOAD" when it is not active yet.
    pub old_geth_names: bool,
    /// Approx. bytes of step snapshots so far; past `MEM_BUDGET` or `MAX_STEPS` nothing more
    /// is recorded and `truncated` is set (callers skip such runs).
    pub mem_bytes: usize,
    pub truncated: bool,
}

/// Max total memory-snapshot bytes per run (geth would emit them; we cannot hold them).
pub const MEM_BUDGET: usize = 512 << 20;
/// Max struct logs recorded per run.
pub const MAX_STEPS: usize = 400_000;

impl GethInspector {
    pub fn new() -> Self { Self { with_memory: true, with_storage: true, ..Default::default() } }

    fn push_frame(&mut self, f: GtCall) { self.stack.push(f) }
    fn pop_frame(&mut self, success: bool, reverted: bool, result: String, output: &[u8], target: Option<String>, precompile: bool) {
        let mut f = self.stack.pop().expect("frame");
        f.success = success;
        f.reverted = reverted;
        f.result = result;
        f.output = bytes_hex(output);
        f.is_precompile = precompile;
        if f.target.is_none() { f.target = target.clone(); f.code_address = target; }
        match self.stack.last_mut() {
            Some(p) => p.children.push(f),
            None => self.root = Some(f),
        }
    }
}

impl<CTX: ContextTr> Inspector<CTX, EthInterpreter> for GethInspector {
    fn step(&mut self, interp: &mut Interpreter<EthInterpreter>, _ctx: &mut CTX) {
        let op = interp.bytecode.opcode();
        let data = interp.stack.data();
        let stack: Vec<String> = data.iter().map(|v| hx(*v)).collect();
        let msz = interp.memory.size();
        self.mem_bytes += msz + 72 * interp.stack.len() + 200;
        if self.mem_bytes > MEM_BUDGET || self.logs.len() >= MAX_STEPS { self.truncated = true }
        if self.truncated { self.pending = None; return }
        let memory = if self.with_memory && !self.truncated {
            let m = interp.memory.slice(0..interp.memory.size());
            Some(m.chunks(32).map(|c| { let mut s = String::with_capacity(64); for b in c { s.push_str(&format!("{b:02x}")) } s }).collect())
        } else { None };
        let name = op_name(op, self.fork, self.old_geth_names);
        let idx = self.logs.len();
        self.logs.push(StructLog {
            pc: interp.bytecode.pc() as u64,
            op: name,
            gas: interp.gas.remaining(),
            gas_cost: Some(0),
            depth: interp.input.depth() as u64 + 1,
            stack: Some(stack),
            memory,
            ..Default::default()
        });
        self.stack_len_after.push(data.len());
        let n = data.len();
        let top: Vec<U256> = data[n.saturating_sub(3)..].iter().rev().copied().collect();
        let storage_addr = interp.input.target_address();
        if let Some(f) = self.stack.last_mut() {
            if f.first_step.is_none() { f.first_step = Some(idx) }
            f.last_step = Some(idx);
        }
        self.pending = Some(Pending { idx, gas_before: interp.gas.remaining(), op, stack_top: top, storage_addr });
    }

    fn step_end(&mut self, interp: &mut Interpreter<EthInterpreter>, _ctx: &mut CTX) {
        let Some(p) = self.pending.take() else { return };
        let after = interp.gas.remaining();
        let cost = p.gas_before.saturating_sub(after);
        let res = interp.bytecode.instruction_result();
        let failed = res.map(|r| !(r.is_ok() || r.is_revert())).unwrap_or(false);
        let data = interp.stack.data();
        self.stack_len_after[p.idx] = data.len();
        let log = &mut self.logs[p.idx];
        log.gas_cost = Some(cost);
        if failed {
            let h = log.stack.as_ref().map(|s| s.len()).unwrap_or(0);
            log.error = Some(Value::String(geth_error(&format!("{:?}", res.unwrap()), p.op, h, &log.op)));
            return;
        }
        let rec = |op: &'static str, key: U256, value: U256| GtAccess {
            op, address: addr(p.storage_addr), key: hx(key), value: hx(value), pc: log.pc, step: p.idx,
        };
        let acc = match p.op {
            0x54 if !p.stack_top.is_empty() && !data.is_empty() => Some(rec("sload", p.stack_top[0], *data.last().unwrap())),
            0x55 if p.stack_top.len() >= 2 => Some(rec("sstore", p.stack_top[0], p.stack_top[1])),
            0x5c if !p.stack_top.is_empty() && !data.is_empty() => Some(rec("tload", p.stack_top[0], *data.last().unwrap())),
            0x5d if p.stack_top.len() >= 2 => Some(rec("tstore", p.stack_top[0], p.stack_top[1])),
            _ => None,
        };
        if let Some(a) = acc {
            if self.with_storage && (a.op == "sload" || a.op == "sstore") {
                let k = U256::from_str_radix(a.key.trim_start_matches("0x"), 16).unwrap();
                let v = U256::from_str_radix(a.value.trim_start_matches("0x"), 16).unwrap();
                let m = self.storage.entry(p.storage_addr).or_default();
                m.insert(pad(k), Value::String(pad(v)));
                log.storage = Some(m.clone());
            }
            if let Some(f) = self.stack.last_mut() { f.accesses.push(a) }
        }
    }

    fn log_full(&mut self, _interp: &mut Interpreter<EthInterpreter>, _ctx: &mut CTX, log: Log) {
        let step = self.logs.len().checked_sub(1);
        if let Some(f) = self.stack.last_mut() {
            f.logs.push(GtLog {
                address: addr(log.address),
                topics: log.topics().iter().map(|t| format!("{t:#x}")).collect(),
                data: bytes_hex(&log.data.data),
                step,
            });
        }
    }

    fn call(&mut self, ctx: &mut CTX, inputs: &mut CallInputs) -> Option<CallOutcome> {
        let kind = match inputs.scheme {
            CallScheme::Call => Kind::Call,
            CallScheme::CallCode => Kind::Callcode,
            CallScheme::DelegateCall => Kind::Delegatecall,
            CallScheme::StaticCall => Kind::Staticcall,
        };
        let input = inputs.input.bytes(ctx);
        let depth = self.stack.len() as u64 + 1;
        let opened_at = if self.stack.is_empty() { None } else { self.logs.len().checked_sub(1) };
        self.push_frame(GtCall {
            kind,
            caller: addr(inputs.caller),
            target: Some(addr(inputs.target_address)),
            code_address: Some(addr(inputs.bytecode_address)),
            value: hx(inputs.value.get()),
            input: bytes_hex(&input),
            output: "0x".into(),
            success: false, reverted: false, result: String::new(),
            gas_limit: inputs.gas_limit,
            depth, opened_at, first_step: None, last_step: None, is_precompile: false,
            accesses: vec![], logs: vec![], selfdestruct: None, children: vec![],
        });
        None
    }

    fn call_end(&mut self, _ctx: &mut CTX, _inputs: &CallInputs, outcome: &mut CallOutcome) {
        let r = outcome.result.result;
        let out = outcome.result.output.clone();
        self.pop_frame(r.is_ok(), r.is_revert(), format!("{r:?}"), &out, None, outcome.was_precompile_called);
    }

    fn create(&mut self, _ctx: &mut CTX, inputs: &mut CreateInputs) -> Option<CreateOutcome> {
        let kind = match inputs.scheme() { CreateScheme::Create2 { .. } => Kind::Create2, _ => Kind::Create };
        let depth = self.stack.len() as u64 + 1;
        let opened_at = if self.stack.is_empty() { None } else { self.logs.len().checked_sub(1) };
        self.push_frame(GtCall {
            kind,
            caller: addr(inputs.caller()),
            target: None, code_address: None,
            value: hx(inputs.value()),
            input: bytes_hex(inputs.init_code()),
            output: "0x".into(),
            success: false, reverted: false, result: String::new(),
            gas_limit: inputs.gas_limit(),
            depth, opened_at, first_step: None, last_step: None, is_precompile: false,
            accesses: vec![], logs: vec![], selfdestruct: None, children: vec![],
        });
        None
    }

    fn create_end(&mut self, _ctx: &mut CTX, _inputs: &CreateInputs, outcome: &mut CreateOutcome) {
        let r = outcome.result.result;
        let out = outcome.result.output.clone();
        let a = outcome.address.map(addr);
        // revm reports an aborted CREATE (EIP-2681 nonce overflow, depth, balance) as Ok without
        // an address; the EVM pushes 0, so it failed.
        let ok = r.is_ok() && a.is_some();
        self.pop_frame(ok, r.is_revert(), if ok || !r.is_ok() { format!("{r:?}") } else { "CreateAborted".into() }, &out, a, false);
    }

    fn selfdestruct(&mut self, contract: Address, target: Address, _value: U256) {
        if let Some(f) = self.stack.last_mut() { f.selfdestruct = Some((addr(contract), addr(target))) }
    }
}

/// geth error string (core/vm/errors.go) for a revm InstructionResult name.
/// geth `OpCode.String()`: mnemonic if the binary knows the byte, else "opcode 0xNN not defined".
pub fn op_name(op: u8, fork: Option<ot_core::Fork>, old_geth_names: bool) -> String {
    let known = ot_core::by_byte(op).filter(|o| o.fork != ot_core::Fork::Eof);
    match (known, fork) {
        (Some(o), Some(f)) if old_geth_names && !ot_core::fork::is_active(o, f) => format!("opcode {op:#04x} not defined"),
        // geth prints DIFFICULTY for 0x44 even after the merge (opCodeToString)
        (Some(o), _) => ot_core::fork::geth_name(o).to_string(),
        (None, _) => format!("opcode {op:#04x} not defined"),
    }
}

pub fn geth_error(revm: &str, op: u8, stack_len: usize, name: &str) -> String {
    let need = ot_core::by_byte(op).map(|o| o.inputs as usize).unwrap_or(0);
    match revm {
        "OutOfGas" | "MemoryOOG" | "MemoryLimitOOG" | "PrecompileOOG" | "InvalidOperandOOG" | "ReentrancySentryOOG" => "out of gas".into(),
        "StackUnderflow" => format!("stack underflow ({stack_len} <=> {need})"),
        "StackOverflow" if stack_len < need => format!("stack underflow ({stack_len} <=> {need})"),
        "StackOverflow" => format!("stack limit reached 1024 ({})", 1023),
        // geth ErrInvalidOpCode: "invalid opcode: " + OpCode.String()
        "OpcodeNotFound" | "NotActivated" => if name.ends_with("not defined") { format!("invalid opcode: opcode {op:#x} not defined") } else { format!("invalid opcode: {name}") },
        "InvalidFEOpcode" => "invalid opcode: INVALID".into(),
        "InvalidJump" => "invalid jump destination".into(),
        "StateChangeDuringStaticCall" | "CallNotAllowedInsideStatic" => "write protection".into(),
        "OutOfOffset" => "return data out of bounds".into(),
        "CallTooDeep" => "max call depth exceeded".into(),
        "OutOfFunds" => "insufficient balance for transfer".into(),
        "CreateCollision" => "contract address collision".into(),
        "CreateContractSizeLimit" => "max code size exceeded".into(),
        "CreateInitCodeSizeLimit" => "max initcode size exceeded".into(),
        "CreateContractStartingWithEF" => "invalid code: must not begin with 0xef".into(),
        other => other.to_string(),
    }
}

/// revm halt name of a struct-log error string produced by [`geth_error`] (for A1).
pub fn is_underflow(e: &str) -> bool { e.starts_with("stack underflow") }

/// A pre-state account.
#[derive(Debug, Clone, Default)]
pub struct Account { pub address: Address, pub balance: U256, pub nonce: u64, pub code: Vec<u8>, pub storage: Vec<(U256, U256)> }

/// Transaction to execute in a synthetic world.
#[derive(Debug, Clone)]
pub struct Tx { pub from: Address, pub to: Option<Address>, pub value: U256, pub input: Vec<u8>, pub gas: u64 }

/// Result of executing a transaction under the oracle.
pub struct Run {
    pub trace: Trace,
    pub meta: TxMeta,
    pub root: GtCall,
    pub stack_len_after: Vec<usize>,
    pub tx_success: bool,
    /// Pre-tx nonces (lower-case address -> nonce) for `ParseCtx::nonces`.
    pub nonces: std::collections::HashMap<String, u64>,
    pub fork: ot_core::Fork,
    pub block: BlockParams,
    /// Memory snapshots exceeded MEM_BUDGET: the trace is incomplete, skip checks.
    pub truncated: bool,
}

pub fn spec_from_name(s: &str) -> Option<SpecId> {
    Some(match s.to_ascii_lowercase().as_str() {
        "cancun" => SpecId::CANCUN,
        "prague" => SpecId::PRAGUE,
        "osaka" => SpecId::OSAKA,
        "amsterdam" => SpecId::AMSTERDAM,
        "shanghai" => SpecId::SHANGHAI,
        "london" => SpecId::LONDON,
        _ => return None,
    })
}

/// Block parameters (state-test `env`).
#[derive(Debug, Clone)]
pub struct BlockParams { pub number: u64, pub timestamp: u64, pub gas_limit: u64, pub coinbase: Address, pub prevrandao: Option<[u8; 32]>, pub old_geth_names: bool }
impl Default for BlockParams {
    fn default() -> Self { Self { number: 20_000_000, timestamp: 1_710_000_000, gas_limit: 1 << 40, coinbase: Address::ZERO, prevrandao: Some([0; 32]), old_geth_names: false } }
}

/// Execute `tx` on `world` under `spec` with the [`GethInspector`].
pub fn run(world: &[Account], tx: &Tx, spec: SpecId) -> Run { run_with(world, tx, spec, &BlockParams::default()) }

/// [`run`] with explicit block parameters.
pub fn run_with(world: &[Account], tx: &Tx, spec: SpecId, bp: &BlockParams) -> Run {
    let mut db = CacheDB::new(EmptyDB::default());
    for a in world {
        let code = Bytecode::new_raw(Bytes::from(a.code.clone()));
        let info = AccountInfo { balance: a.balance, nonce: a.nonce, code_hash: code.hash_slow(), code: Some(code), ..Default::default() };
        db.insert_account_info(a.address, info);
        for (k, v) in &a.storage { db.insert_account_storage(a.address, *k, *v).unwrap(); }
    }
    let mut block = BlockEnv::default();
    block.number = U256::from(bp.number);
    block.timestamp = U256::from(bp.timestamp);
    block.gas_limit = bp.gas_limit.max(tx.gas);
    block.beneficiary = bp.coinbase;
    block.prevrandao = bp.prevrandao.map(revm::primitives::B256::from);
    block.basefee = 0;
    let ctx = Context::mainnet()
        .with_db(db)
        .with_block(block)
        .modify_cfg_chained(|c: &mut CfgEnv| {
            c.set_spec_and_mainnet_gas_params(spec);
            c.disable_nonce_check = true;
            c.tx_gas_limit_cap = Some(u64::MAX);
        });
    let mut insp = GethInspector::new();
    insp.fork = Some(crate::forks::fork_of(spec));
    insp.old_geth_names = bp.old_geth_names;
    let mut evm = ctx.build_mainnet_with_inspector(insp);
    let txenv = TxEnv::builder()
        .caller(tx.from)
        .kind(match tx.to { Some(t) => TxKind::Call(t), None => TxKind::Create })
        .value(tx.value)
        .data(Bytes::from(tx.input.clone()))
        .gas_limit(tx.gas)
        .gas_price(0)
        .build_fill();
    let res = evm.inspect_one_tx(txenv);
    let insp = std::mem::take(&mut evm.inspector);
    #[allow(deprecated)]
    let (ok, ret, gas_used) = match &res {
        Ok(r) => (r.is_success(), r.output().map(|o| bytes_hex(o)).unwrap_or_else(|| "0x".into()), r.gas_used()),
        Err(_) => (false, "0x".into(), 0),
    };
    let root = insp.root.clone().unwrap_or_else(|| GtCall {
        kind: Kind::Call, caller: addr(tx.from), target: tx.to.map(addr), code_address: tx.to.map(addr),
        value: hx(tx.value), input: bytes_hex(&tx.input), output: "0x".into(), success: false, reverted: false,
        result: format!("{:?}", res.as_ref().err()), gas_limit: tx.gas, depth: 1, opened_at: None, first_step: None,
        last_step: None, is_precompile: false, accesses: vec![], logs: vec![], selfdestruct: None, children: vec![],
    });
    // revm says Success for an aborted creation tx (EIP-2681): the root frame is the truth
    let ok = ok && insp.root.as_ref().map_or(true, |r| r.success);
    let trace = Trace { gas: gas_used, failed: !ok, return_value: ret.trim_start_matches("0x").to_string(), struct_logs: insp.logs };
    let meta = TxMeta {
        hash: format!("0x{:064x}", fxhash(&trace)),
        from: addr(tx.from),
        to: match (tx.to, &root.target) { (Some(t), _) => Some(addr(t)), (None, _) => None },
        input: bytes_hex(&tx.input),
        value: hx(tx.value),
        gas: tx.gas,
        block_number: bp.number,
        status: Some(ok as u64),
    };
    let nonces = world.iter().map(|a| (addr(a.address), a.nonce)).collect();
    let truncated = insp.truncated;
    Run { trace, meta, root, stack_len_after: insp.stack_len_after, tx_success: ok, nonces, fork: crate::forks::fork_of(spec), block: bp.clone(), truncated }
}

fn fxhash(t: &Trace) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for l in &t.struct_logs { for b in l.op.bytes().chain(l.pc.to_le_bytes()) { h ^= b as u64; h = h.wrapping_mul(0x100000001b3) } }
    h
}

/// Strip what `prune_struct_log` style pruning would remove? (helper for A2): drop memory/storage.
pub fn strip_memory(t: &Trace) -> Trace {
    let mut t = t.clone();
    for l in &mut t.struct_logs { l.memory = None; l.storage = None }
    t
}
