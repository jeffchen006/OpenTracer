//! Port of `utilsPackage/compressor.py`.
//!
//! Python's "compressed JSON" files are really `gzip(pickle.dumps(obj, HIGHEST_PROTOCOL))`.
//! This module has a small pickle codec for the JSON subset of Python objects
//! (dict / list / tuple / str / int / float / bool / None / bytes), so Rust and
//! Python can read each other's cache files.
//!
//! * Read: protocols 0-5 (the opcodes Python emits for JSON-like data, with memo).
//! * Write: protocol 4; dict keys are memoized (as Python's json-decoded keys are).
//!   Python reads the result with `pickle.load`. The bytes are not identical to
//!   Python's output (Python memoizes by object identity, which Rust cannot see).

use anyhow::{anyhow, bail, Context, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde_json::{Map, Number, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

// ---------------------------------------------------------------- decoding

enum Node {
    Scalar(Value),
    List(Vec<usize>),
    Dict(Vec<(usize, usize)>),
    /// `GLOBAL` / `STACK_GLOBAL`: "module.name".
    Class(String),
    /// Instance from `NEWOBJ` / `REDUCE`: class, constructor args, `BUILD` state, dict items.
    Obj { class: String, args: Vec<usize>, state: Option<usize>, items: Vec<(usize, usize)> },
}

enum Slot {
    Mark,
    N(usize),
}

struct Decoder<'a> {
    b: &'a [u8],
    i: usize,
    nodes: Vec<Node>,
    stack: Vec<Slot>,
    memo: HashMap<u64, usize>,
}

impl<'a> Decoder<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.i + n > self.b.len() {
            bail!("pickle: unexpected end of data at {}", self.i)
        }
        let s = &self.b[self.i..self.i + n];
        self.i += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> { Ok(self.take(1)?[0]) }
    fn le(&mut self, n: usize) -> Result<u64> {
        let s = self.take(n)?;
        let mut v = 0u64;
        for (k, &x) in s.iter().enumerate() { v |= (x as u64) << (8 * k) }
        Ok(v)
    }
    fn line(&mut self) -> Result<&'a str> {
        let start = self.i;
        while self.i < self.b.len() && self.b[self.i] != b'\n' { self.i += 1 }
        if self.i >= self.b.len() { bail!("pickle: unterminated line") }
        let s = std::str::from_utf8(&self.b[start..self.i])?;
        self.i += 1;
        Ok(s)
    }
    fn push(&mut self, n: Node) {
        self.nodes.push(n);
        self.stack.push(Slot::N(self.nodes.len() - 1));
    }
    fn push_v(&mut self, v: Value) { self.push(Node::Scalar(v)) }
    fn pop(&mut self) -> Result<usize> {
        match self.stack.pop() {
            Some(Slot::N(n)) => Ok(n),
            Some(Slot::Mark) => bail!("pickle: unexpected MARK"),
            None => bail!("pickle: stack underflow"),
        }
    }
    fn top(&self) -> Result<usize> {
        match self.stack.last() {
            Some(Slot::N(n)) => Ok(*n),
            _ => bail!("pickle: no object on stack"),
        }
    }
    fn pop_mark(&mut self) -> Result<Vec<usize>> {
        let mut out = vec![];
        loop {
            match self.stack.pop() {
                Some(Slot::N(n)) => out.push(n),
                Some(Slot::Mark) => break,
                None => bail!("pickle: MARK not found"),
            }
        }
        out.reverse();
        Ok(out)
    }
    fn append(&mut self, target: usize, items: Vec<usize>) -> Result<()> {
        match &mut self.nodes[target] {
            Node::List(l) => { l.extend(items); Ok(()) }
            // e.g. a list subclass rebuilt by REDUCE: keep the items as args
            Node::Obj { args, .. } => { args.extend(items); Ok(()) }
            _ => bail!("pickle: APPEND to non-list"),
        }
    }
    fn setitems(&mut self, target: usize, items: Vec<usize>) -> Result<()> {
        if items.len() % 2 != 0 { bail!("pickle: odd SETITEMS") }
        match &mut self.nodes[target] {
            Node::Dict(d) | Node::Obj { items: d, .. } => {
                for kv in items.chunks(2) {
                    // Python dict semantics: a repeated key overwrites in place.
                    d.push((kv[0], kv[1]));
                }
                Ok(())
            }
            _ => bail!("pickle: SETITEM on non-dict"),
        }
    }
    fn memo_put(&mut self, idx: u64) -> Result<()> {
        let t = self.top()?;
        self.memo.insert(idx, t);
        Ok(())
    }
    fn memo_get(&mut self, idx: u64) -> Result<()> {
        let n = *self.memo.get(&idx).ok_or_else(|| anyhow!("pickle: memo {idx} missing"))?;
        self.stack.push(Slot::N(n));
        Ok(())
    }
    fn class_name(&self, n: usize) -> Result<String> {
        match &self.nodes[n] {
            Node::Class(c) => Ok(c.clone()),
            Node::Scalar(Value::String(s)) => Ok(s.clone()),
            _ => bail!("pickle: callable is not a class"),
        }
    }
    fn args_of(&self, n: usize) -> Vec<usize> {
        match &self.nodes[n] { Node::List(l) => l.clone(), _ => vec![n] }
    }
    fn new_obj(&mut self, cls: usize, args: usize) -> Result<()> {
        let class = self.class_name(cls)?;
        let args = self.args_of(args);
        self.push(Node::Obj { class, args, state: None, items: vec![] });
        Ok(())
    }
    fn string(&mut self, n: usize) -> Result<()> {
        let s = std::str::from_utf8(self.take(n)?)?.to_string();
        self.push_v(Value::String(s));
        Ok(())
    }
    fn bytes(&mut self, n: usize) -> Result<()> {
        let s = self.take(n)?;
        let h: String = s.iter().map(|b| format!("{b:02x}")).collect();
        self.push_v(Value::String(format!("0x{h}")));
        Ok(())
    }

    fn run(&mut self) -> Result<usize> {
        loop {
            let op = self.u8()?;
            match op {
                0x80 => { self.u8()?; }                        // PROTO
                0x95 => { self.le(8)?; }                       // FRAME
                b'.' => return self.pop(),                     // STOP
                b'(' => self.stack.push(Slot::Mark),
                b'}' => self.push(Node::Dict(vec![])),
                b']' => self.push(Node::List(vec![])),
                b')' => self.push(Node::List(vec![])),         // EMPTY_TUPLE
                0x8f => self.push(Node::List(vec![])),         // EMPTY_SET
                b'd' => { let it = self.pop_mark()?; self.push(Node::Dict(vec![])); let t = self.top()?; self.setitems(t, it)?; }
                b'l' => { let it = self.pop_mark()?; self.push(Node::List(it)); }
                b't' => { let it = self.pop_mark()?; self.push(Node::List(it)); }
                0x91 => { let it = self.pop_mark()?; self.push(Node::List(it)); } // FROZENSET
                0x85 => { let a = self.pop()?; self.push(Node::List(vec![a])); }
                0x86 => { let b = self.pop()?; let a = self.pop()?; self.push(Node::List(vec![a, b])); }
                0x87 => { let c = self.pop()?; let b = self.pop()?; let a = self.pop()?; self.push(Node::List(vec![a, b, c])); }
                b'a' => { let v = self.pop()?; let t = self.top()?; self.append(t, vec![v])?; }
                b'e' | 0x90 => { let it = self.pop_mark()?; let t = self.top()?; self.append(t, it)?; }
                b's' => { let v = self.pop()?; let k = self.pop()?; let t = self.top()?; self.setitems(t, vec![k, v])?; }
                b'u' => { let it = self.pop_mark()?; let t = self.top()?; self.setitems(t, it)?; }
                b'N' => self.push_v(Value::Null),
                0x88 => self.push_v(Value::Bool(true)),
                0x89 => self.push_v(Value::Bool(false)),
                b'K' => { let v = self.le(1)?; self.push_v(v.into()); }
                b'M' => { let v = self.le(2)?; self.push_v(v.into()); }
                b'J' => { let v = self.le(4)? as u32 as i32; self.push_v((v as i64).into()); }
                0x8a => { let n = self.le(1)? as usize; let s = self.take(n)?; self.push_v(long_to_value(s)); }
                0x8b => { let n = self.le(4)? as usize; let s = self.take(n)?; self.push_v(long_to_value(s)); }
                b'G' => {
                    let s = self.take(8)?;
                    let f = f64::from_be_bytes(s.try_into().unwrap());
                    self.push_v(Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null));
                }
                0x8c => { let n = self.le(1)? as usize; self.string(n)?; }
                b'X' => { let n = self.le(4)? as usize; self.string(n)?; }
                0x8d => { let n = self.le(8)? as usize; self.string(n)?; }
                b'C' => { let n = self.le(1)? as usize; self.bytes(n)?; }
                b'B' => { let n = self.le(4)? as usize; self.bytes(n)?; }
                0x8e | 0x96 => { let n = self.le(8)? as usize; self.bytes(n)?; } // BINBYTES8 / BYTEARRAY8
                0x94 => { let n = self.memo.len() as u64; self.memo_put(n)?; }
                b'q' => { let n = self.le(1)?; self.memo_put(n)?; }
                b'r' => { let n = self.le(4)?; self.memo_put(n)?; }
                b'p' => { let n: u64 = self.line()?.trim().parse()?; self.memo_put(n)?; }
                b'h' => { let n = self.le(1)?; self.memo_get(n)?; }
                b'j' => { let n = self.le(4)?; self.memo_get(n)?; }
                b'g' => { let n: u64 = self.line()?.trim().parse()?; self.memo_get(n)?; }
                b'0' => { self.pop()?; }                         // POP
                b'2' => { let t = self.top()?; self.stack.push(Slot::N(t)); } // DUP
                b'1' => { self.pop_mark()?; }                    // POP_MARK
                b'I' => {
                    let l = self.line()?.trim();
                    let v = match l { "00" => Value::Bool(false), "01" => Value::Bool(true), _ => int_text(l)? };
                    self.push_v(v);
                }
                b'L' => { let l = self.line()?.trim().trim_end_matches('L').to_string(); let v = int_text(&l)?; self.push_v(v); }
                b'F' => { let f: f64 = self.line()?.trim().parse()?; self.push_v(Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null)); }
                b'V' => { let s = self.line()?.to_string(); self.push_v(Value::String(s)); }
                b'c' => {                                              // GLOBAL "module\nname\n"
                    let m = self.line()?.to_string();
                    let n = self.line()?.to_string();
                    self.push(Node::Class(format!("{m}.{n}")));
                }
                0x93 => {                                              // STACK_GLOBAL
                    let n = self.pop()?; let m = self.pop()?;
                    let (m, n) = (self.class_name(m)?, self.class_name(n)?);
                    self.push(Node::Class(format!("{m}.{n}")));
                }
                0x81 | b'R' => { let a = self.pop()?; let c = self.pop()?; self.new_obj(c, a)?; } // NEWOBJ / REDUCE
                0x92 => { let _kw = self.pop()?; let a = self.pop()?; let c = self.pop()?; self.new_obj(c, a)?; } // NEWOBJ_EX
                b'b' => {                                              // BUILD
                    let st = self.pop()?; let t = self.top()?;
                    match &mut self.nodes[t] {
                        Node::Obj { state, .. } => *state = Some(st),
                        _ => bail!("pickle: BUILD on non-object"),
                    }
                }
                _ => bail!("pickle: unsupported opcode 0x{op:02x} at {} (only JSON-like data is supported)", self.i - 1),
            }
        }
    }

    fn build(&self, n: usize, depth: usize) -> Result<Value> {
        if depth > 10_000 { bail!("pickle: nesting too deep (cycle?)") }
        Ok(match &self.nodes[n] {
            Node::Scalar(v) => v.clone(),
            Node::List(l) => Value::Array(l.iter().map(|&c| self.build(c, depth + 1)).collect::<Result<_>>()?),
            Node::Dict(d) => {
                let mut m = Map::new();
                for &(k, v) in d {
                    let key = match self.build(k, depth + 1)? {
                        Value::String(s) => s,
                        Value::Null => "None".into(),
                        Value::Bool(b) => if b { "True".into() } else { "False".into() },
                        other => other.to_string(),
                    };
                    m.insert(key, self.build(v, depth + 1)?);
                }
                Value::Object(m)
            }
            Node::Class(c) => Value::String(c.clone()),
            Node::Obj { class, args, state, items } => {
                // set/frozenset/list/tuple/bytes rebuilt by REDUCE: their argument.
                let builtin = class.trim_start_matches("builtins.").trim_start_matches("__builtin__.");
                if matches!(builtin, "set" | "frozenset" | "list" | "tuple") && items.is_empty() && state.is_none() {
                    return Ok(match args.first() { Some(&a) => self.build(a, depth + 1)?, None => Value::Array(vec![]) });
                }
                // Instances read as their attribute dict (`__dict__` from BUILD) plus dict items.
                let mut m = Map::new();
                if let Some(st) = state {
                    let sv = self.build(*st, depth + 1)?;
                    // (dict_state, slots_state) tuple form
                    let sv = match sv { Value::Array(mut a) if a.len() == 2 && a[0].is_object() => a.swap_remove(0), v => v };
                    match sv { Value::Object(o) => m.extend(o), Value::Null => {}, other => { m.insert("__state__".into(), other); } }
                }
                for &(k, v) in items {
                    let key = match self.build(k, depth + 1)? { Value::String(s) => s, other => other.to_string() };
                    m.insert(key, self.build(v, depth + 1)?);
                }
                Value::Object(m)
            }
        })
    }
}

fn int_text(l: &str) -> Result<Value> {
    if let Ok(v) = l.parse::<i64>() { return Ok(v.into()) }
    if let Ok(v) = l.parse::<u64>() { return Ok(v.into()) }
    Ok(Value::String(l.to_string()))
}

/// Little-endian two's complement → JSON number; > 64 bits: exact number with
/// `arbitrary_precision`, else a "0x.." / "-0x.." string.
fn long_to_value(s: &[u8]) -> Value {
    if s.is_empty() { return 0.into() }
    let neg = s[s.len() - 1] & 0x80 != 0;
    let mut mag: Vec<u8> = s.to_vec();
    if neg {
        // two's complement negate
        let mut carry = 1u16;
        for b in mag.iter_mut() {
            let x = (!*b) as u16 + carry;
            *b = x as u8;
            carry = x >> 8;
        }
    }
    while mag.len() > 1 && *mag.last().unwrap() == 0 { mag.pop(); }
    if mag.len() <= 8 {
        let mut v = 0u64;
        for (k, &x) in mag.iter().enumerate() { v |= (x as u64) << (8 * k) }
        if !neg { return v.into() }
        if v <= i64::MAX as u64 + 1 { return (-(v as i128) as i64).into() }
    }
    // Exact JSON number when serde_json has `arbitrary_precision` (Python ints are unbounded).
    let dec = format!("{}{}", if neg { "-" } else { "" }, le_to_decimal(&mag));
    if let Ok(Value::Number(n)) = serde_json::from_str::<Value>(&dec) {
        if n.to_string() == dec { return Value::Number(n) }
    }
    let h: String = mag.iter().rev().map(|b| format!("{b:02x}")).collect();
    let h = h.trim_start_matches('0');
    Value::String(format!("{}0x{}", if neg { "-" } else { "" }, if h.is_empty() { "0" } else { h }))
}

fn le_to_decimal(mag: &[u8]) -> String {
    let mut digits: Vec<u8> = vec![0]; // little-endian base 10
    for &byte in mag.iter().rev() {
        let mut carry = byte as u32;
        for d in digits.iter_mut() { let v = *d as u32 * 256 + carry; *d = (v % 10) as u8; carry = v / 10; }
        while carry > 0 { digits.push((carry % 10) as u8); carry /= 10; }
    }
    while digits.len() > 1 && *digits.last().unwrap() == 0 { digits.pop(); }
    digits.iter().rev().map(|d| (b'0' + d) as char).collect()
}

/// Decode a pickle byte string into JSON.
pub fn pickle_loads(b: &[u8]) -> Result<Value> {
    let mut d = Decoder { b, i: 0, nodes: vec![], stack: vec![], memo: HashMap::new() };
    let root = d.run()?;
    d.build(root, 0)
}

// ---------------------------------------------------------------- encoding

struct Encoder {
    out: Vec<u8>,
    key_memo: HashMap<String, u32>,
    memo_len: u32,
}

impl Encoder {
    fn memoize(&mut self) { self.out.push(0x94); self.memo_len += 1; }
    fn str(&mut self, s: &str) {
        let b = s.as_bytes();
        if b.len() < 256 {
            self.out.push(0x8c);
            self.out.push(b.len() as u8);
        } else if b.len() <= u32::MAX as usize {
            self.out.push(b'X');
            self.out.extend((b.len() as u32).to_le_bytes());
        } else {
            self.out.push(0x8d);
            self.out.extend((b.len() as u64).to_le_bytes());
        }
        self.out.extend(b);
    }
    fn key(&mut self, s: &str) {
        if let Some(&i) = self.key_memo.get(s) {
            if i < 256 { self.out.push(b'h'); self.out.push(i as u8) } else { self.out.push(b'j'); self.out.extend(i.to_le_bytes()) }
        } else {
            self.str(s);
            self.key_memo.insert(s.to_string(), self.memo_len);
            self.memoize();
        }
    }
    fn int(&mut self, v: i128) {
        if (0..=0xff).contains(&v) {
            self.out.push(b'K'); self.out.push(v as u8);
        } else if (0..=0xffff).contains(&v) {
            self.out.push(b'M'); self.out.extend((v as u16).to_le_bytes());
        } else if (i32::MIN as i128..=i32::MAX as i128).contains(&v) {
            self.out.push(b'J'); self.out.extend((v as i32).to_le_bytes());
        } else {
            let mut b = v.to_le_bytes().to_vec();
            // minimal two's complement
            while b.len() > 1 {
                let last = b[b.len() - 1];
                let prev = b[b.len() - 2];
                if (last == 0 && prev & 0x80 == 0) || (last == 0xff && prev & 0x80 != 0) { b.pop(); } else { break }
            }
            self.out.push(0x8a); self.out.push(b.len() as u8); self.out.extend(b);
        }
    }
    fn long(&mut self, b: Vec<u8>) {
        if b.len() < 256 { self.out.push(0x8a); self.out.push(b.len() as u8) } else { self.out.push(0x8b); self.out.extend((b.len() as u32).to_le_bytes()) }
        self.out.extend(b);
    }
    fn value(&mut self, v: &Value) {
        match v {
            Value::Null => self.out.push(b'N'),
            Value::Bool(true) => self.out.push(0x88),
            Value::Bool(false) => self.out.push(0x89),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() { self.int(i as i128) }
                else if let Some(u) = n.as_u64() { self.int(u as i128) }
                else if let Some(b) = big_int_le(&n.to_string()) { self.long(b) }
                else { self.out.push(b'G'); self.out.extend(n.as_f64().unwrap_or(0.0).to_be_bytes()) }
            }
            Value::String(s) => { self.str(s); self.memoize(); }
            Value::Array(a) => {
                self.out.push(b']'); self.memoize();
                for chunk in a.chunks(1000) {
                    if chunk.len() == 1 { self.value(&chunk[0]); self.out.push(b'a'); continue }
                    self.out.push(b'(');
                    for x in chunk { self.value(x) }
                    self.out.push(b'e');
                }
            }
            Value::Object(m) => {
                self.out.push(b'}'); self.memoize();
                let items: Vec<_> = m.iter().collect();
                for chunk in items.chunks(1000) {
                    if chunk.len() == 1 { self.key(chunk[0].0); self.value(chunk[0].1); self.out.push(b's'); continue }
                    self.out.push(b'(');
                    for (k, x) in chunk { self.key(k); self.value(x) }
                    self.out.push(b'u');
                }
            }
        }
    }
}

/// Decimal integer text (serde_json `arbitrary_precision` numbers) -> minimal
/// little-endian two's complement bytes, as Python `encode_long`. `None` if not an integer.
fn big_int_le(s: &str) -> Option<Vec<u8>> {
    let (neg, d) = match s.strip_prefix('-') { Some(r) => (true, r), None => (false, s) };
    if d.is_empty() || !d.bytes().all(|c| c.is_ascii_digit()) { return None }
    // magnitude, little endian base 256
    let mut mag: Vec<u8> = vec![0];
    for c in d.bytes() {
        let mut carry = (c - b'0') as u32;
        for x in mag.iter_mut() { let v = *x as u32 * 10 + carry; *x = v as u8; carry = v >> 8; }
        while carry > 0 { mag.push(carry as u8); carry >>= 8; }
    }
    if neg {
        let mut carry = 1u16;
        for x in mag.iter_mut() { let v = (!*x) as u16 + carry; *x = v as u8; carry = v >> 8; }
        if mag.last().map_or(false, |&l| l & 0x80 == 0) { mag.push(0xff) }
    } else if mag.last().map_or(false, |&l| l & 0x80 != 0) {
        mag.push(0);
    }
    while mag.len() > 1 {
        let (l, p) = (mag[mag.len() - 1], mag[mag.len() - 2]);
        if (l == 0 && p & 0x80 == 0) || (l == 0xff && p & 0x80 != 0) { mag.pop(); } else { break }
    }
    Some(mag)
}

/// A Python value to pickle: JSON plus tuples, non-string dict keys and class instances.
#[derive(Debug, Clone, PartialEq)]
pub enum Py {
    /// Plain JSON (dict / list / str / int / float / bool / None).
    Json(Value),
    List(Vec<Py>),
    Tuple(Vec<Py>),
    /// Dict with string keys, in order.
    Dict(Vec<(String, Py)>),
    /// Instance of `module.name` built with `NEWOBJ` (no `__init__` call) and `BUILD` (`__dict__`).
    Obj { module: String, name: String, state: Vec<(String, Py)> },
}

impl Encoder {
    fn py(&mut self, p: &Py) {
        match p {
            Py::Json(v) => self.value(v),
            Py::List(l) => {
                self.out.push(b']'); self.memoize();
                if !l.is_empty() {
                    self.out.push(b'(');
                    for x in l { self.py(x) }
                    self.out.push(b'e');
                }
            }
            Py::Tuple(t) => {
                if t.is_empty() { self.out.push(b')'); return }
                self.out.push(b'(');
                for x in t { self.py(x) }
                self.out.push(b't'); self.memoize();
            }
            Py::Dict(d) => {
                self.out.push(b'}'); self.memoize();
                if !d.is_empty() {
                    self.out.push(b'(');
                    for (k, v) in d { self.key(k); self.py(v) }
                    self.out.push(b'u');
                }
            }
            Py::Obj { module, name, state } => {
                // GLOBAL, EMPTY_TUPLE, NEWOBJ: cls.__new__(cls); then BUILD with the __dict__ state.
                self.out.push(b'c');
                self.out.extend(module.as_bytes()); self.out.push(b'\n');
                self.out.extend(name.as_bytes()); self.out.push(b'\n');
                self.memoize();
                self.out.push(b')');
                self.out.push(0x81); self.memoize();
                self.py(&Py::Dict(state.clone()));
                self.out.push(b'b');
            }
        }
    }
}

/// Encode a [`Py`] value (protocol 4 opcodes; class instances via GLOBAL + NEWOBJ + BUILD,
/// which Python's `pickle.load` turns into real objects of that class).
pub fn pickle_dumps_py(p: &Py) -> Vec<u8> {
    let mut e = Encoder { out: vec![0x80, 4], key_memo: HashMap::new(), memo_len: 0 };
    e.py(p);
    e.out.push(b'.');
    e.out
}

/// Plain pickle file of a [`Py`] value (Python `pickle.dump(obj, f)`).
pub fn write_pickle_py(path: impl AsRef<Path>, data: &Py) -> Result<()> {
    let path = path.as_ref();
    if let Some(p) = path.parent() { if !p.as_os_str().is_empty() { std::fs::create_dir_all(p)?; } }
    std::fs::write(path, pickle_dumps_py(data))?;
    Ok(())
}

/// Encode JSON as a protocol-4 pickle (Python `pickle.loads` gives back dict/list/str/int/...).
pub fn pickle_dumps(v: &Value) -> Vec<u8> {
    let mut e = Encoder { out: vec![0x80, 4], key_memo: HashMap::new(), memo_len: 0 };
    e.value(v);
    e.out.push(b'.');
    e.out
}

// ---------------------------------------------------------------- file API

/// Python `readCompressedJson(filePath)`: gzip + pickle.
pub fn read_compressed_json(path: impl AsRef<Path>) -> Result<Value> {
    let path = path.as_ref();
    let f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut buf = vec![];
    GzDecoder::new(f).read_to_end(&mut buf).with_context(|| format!("gunzip {}", path.display()))?;
    pickle_loads(&buf).with_context(|| format!("unpickle {}", path.display()))
}

/// Python `writeCompressedJson(filePath, data)`: gzip + pickle. Creates parent dirs.
pub fn write_compressed_json(path: impl AsRef<Path>, data: &Value) -> Result<()> {
    let path = path.as_ref();
    if let Some(p) = path.parent() { if !p.as_os_str().is_empty() { std::fs::create_dir_all(p)?; } }
    let f = std::fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    let mut g = GzEncoder::new(f, Compression::new(9)); // Python gzip.open default level 9
    g.write_all(&pickle_dumps(data))?;
    g.finish()?;
    Ok(())
}

/// Plain (non-gzip) pickle file read — Python `pickle.load(open(path,'rb'))`.
pub fn read_pickle(path: impl AsRef<Path>) -> Result<Value> {
    pickle_loads(&std::fs::read(path.as_ref())?)
}

/// Plain pickle file write — Python `pickle.dump(obj, f)`.
pub fn write_pickle(path: impl AsRef<Path>, data: &Value) -> Result<()> {
    let path = path.as_ref();
    if let Some(p) = path.parent() { if !p.as_os_str().is_empty() { std::fs::create_dir_all(p)?; } }
    std::fs::write(path, pickle_dumps(data))?;
    Ok(())
}

/// Python `readList(path)`: all pickles concatenated in the file; empty Vec when missing.
pub fn read_list(path: impl AsRef<Path>) -> Result<Vec<Value>> {
    let path = path.as_ref();
    if !path.exists() { return Ok(vec![]) }
    let b = std::fs::read(path)?;
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let mut d = Decoder { b: &b[i..], i: 0, nodes: vec![], stack: vec![], memo: HashMap::new() };
        let r = d.run()?;
        out.push(d.build(r, 0)?);
        i += d.i;
    }
    Ok(out)
}

/// Python `writeList(path, txList)`.
pub fn write_list(path: impl AsRef<Path>, list: &Value) -> Result<()> { write_pickle(path, list) }

/// Python `writeListTxt(path, txList)`.
pub fn write_list_txt(path: impl AsRef<Path>, list: &[String]) -> Result<()> {
    let mut s = String::new();
    for t in list { s.push_str(t); s.push('\n'); }
    std::fs::write(path, s)?;
    Ok(())
}

/// Python `readListTxt(path)`.
pub fn read_list_txt(path: impl AsRef<Path>) -> Result<Vec<String>> {
    Ok(std::fs::read_to_string(path)?.lines().map(|l| l.trim().to_string()).collect())
}

/// Python `writeJson(filePath, data)` (indent=4).
pub fn write_json(path: impl AsRef<Path>, data: &Value) -> Result<()> {
    let mut buf = vec![];
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(data, &mut ser)?;
    std::fs::write(path, buf)?;
    Ok(())
}

/// Python `readJson(filePath)`.
pub fn read_json(path: impl AsRef<Path>) -> Result<Value> {
    let path = path.as_ref();
    Ok(serde_json::from_slice(&std::fs::read(path).with_context(|| format!("read {}", path.display()))?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn roundtrip() {
        let v = json!({"a": [1, -2, 300, 70000, -5000000000i64, u64::MAX, 1.5, true, null, "x"], "b": {"a": "y".repeat(300)}, "c": []});
        assert_eq!(pickle_loads(&pickle_dumps(&v)).unwrap(), v);
    }
    /// Hex string without serde_json `arbitrary_precision`, exact number with it.
    fn is_big(v: &Value, hex: &str, dec: &str) -> bool { v == &json!(hex) || (v.is_number() && v.to_string() == dec) }
    #[test]
    fn big_ints() {
        assert_eq!(big_int_le("256"), Some(vec![0, 1]));
        assert_eq!(big_int_le("-1"), Some(vec![0xff]));
        assert_eq!(big_int_le("128"), Some(vec![0x80, 0]));
        assert_eq!(big_int_le("-129"), Some(vec![0x7f, 0xff]));
        let b = big_int_le("1606938044258990275541962092341162602522202993782792835301376").unwrap(); // 2**200
        assert!(is_big(&long_to_value(&b), "0x100000000000000000000000000000000000000000000000000", "1606938044258990275541962092341162602522202993782792835301376"));
    }
    #[test]
    fn longs() {
        assert_eq!(long_to_value(&[0xff]), json!(-1));
        assert_eq!(long_to_value(&[0x00, 0x01]), json!(256));
        let mut b = vec![0u8; 16]; b[15] = 0x01;
        assert!(is_big(&long_to_value(&b), "0x1000000000000000000000000000000", "1329227995784915872903807060280344576"));
    }
}
