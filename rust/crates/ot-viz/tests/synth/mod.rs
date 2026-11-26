//! Synthetic but self-consistent geth structLogs + Python-style TraceTree
//! for a realistic DeFi-like transaction (router -> token transferFrom,
//! pair swap via proxy DELEGATECALL, CREATE2, precompile + EOA value calls,
//! a caught REVERT, TLOAD/TSTORE reentrancy lock, LOG3 events).
//! Stack/memory/gas evolve per `ot_core` opcode arity so viewers can be
//! checked step by step.
#![allow(dead_code)]

use ot_core::{by_name, StructLog, Trace, TraceTree};
use serde_json::{json, Map, Value};

struct Frame {
    stack: Vec<String>,
    mem: Vec<String>,
    pc: u64,
    addr: String,
    node: Vec<usize>, // path in tree
}

pub struct Synth {
    pub logs: Vec<StructLog>,
    gas: u64,
    fr: Vec<Frame>,
    pub tree: TraceTree,
    ctr: u64,
}

fn h(v: u128) -> String {
    format!("{v:#x}")
}

impl Synth {
    fn node(&mut self) -> &mut TraceTree {
        let path = self.fr.last().unwrap().node.clone();
        let mut t = &mut self.tree;
        for i in path {
            t = &mut t.internal_calls[i];
        }
        t
    }
    fn top(&mut self) -> &mut Frame {
        self.fr.last_mut().unwrap()
    }
    fn depth(&self) -> u64 {
        self.fr.len() as u64
    }
    fn fresh(&mut self) -> String {
        self.ctr = self.ctr.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        h((self.ctr >> 20) as u128 & 0xffff_ffff_ffff)
    }

    /// Execute one op: log it, pop inputs, push `outs` (or synthetic values).
    pub fn op(&mut self, name: &str, outs: &[String], cost: u64) {
        let info = by_name(name).unwrap_or_else(|| panic!("{name}"));
        let d = self.depth();
        let f = self.fr.last().unwrap();
        self.logs.push(StructLog {
            pc: f.pc,
            op: name.into(),
            gas: self.gas,
            gas_cost: Some(cost),
            depth: d,
            stack: Some(f.stack.clone()),
            memory: Some(f.mem.clone()),
            ..Default::default()
        });
        self.gas -= cost.min(self.gas);
        let f = self.top();
        f.pc += 1 + info.immediate as u64;
        if info.is_dup() {
            let n = (info.byte - 0x7f) as usize;
            let v = f.stack[f.stack.len() - n].clone();
            f.stack.push(v);
            return;
        }
        if info.is_swap() {
            let n = (info.byte - 0x8f) as usize;
            let l = f.stack.len();
            f.stack.swap(l - 1, l - 1 - n);
            return;
        }
        for _ in 0..info.inputs {
            f.stack.pop();
        }
        for k in 0..info.outputs as usize {
            let v = outs.get(k).cloned().unwrap_or_else(|| self.fresh());
            self.top().stack.push(v);
        }
    }
    pub fn push(&mut self, v: u128) {
        let n = if v == 0 { 0 } else { (128 - v.leading_zeros() as usize).div_ceil(8) };
        let name = if n == 0 { "PUSH0".to_string() } else { format!("PUSH{n}") };
        self.op(&name, &[h(v)], if n == 0 { 2 } else { 3 });
    }
    fn push_s(&mut self, v: &str) {
        self.op("PUSH20", &[v.to_string()], 3);
    }
    pub fn mstore(&mut self, off: usize, word: &str) {
        self.op("PUSH32", &[format!("0x{}", word.trim_start_matches('0'))], 3);
        self.push(off as u128);
        let w = off / 32;
        let grow = w + 1 > self.top().mem.len();
        self.op("MSTORE", &[], if grow { 6 } else { 3 });
        let f = self.top();
        while f.mem.len() <= w {
            f.mem.push("0".repeat(64));
        }
        f.mem[w] = format!("{:0>64}", word);
    }
    fn arith(&mut self, n: usize) {
        for i in 0..n {
            self.push(i as u128 + 1);
            self.op("DUP1", &[], 3);
            self.op("ADD", &[], 3);
            self.push(0x1f);
            self.op("AND", &[], 3);
            self.op("POP", &[], 2);
        }
    }
    fn jump(&mut self) {
        self.push(0x40);
        self.op("JUMP", &[], 8);
        self.top().pc = 0x40;
        self.op("JUMPDEST", &[], 1);
    }
    fn sload(&mut self, slot: u128, val: u128) {
        self.sload_s(slot, &h(val))
    }
    fn sload_s(&mut self, slot: u128, val: &str) {
        self.push(slot);
        let (pc, ii) = (self.top().pc, self.logs.len() as u64);
        self.op("SLOAD", &[val.to_string()], 2100);
        self.list("sload/sstore", json!(["sload", h(slot), val, pc, ii]));
        self.op("POP", &[], 2);
    }
    fn sstore(&mut self, slot: u128, val: u128) {
        self.push(val);
        self.push(slot);
        let (pc, ii) = (self.top().pc, self.logs.len() as u64);
        self.op("SSTORE", &[], 2900);
        self.list("sload/sstore", json!(["sstore", h(slot), h(val), pc, ii]));
        self.list("sstore", json!([h(slot), h(val), pc]));
    }
    fn tload(&mut self, k: u128, v: u128) {
        self.push(k);
        self.op("TLOAD", &[h(v)], 100);
        self.op("POP", &[], 2);
    }
    fn tstore(&mut self, k: u128, v: u128) {
        self.push(v);
        self.push(k);
        self.op("TSTORE", &[], 100);
    }
    fn log3(&mut self, t0: &str, a: &str, b: &str, amount: u128) {
        self.mstore(0x80, &format!("{amount:x}"));
        self.push_s(b);
        self.push_s(a);
        self.op("PUSH32", &[t0.to_string()], 3);
        self.push(0x20);
        self.push(0x80);
        self.op("LOG3", &[], 1756);
    }
    fn list(&mut self, k: &str, v: Value) {
        let n = self.node();
        match n.info.get_mut(k) {
            Some(Value::Array(a)) => a.push(v),
            _ => {
                n.info.insert(k.into(), json!([v]));
            }
        }
    }

    /// CALL-family op that enters `addr` (or not, when `body` is None).
    pub fn call(
        &mut self,
        kind: &str,
        addr: &str,
        value: u128,
        calldata: &str,
        ret: &str,
        body: Option<&dyn Fn(&mut Synth) -> bool>,
    ) {
        // calldata to memory
        let words: Vec<String> = calldata.as_bytes().chunks(64).map(|c| format!("{:0<64}", std::str::from_utf8(c).unwrap())).collect();
        for (i, w) in words.iter().enumerate() {
            self.mstore(0x100 + i * 32, w);
        }
        let info = by_name(kind).unwrap();
        let fwd = self.gas * 63 / 64 - 5000;
        // push args (reverse order): retLen retOff argsLen argsOff [value] addr gas
        self.push((ret.len() / 2) as u128);
        self.push(0x200);
        self.push((calldata.len() / 2) as u128);
        self.push(0x100);
        if info.inputs == 7 {
            self.push(value);
        }
        self.push_s(addr);
        self.push(fwd as u128);
        let ii = self.logs.len();
        let sender = self.fr.last().unwrap().addr.clone();
        let mut m = Map::new();
        m.insert("type".into(), json!(kind.to_lowercase()));
        m.insert("structLogsStart".into(), json!(ii));
        m.insert("gas".into(), json!(h(fwd as u128)));
        m.insert("addr".into(), json!(addr));
        m.insert("msg.value".into(), json!(h(value)));
        m.insert("msg.sender".into(), json!(sender));
        m.insert("retOffset".into(), json!("0x200"));
        m.insert("retLength".into(), json!(h((ret.len() / 2) as u128)));
        if calldata.len() >= 8 {
            m.insert("Selector".into(), json!(format!("0x{}", &calldata[..8])));
        }
        m.insert("calldata".into(), json!(calldata));
        let g0 = self.gas;
        let base = if value > 0 { 9000 } else { 0 } + 2600;
        let mut ok = true;
        let parent_path = self.fr.last().unwrap().node.clone();
        let idx = self.node().internal_calls.len();
        self.node().internal_calls.push(TraceTree::new(m));
        if let Some(b) = body {
            self.op(kind, &[], base + fwd);
            let save_gas = self.gas;
            self.gas = fwd;
            let mut p = parent_path.clone();
            p.push(idx);
            self.fr.push(Frame { stack: vec![], mem: vec![], pc: 0, addr: addr.into(), node: p });
            self.mstore(0x40, "80");
            ok = b(self);
            // return data
            if !ret.is_empty() {
                self.mstore(0, ret);
            }
            self.push((ret.len() / 2) as u128);
            self.push(0);
            let end = self.logs.len();
            let gas_end = self.gas;
            self.op(if ok { "RETURN" } else { "REVERT" }, &[], 0);
            let n = self.node();
            n.info.insert("structLogsEnd".into(), json!(end));
            n.info.insert("gasEnd".into(), json!(gas_end));
            if !ret.is_empty() {
                n.info.insert("Raw returnvalue".into(), json!(ret));
            }
            let used = fwd - self.gas;
            self.fr.pop();
            self.gas = save_gas + (fwd - used);
            let _ = g0;
            let f = self.top();
            f.stack.push(if ok { "0x1".into() } else { "0x0".into() });
            if !ret.is_empty() {
                let w = 0x200 / 32;
                while f.mem.len() <= w {
                    f.mem.push("0".repeat(64));
                }
                f.mem[w] = format!("{:0>64}", ret);
            }
        } else {
            // precompile / EOA: no depth change
            self.op(kind, &[h(1)], base + 100);
            let ii = self.logs.len() - 1;
            let n = self.node().internal_calls.last_mut().unwrap();
            n.info.insert("structLogsEnd".into(), json!(ii));
            n.info.insert("name".into(), json!("fallback"));
        }
        let _ = ok;
        self.op("ISZERO", &[], 3);
        self.op("POP", &[], 2);
    }

    pub fn create2(&mut self, addr: &str, body: &dyn Fn(&mut Synth)) {
        self.mstore(0x100, "6080604052");
        self.push(0x5a17);
        self.push(5);
        self.push(0x100);
        self.push(0);
        let ii = self.logs.len();
        let sender = self.fr.last().unwrap().addr.clone();
        let mut m = Map::new();
        m.insert("type".into(), json!("create2"));
        m.insert("structLogsStart".into(), json!(ii));
        m.insert("addr".into(), json!(addr));
        m.insert("msg.value".into(), json!("0x0"));
        m.insert("msg.sender".into(), json!(sender));
        let mut p = self.fr.last().unwrap().node.clone();
        p.push(self.node().internal_calls.len());
        self.node().internal_calls.push(TraceTree::new(m));
        let fwd = self.gas * 63 / 64;
        self.op("CREATE2", &[], 32000 + fwd);
        let save = self.gas;
        self.gas = fwd;
        self.fr.push(Frame { stack: vec![], mem: vec![], pc: 0, addr: addr.into(), node: p });
        body(self);
        self.mstore(0, "6080604052348015600f57600080fd5b50");
        self.push(0x20);
        self.push(0);
        let end = self.logs.len();
        self.op("RETURN", &[], 6400);
        self.node().info.insert("structLogsEnd".into(), json!(end));
        let left = self.gas;
        self.fr.pop();
        self.gas = save + left;
        self.top().stack.push(addr.into());
        self.op("POP", &[], 2);
    }
}

pub const EOA: &str = "0x00000000000000000000000000000000000beef1";
pub const ROUTER: &str = "0x7a250d5630b4cf539739df2c5dacb4c659f2488d";
pub const TOKEN_A: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
pub const TOKEN_B: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";
pub const PAIR: &str = "0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc";
pub const IMPL: &str = "0x1111111254eeb25477b68fb85ed929f73a960582";
pub const HOOK: &str = "0x00000000000000000000000000000000deadbeef";
pub const NEW: &str = "0x3333333333333333333333333333333333333333";
const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// Build the sample tx. `loops` repeats a 6-op arithmetic block in the
/// router (scales the trace: ~36*loops extra steps).
pub fn sample(loops: usize) -> (TraceTree, Trace) {
    let mut s = Synth {
        logs: vec![],
        gas: 500_000,
        fr: vec![],
        tree: TraceTree::new({
            let mut m = Map::new();
            m.insert("meta".into(), json!(true));
            m.insert("txHash".into(), json!("0x5e1f6d2b3c4a59687f8e9d0c1b2a3948576f6e5d4c3b2a1908f7e6d5c4b3a291"));
            m.insert("status".into(), json!(1));
            m.insert("origin".into(), json!(EOA));
            m
        }),
        ctr: 7,
    };
    let cd = "38ed173900000000000000000000000000000000000000000000000000000000000f4240";
    let mut m = Map::new();
    m.insert("type".into(), json!("firstCall"));
    m.insert("structLogsStart".into(), json!(-1));
    m.insert("addr".into(), json!(ROUTER));
    m.insert("msg.value".into(), json!("0x0"));
    m.insert("msg.sender".into(), json!(EOA));
    m.insert("Selector".into(), json!("0x38ed1739"));
    m.insert("Raw calldata".into(), json!(cd));
    s.tree.internal_calls.push(TraceTree::new(m));
    s.fr.push(Frame { stack: vec![], mem: vec![], pc: 0, addr: ROUTER.into(), node: vec![0] });
    s.mstore(0x40, "80");
    s.tload(0, 0);
    s.tstore(0, 1);
    s.jump();
    s.arith(loops);
    s.call("STATICCALL", PAIR, 0, "0902f1ac", &format!("{:0>64}{:0>64}", "56bc75e2d63100000", "1bc16d674ec80000"), Some(&|s: &mut Synth| {
        s.sload(8, 0x6400_0000_0000_0000_0000_0001);
        s.arith(3);
        true
    }));
    let tf = format!("23b872dd{:0>64}{:0>64}{:0>64}", &EOA[2..], &PAIR[2..], "f4240");
    s.call("CALL", TOKEN_A, 0, &tf, &format!("{:0>64}", "1"), Some(&|s: &mut Synth| {
        s.jump();
        s.sload(0x9a, 0x2dc6c0);
        s.sstore(0x9a, 0x1e8480);
        s.sload(0x9b, 0);
        s.sstore(0x9b, 0xf4240);
        s.log3(TRANSFER, EOA, PAIR, 0xf4240);
        true
    }));
    let sw = format!("022c0d9f{:0>64}{:0>64}", "0", "de0b6b3a7640000");
    s.call("CALL", PAIR, 0, &sw, "", Some(&|s: &mut Synth| {
        s.sload_s(0, IMPL);
        s.call("DELEGATECALL", IMPL, 0, &format!("022c0d9f{:0>64}", "de0b6b3a7640000"), "", Some(&|s: &mut Synth| {
            s.tload(1, 0);
            s.arith(4);
            s.call("CALL", TOKEN_B, 0, &format!("a9059cbb{:0>64}{:0>64}", &ROUTER[2..], "de0b6b3a7640000"), &format!("{:0>64}", "1"), Some(&|s: &mut Synth| {
                s.sload(0x3, 0x4563918244f40000);
                s.sstore(0x3, 0x3782dace9d900000);
                s.log3(TRANSFER, PAIR, ROUTER, 0xde0b6b3a7640000);
                true
            }));
            s.call("STATICCALL", "0x0000000000000000000000000000000000000001", 0, &format!("{:0>64}", "ab"), "", None);
            s.sstore(8, 0x6400_0000_0000_0000_0000_0002);
            true
        }));
        true
    }));
    s.call("CALL", HOOK, 0, "f2fde38b", "", Some(&|s: &mut Synth| {
        s.arith(2);
        s.sload(1, 0);
        false
    }));
    s.create2(NEW, &|s: &mut Synth| {
        s.arith(2);
        s.sstore(0, 1);
    });
    s.call("CALL", EOA, 0x2386f26fc10000, "", "", None);
    s.tstore(0, 0);
    s.push(0x20);
    s.push(0);
    let end = s.logs.len();
    s.op("RETURN", &[], 0);
    let first = &mut s.tree.internal_calls[0];
    first.info.insert("structLogsEnd".into(), json!(end));
    first.info.insert("Raw returnvalue".into(), json!(format!("{:0>64}", "de0b6b3a7640000")));
    let used = 500_000 - s.gas + 21000;
    (s.tree, Trace { gas: used, failed: false, return_value: String::new(), struct_logs: s.logs })
}
