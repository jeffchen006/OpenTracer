//! Port of `trackerPackage/dataSource.py` (class `dataSource`).
//!
//! Python shares `dataSource` objects by reference between stack entries,
//! memory and return data, and `merge` mutates them in place. We keep that
//! behaviour with `SrcRef = Rc<RefCell<DataSource>>` so output matches.

use crate::pyrepr::py_str;
use num_bigint::BigInt;
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

/// Shared, mutable data source (Python object reference).
pub type SrcRef = Rc<RefCell<DataSource>>;

/// One element of a Python source tuple: a `str` or an `int`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Atom {
    Str(String),
    Int(BigInt),
}

impl Atom {
    pub fn s(x: impl Into<String>) -> Self { Atom::Str(x.into()) }
    pub fn i(x: impl Into<BigInt>) -> Self { Atom::Int(x.into()) }
    pub fn as_str(&self) -> Option<&str> { if let Atom::Str(s) = self { Some(s) } else { None } }
    pub fn to_json(&self) -> Value {
        match self {
            Atom::Str(s) => Value::String(s.clone()),
            Atom::Int(i) => match i64::try_from(i.clone()) {
                Ok(v) => Value::from(v),
                Err(_) => match u64::try_from(i.clone()) { Ok(v) => Value::from(v), Err(_) => Value::String(i.to_string()) },
            },
        }
    }
}

impl fmt::Display for Atom {
    /// Python `str()`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self { Atom::Str(s) => f.write_str(s), Atom::Int(i) => write!(f, "{i}") }
    }
}

/// One Python source: a dict (function spec), a str (opcode) or a tuple.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Func(Map<String, Value>),
    Op(String),
    Tuple(Vec<Atom>),
}

impl Source {
    pub fn tuple(v: Vec<Atom>) -> Self { Source::Tuple(v) }
    /// Python `name in source` (dict key / substring / tuple element).
    pub fn py_contains(&self, name: &str) -> bool {
        match self {
            Source::Func(m) => m.contains_key(name),
            Source::Op(s) => s.contains(name),
            Source::Tuple(t) => t.iter().any(|a| a.as_str() == Some(name)),
        }
    }
    pub fn to_json(&self) -> Value {
        match self {
            Source::Func(m) => Value::Object(m.clone()),
            Source::Op(s) => Value::String(s.clone()),
            Source::Tuple(t) => Value::Array(t.iter().map(Atom::to_json).collect()),
        }
    }
    /// String form of one end point, as in Python `dataSource.__str__`.
    pub fn end_point_str(&self) -> String {
        match self {
            Source::Func(m) => {
                let name = m.get("name").map(py_str).unwrap_or_else(|| "None".into());
                let inputs = m.get("inputs").map(py_str).unwrap_or_else(|| "[]".into());
                format!("{name}({inputs})")
            }
            Source::Op(s) => s.clone(),
            Source::Tuple(t) => tuple_str(t),
        }
    }
}

const PLAIN: &[&str] = &[
    "PC", "TIMESTAMP", "CALLER", "ORIGIN", "RETURNDATASIZE", "ADDRESS", "GAS", "CALLDATASIZE",
    "SELFBALANCE", "CALLVALUE", "NUMBER", "BALANCE",
];

fn last_n(s: &str, n: usize) -> &str {
    let mut i = s.len().saturating_sub(n);
    while !s.is_char_boundary(i) { i += 1 }
    &s[i..]
}

fn tuple_str(t: &[Atom]) -> String {
    let g = |i: usize| t.get(i).map(|a| a.to_string()).unwrap_or_default();
    let s0 = t.first().and_then(Atom::as_str).unwrap_or("");
    let s1 = t.get(1).and_then(Atom::as_str).unwrap_or("");
    if s0 == "msg.data" {
        format!("msg.data+{}-{}", g(1), g(2))
    } else if s1 == "SLOAD" || s1 == "TLOAD" {
        let key = g(2);
        if key.starts_with("0x") { format!("{s1}+{}", last_n(&key, 8)) } else { format!("{s1}+{key}") }
    } else if s1 == "Mapping" {
        let off = match t.get(4) { Some(Atom::Int(i)) => i.clone(), _ => BigInt::from(0) };
        let sign = if off >= BigInt::from(0) { "+" } else { "" };
        format!("SLOAD+(Mapping{}[{}]{}{})", last_n(&g(2), 4), g(3), sign, off)
    } else if PLAIN.contains(&s0) {
        s0.to_string()
    } else if s0 == "SHA3" {
        "SHA3".into()
    } else if s0.starts_with("SHA3-") {
        // Python handles only "SHA3-64"; other lengths crash there.
        format!("{s0}-{}", last_n(&g(1), 4))
    } else if s0 == "address(this).code" || s0 == "address(this).data" {
        format!("{s0}[{}:{}]", g(1), g(2))
    } else if s0 == "EXTCODECOPY" {
        format!("address({}).code[{}:{}]", g(1), g(2), g(3))
    } else {
        // Python: sys.exit("dataSource: Error: unknown tuple type").
        // Rust prints the opcode name (DIFFICULTY, COINBASE, RETURNDATACOPY, ...).
        s0.to_string()
    }
}

/// Python `dataSource`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataSource {
    pub sources: Vec<Source>,
    pub children: Vec<Option<SrcRef>>,
    pub meta_data: Map<String, Value>,
}

impl DataSource {
    /// Python `dataSource()`.
    pub fn new() -> Self { Self::default() }
    /// Python `dataSource(d)` / `dataSource(opcode=...)` with one source.
    pub fn with(src: Source) -> Self {
        Self { sources: vec![src], children: vec![None], meta_data: Map::new() }
    }
    pub fn shared(self) -> SrcRef { Rc::new(RefCell::new(self)) }

    /// Python `find(name)`.
    pub fn find(&self, name: &str) -> bool {
        self.sources.iter().any(|s| match s {
            Source::Func(m) => m.get("name").and_then(Value::as_str) == Some(name),
            Source::Op(o) => o == name,
            Source::Tuple(t) => t.iter().any(|a| a.as_str() == Some(name)),
        })
    }
    /// Python `any(name in sublist for sublist in self.sources)`.
    pub fn any_contains(&self, name: &str) -> bool { self.sources.iter().any(|s| s.py_contains(name)) }

    /// Python `remove(name)`: drops the first str source equal to `name`
    /// (prefix match for CALLER/ADDRESS/ORIGIN).
    pub fn remove(&mut self, name: &str) {
        let prefix = matches!(name, "CALLER" | "ADDRESS" | "ORIGIN");
        if let Some(i) = self.sources.iter().position(|s| match s {
            Source::Op(o) => if prefix { o.starts_with(name) } else { o == name },
            _ => false,
        }) {
            self.sources.remove(i);
            self.children.remove(i);
        }
    }
    /// Python `to_dict()`.
    pub fn to_dict(&self) -> Value {
        let mut m = Map::new();
        m.insert("sources".into(), Value::Array(self.sources.iter().map(Source::to_json).collect()));
        m.insert(
            "children".into(),
            Value::Array(self.children.iter().map(|c| c.as_ref().map_or(Value::Null, |c| c.borrow().to_dict())).collect()),
        );
        m.insert("metaData".into(), Value::Object(self.meta_data.clone()));
        Value::Object(m)
    }
    /// Python `addChild(child)` (appends a child without a source, like Python).
    pub fn add_child(&mut self, child: Option<SrcRef>) { self.children.push(child) }
    /// Python `isEmpty()`.
    pub fn is_empty(&self) -> bool { self.sources.is_empty() }
    /// Python `addFunc(d, child)`.
    pub fn add_func(&mut self, d: Map<String, Value>, child: Option<SrcRef>) {
        let s = Source::Func(d);
        if !self.sources.contains(&s) {
            self.sources.push(s);
            self.children.push(child);
        }
    }
    /// Python `addOpcode(opcode, child)` (any non-dict source).
    pub fn add_opcode(&mut self, s: Source, child: Option<SrcRef>) {
        if !self.sources.contains(&s) {
            self.sources.push(s);
            self.children.push(child);
        }
    }
    /// Python `merge(other)`.
    pub fn merge(&mut self, other: &DataSource) {
        for (s, c) in other.sources.iter().zip(other.children.iter()) {
            match s {
                Source::Func(m) => self.add_func(m.clone(), c.clone()),
                s => self.add_opcode(s.clone(), c.clone()),
            }
        }
    }
    /// `merge` with a shared reference (safe when `other` is `self`).
    pub fn merge_ref(this: &SrcRef, other: &SrcRef) {
        if Rc::ptr_eq(this, other) { return } // merging with itself adds nothing
        let o = other.borrow().clone();
        this.borrow_mut().merge(&o);
    }
    /// Python `endPoints()`.
    pub fn end_points(&self) -> Vec<Source> {
        let mut out = vec![];
        for (i, s) in self.sources.iter().enumerate() {
            match self.children.get(i).and_then(|c| c.as_ref()) {
                None => out.push(s.clone()),
                Some(c) => out.extend(c.borrow().end_points()),
            }
        }
        out
    }
    /// Python-style deep copy keeping shared references shared (`copy.deepcopy` memo).
    pub fn deep_copy(r: &SrcRef, memo: &mut HashMap<*const RefCell<DataSource>, SrcRef>) -> SrcRef {
        if let Some(c) = memo.get(&Rc::as_ptr(r)) { return c.clone() }
        let b = r.borrow();
        let children = b.children.iter().map(|c| c.as_ref().map(|c| Self::deep_copy(c, memo))).collect();
        let n = Rc::new(RefCell::new(DataSource { sources: b.sources.clone(), children, meta_data: b.meta_data.clone() }));
        memo.insert(Rc::as_ptr(r), n.clone());
        n
    }
}

impl fmt::Display for DataSource {
    /// Python `dataSource.__str__`, e.g. `[msg.data+4-36, CALLER]`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let s: Vec<String> = self.end_points().iter().map(Source::end_point_str).collect();
        write!(f, "[{}]", s.join(", "))
    }
}

/// Python `getEndPoints(dataS: dict)` on a `to_dict()` value.
pub fn get_end_points(d: &Value) -> Vec<Value> {
    let mut out = vec![];
    let empty = vec![];
    let srcs = d.get("sources").and_then(Value::as_array).unwrap_or(&empty);
    let ch = d.get("children").and_then(Value::as_array).unwrap_or(&empty);
    for (i, s) in srcs.iter().enumerate() {
        match ch.get(i) {
            Some(c) if !c.is_null() => out.extend(get_end_points(c)),
            _ => out.push(s.clone()),
        }
    }
    out
}
