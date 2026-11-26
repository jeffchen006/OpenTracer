//! Minimal Python object model, so the ports keep the dynamic semantics of the
//! Python code: `==` (1 == 1.0 == True), `<` (TypeError on mixed types),
//! `min`/`max`, `in`, `obj[key]`, exact int arithmetic, correctly rounded
//! int `/`, `str()` and `repr()`.

use crate::error::{attribute_error, index_error, key_error, py_err, type_error, value_error, Result};
use num_bigint::{BigInt, Sign};
use num_integer::Integer;
use num_traits::{FromPrimitive, One, Signed, ToPrimitive, Zero};
use serde_json::Value;
use std::cmp::Ordering;

/// A Python value (the subset used by `constraintPackage`).
#[derive(Clone, Debug)]
pub enum Py {
    None,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    Str(String),
    List(Vec<Py>),
    Tuple(Vec<Py>),
    Dict(PyDict),
}

/// Insertion-ordered Python `dict` (keys compared with Python `==`).
#[derive(Clone, Debug, Default)]
pub struct PyDict(pub Vec<(Py, Py)>);

impl PyDict {
    pub fn new() -> Self { Self::default() }
    pub fn len(&self) -> usize { self.0.len() }
    pub fn is_empty(&self) -> bool { self.0.is_empty() }
    pub fn get(&self, k: &Py) -> Option<&Py> { self.0.iter().find(|(kk, _)| py_eq(kk, k)).map(|(_, v)| v) }
    pub fn get_mut(&mut self, k: &Py) -> Option<&mut Py> { self.0.iter_mut().find(|(kk, _)| py_eq(kk, k)).map(|(_, v)| v) }
    pub fn get_s(&self, k: &str) -> Option<&Py> { self.get(&Py::s(k)) }
    pub fn contains(&self, k: &Py) -> bool { self.get(k).is_some() }
    pub fn contains_s(&self, k: &str) -> bool { self.get_s(k).is_some() }
    /// `d[k] = v` (keeps the position of an existing key).
    pub fn insert(&mut self, k: Py, v: Py) {
        match self.get_mut(&k) {
            Some(slot) => *slot = v,
            None => self.0.push((k, v)),
        }
    }
    pub fn insert_s(&mut self, k: &str, v: Py) { self.insert(Py::s(k), v) }
    pub fn keys(&self) -> impl Iterator<Item = &Py> { self.0.iter().map(|(k, _)| k) }
    pub fn iter(&self) -> impl Iterator<Item = &(Py, Py)> { self.0.iter() }
    /// `d[k]` with Python `KeyError`.
    pub fn item(&self, k: &Py) -> Result<&Py> { self.get(k).ok_or_else(|| key_error(repr(k))) }
    pub fn item_mut(&mut self, k: &Py) -> Result<&mut Py> {
        let r = repr(k);
        self.get_mut(k).ok_or_else(|| key_error(r))
    }
}

impl Py {
    pub fn s(x: impl Into<String>) -> Py { Py::Str(x.into()) }
    pub fn i(x: impl Into<BigInt>) -> Py { Py::Int(x.into()) }
    pub fn tuple(v: Vec<Py>) -> Py { Py::Tuple(v) }
    pub fn as_str(&self) -> Option<&str> { if let Py::Str(s) = self { Some(s) } else { None } }
    pub fn is_none(&self) -> bool { matches!(self, Py::None) }
    /// Python `type(x).__name__`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Py::None => "NoneType",
            Py::Bool(_) => "bool",
            Py::Int(_) => "int",
            Py::Float(_) => "float",
            Py::Str(_) => "str",
            Py::List(_) => "list",
            Py::Tuple(_) => "tuple",
            Py::Dict(_) => "dict",
        }
    }
    /// Python `json.load` result of a JSON value (arrays become lists).
    pub fn from_json(v: &Value) -> Py {
        match v {
            Value::Null => Py::None,
            Value::Bool(b) => Py::Bool(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Py::Int(i.into())
                } else if let Some(u) = n.as_u64() {
                    Py::Int(u.into())
                } else {
                    // big integer literal (kept exactly with serde_json `arbitrary_precision`)
                    let t = n.to_string();
                    let digits = t.strip_prefix('-').unwrap_or(&t);
                    match (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                        .then(|| t.parse::<BigInt>().ok())
                        .flatten()
                    {
                        Some(i) => Py::Int(i),
                        None => Py::Float(t.parse::<f64>().ok().or_else(|| n.as_f64()).unwrap_or(f64::NAN)),
                    }
                }
            }
            Value::String(s) => Py::Str(s.clone()),
            Value::Array(a) => Py::List(a.iter().map(Py::from_json).collect()),
            Value::Object(m) => Py::Dict(PyDict(m.iter().map(|(k, v)| (Py::s(k.clone()), Py::from_json(v))).collect())),
        }
    }
    /// Back to JSON (tuples become arrays, dict keys become `str()`, ints that
    /// do not fit 64 bits become decimal strings).
    pub fn to_json(&self) -> Value {
        match self {
            Py::None => Value::Null,
            Py::Bool(b) => Value::Bool(*b),
            Py::Int(i) => {
                if let Some(v) = i.to_i64() {
                    Value::from(v)
                } else if let Some(v) = i.to_u64() {
                    Value::from(v)
                } else {
                    // exact with `arbitrary_precision`, else a decimal string
                    match serde_json::from_str::<Value>(&i.to_string()) {
                        Ok(v @ Value::Number(_)) if v.to_string() == i.to_string() => v,
                        _ => Value::String(i.to_string()),
                    }
                }
            }
            Py::Float(f) => serde_json::Number::from_f64(*f).map(Value::Number).unwrap_or(Value::Null),
            Py::Str(s) => Value::String(s.clone()),
            Py::List(a) | Py::Tuple(a) => Value::Array(a.iter().map(Py::to_json).collect()),
            Py::Dict(d) => Value::Object(d.iter().map(|(k, v)| (py_str(k), v.to_json())).collect()),
        }
    }
}

/// A `to_dict()` data source from JSON: elements of `sources` that are arrays
/// become tuples (Python keeps them as tuples), `children` dicts recurse.
pub fn datasource_from_json(v: &Value) -> Py {
    let Value::Object(m) = v else { return Py::from_json(v) };
    let mut d = PyDict::new();
    for (k, x) in m {
        let p = match (k.as_str(), x) {
            ("sources", Value::Array(a)) => Py::List(
                a.iter()
                    .map(|s| match s {
                        Value::Array(t) => Py::Tuple(t.iter().map(Py::from_json).collect()),
                        s => Py::from_json(s),
                    })
                    .collect(),
            ),
            ("children", Value::Array(a)) => Py::List(
                a.iter().map(|c| if c.is_object() { datasource_from_json(c) } else { Py::from_json(c) }).collect(),
            ),
            (_, x) => Py::from_json(x),
        };
        d.insert(Py::s(k.clone()), p);
    }
    Py::Dict(d)
}

/// `[[tx, dataS], ...]` with every `dataS` converted by [`datasource_from_json`].
pub fn execution_list_from_json(v: &Value) -> Py {
    let Value::Array(execs) = v else { return Py::from_json(v) };
    Py::List(
        execs
            .iter()
            .map(|e| match e {
                Value::Array(p) if p.len() >= 2 => {
                    let mut q: Vec<Py> = p.iter().map(Py::from_json).collect();
                    q[1] = datasource_from_json(&p[1]);
                    Py::List(q)
                }
                e => Py::from_json(e),
            })
            .collect(),
    )
}

/// `[[contract, [[tx, dataS], ...]], ...]` with every `dataS` converted by
/// [`datasource_from_json`].
pub fn execution_table_from_json(v: &Value) -> Py {
    let Value::Array(rows) = v else { return Py::from_json(v) };
    Py::List(
        rows.iter()
            .map(|row| match row {
                Value::Array(r) if r.len() >= 2 => {
                    let mut out: Vec<Py> = r.iter().map(Py::from_json).collect();
                    out[1] = execution_list_from_json(&r[1]);
                    Py::List(out)
                }
                row => Py::from_json(row),
            })
            .collect(),
    )
}

// ---------------------------------------------------------------- numbers

enum Num<'a> {
    I(std::borrow::Cow<'a, BigInt>),
    F(f64),
}

fn num(p: &Py) -> Option<Num<'_>> {
    match p {
        Py::Bool(b) => Some(Num::I(std::borrow::Cow::Owned(BigInt::from(*b as u8)))),
        Py::Int(i) => Some(Num::I(std::borrow::Cow::Borrowed(i))),
        Py::Float(f) => Some(Num::F(*f)),
        _ => None,
    }
}

fn int_float_cmp(i: &BigInt, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f.is_infinite() {
        return Some(if f > 0.0 { Ordering::Less } else { Ordering::Greater });
    }
    let fl = f.floor();
    let bf = BigInt::from_f64(fl)?;
    Some(match i.cmp(&bf) {
        Ordering::Less => Ordering::Less,
        Ordering::Greater => Ordering::Greater,
        Ordering::Equal => if f == fl { Ordering::Equal } else { Ordering::Less },
    })
}

fn num_cmp(a: &Num, b: &Num) -> Option<Ordering> {
    match (a, b) {
        (Num::I(x), Num::I(y)) => Some(x.as_ref().cmp(y.as_ref())),
        (Num::F(x), Num::F(y)) => x.partial_cmp(y),
        (Num::I(x), Num::F(y)) => int_float_cmp(x, *y),
        (Num::F(x), Num::I(y)) => int_float_cmp(y, *x).map(Ordering::reverse),
    }
}

/// `2**e` as f64 for e in [-1022, 1023].
fn pow2(e: i64) -> f64 { f64::from_bits(((e + 1023) as u64) << 52) }

fn ldexp(mut x: f64, mut e: i64) -> f64 {
    while e > 1000 {
        x *= pow2(1000);
        e -= 1000;
        if x.is_infinite() { return x }
    }
    while e < -1000 {
        x *= pow2(-1000);
        e += 1000;
        if x == 0.0 { return x }
    }
    x * pow2(e)
}

/// Correctly rounded `num / den` for positive integers (may be `inf`).
fn ratio_to_f64(num: &BigInt, den: &BigInt) -> f64 {
    let e = num.bits() as i64 - den.bits() as i64 - 55;
    let (n, d) = if e < 0 { (num << (-e) as usize, den.clone()) } else { (num.clone(), den << e as usize) };
    let (q, r) = n.div_rem(&d);
    let mut q = q.to_u64().unwrap_or(u64::MAX);
    if !r.is_zero() {
        q |= 1; // sticky bit: q has >= 55 bits, so this is below the rounding bit
    }
    ldexp(q as f64, e)
}

/// Python `float(int)` (correctly rounded; `OverflowError` when too large).
pub fn int_to_f64(i: &BigInt) -> Result<f64> {
    if let Some(v) = i.to_i64() {
        if v.unsigned_abs() <= (1u64 << 53) {
            return Ok(v as f64);
        }
    }
    let f = ratio_to_f64(&i.abs(), &BigInt::one());
    if f.is_infinite() {
        return Err(py_err("OverflowError", "int too large to convert to float"));
    }
    Ok(if i.sign() == Sign::Minus { -f } else { f })
}

/// Python `int / int` (true division, correctly rounded).
pub fn int_truediv(a: &BigInt, b: &BigInt) -> Result<f64> {
    if b.is_zero() {
        return Err(py_err("ZeroDivisionError", "division by zero"));
    }
    let neg = (a.sign() == Sign::Minus) != (b.sign() == Sign::Minus);
    if a.is_zero() {
        return Ok(if neg { -0.0 } else { 0.0 });
    }
    let f = ratio_to_f64(&a.abs(), &b.abs());
    if f.is_infinite() {
        return Err(py_err("OverflowError", "integer division result too large for a float"));
    }
    Ok(if neg { -f } else { f })
}

fn to_f(n: &Num) -> Result<f64> {
    match n {
        Num::F(f) => Ok(*f),
        Num::I(i) => int_to_f64(i),
    }
}

fn binop_err(op: &str, a: &Py, b: &Py) -> crate::error::InvError {
    type_error(format!("unsupported operand type(s) for {op}: '{}' and '{}'", a.type_name(), b.type_name()))
}

/// Python `a + b`.
pub fn add(a: &Py, b: &Py) -> Result<Py> {
    match (a, b) {
        (Py::Str(x), Py::Str(y)) => Ok(Py::Str(format!("{x}{y}"))),
        (Py::Str(_), _) => Err(type_error(format!("can only concatenate str (not \"{}\") to str", b.type_name()))),
        (Py::List(x), Py::List(y)) => Ok(Py::List(x.iter().chain(y).cloned().collect())),
        (Py::Tuple(x), Py::Tuple(y)) => Ok(Py::Tuple(x.iter().chain(y).cloned().collect())),
        _ => match (num(a), num(b)) {
            (Some(Num::I(x)), Some(Num::I(y))) => Ok(Py::Int(x.as_ref() + y.as_ref())),
            (Some(x), Some(y)) => Ok(Py::Float(to_f(&x)? + to_f(&y)?)),
            _ => Err(binop_err("+", a, b)),
        },
    }
}

/// Python `a - b`.
pub fn sub(a: &Py, b: &Py) -> Result<Py> {
    match (num(a), num(b)) {
        (Some(Num::I(x)), Some(Num::I(y))) => Ok(Py::Int(x.as_ref() - y.as_ref())),
        (Some(x), Some(y)) => Ok(Py::Float(to_f(&x)? - to_f(&y)?)),
        _ => Err(binop_err("-", a, b)),
    }
}

/// Python `a * b` (numbers only).
pub fn mul(a: &Py, b: &Py) -> Result<Py> {
    match (num(a), num(b)) {
        (Some(Num::I(x)), Some(Num::I(y))) => Ok(Py::Int(x.as_ref() * y.as_ref())),
        (Some(x), Some(y)) => Ok(Py::Float(to_f(&x)? * to_f(&y)?)),
        _ => Err(binop_err("*", a, b)),
    }
}

/// Python `a / b`.
pub fn truediv(a: &Py, b: &Py) -> Result<Py> {
    match (num(a), num(b)) {
        (Some(Num::I(x)), Some(Num::I(y))) => Ok(Py::Float(int_truediv(&x, &y)?)),
        (Some(x), Some(y)) => {
            let (x, y) = (to_f(&x)?, to_f(&y)?);
            if y == 0.0 {
                return Err(py_err("ZeroDivisionError", "float division by zero"));
            }
            Ok(Py::Float(x / y))
        }
        _ => Err(binop_err("/", a, b)),
    }
}

/// Python `abs(x)`.
pub fn py_abs(a: &Py) -> Result<Py> {
    match num(a) {
        Some(Num::I(x)) => Ok(Py::Int(x.abs())),
        Some(Num::F(f)) => Ok(Py::Float(f.abs())),
        None => Err(type_error(format!("bad operand type for abs(): '{}'", a.type_name()))),
    }
}

// ------------------------------------------------------------ comparisons

/// Python `a == b`.
pub fn py_eq(a: &Py, b: &Py) -> bool {
    match (a, b) {
        (Py::None, Py::None) => true,
        (Py::Str(x), Py::Str(y)) => x == y,
        (Py::List(x), Py::List(y)) | (Py::Tuple(x), Py::Tuple(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q))
        }
        (Py::Dict(x), Py::Dict(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => num_cmp(&x, &y) == Some(Ordering::Equal),
            _ => false,
        },
    }
}

/// Rich comparison operator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    fn sym(self) -> &'static str {
        match self {
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
        }
    }
    fn test(self, o: Ordering) -> bool {
        match self {
            CmpOp::Lt => o == Ordering::Less,
            CmpOp::Le => o != Ordering::Greater,
            CmpOp::Gt => o == Ordering::Greater,
            CmpOp::Ge => o != Ordering::Less,
        }
    }
}

/// Python `a <op> b` (`TypeError` for unordered types).
pub fn py_cmp(a: &Py, b: &Py, op: CmpOp) -> Result<bool> {
    match (a, b) {
        (Py::Str(x), Py::Str(y)) => Ok(op.test(x.as_str().cmp(y.as_str()))),
        (Py::List(x), Py::List(y)) | (Py::Tuple(x), Py::Tuple(y)) => {
            for (p, q) in x.iter().zip(y) {
                if !py_eq(p, q) {
                    return py_cmp(p, q, op);
                }
            }
            Ok(op.test(x.len().cmp(&y.len())))
        }
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => Ok(num_cmp(&x, &y).is_some_and(|o| op.test(o))),
            _ => Err(type_error(format!(
                "'{}' not supported between instances of '{}' and '{}'",
                op.sym(),
                a.type_name(),
                b.type_name()
            ))),
        },
    }
}

pub fn py_lt(a: &Py, b: &Py) -> Result<bool> { py_cmp(a, b, CmpOp::Lt) }
pub fn py_gt(a: &Py, b: &Py) -> Result<bool> { py_cmp(a, b, CmpOp::Gt) }

/// Python `min(iterable)`.
pub fn py_min(items: &[Py]) -> Result<Py> {
    let mut it = items.iter();
    let mut best = it.next().ok_or_else(|| value_error("min() arg is an empty sequence"))?;
    for x in it {
        if py_lt(x, best)? {
            best = x;
        }
    }
    Ok(best.clone())
}

/// Python `max(iterable)`.
pub fn py_max(items: &[Py]) -> Result<Py> {
    let mut it = items.iter();
    let mut best = it.next().ok_or_else(|| value_error("max() arg is an empty sequence"))?;
    for x in it {
        if py_gt(x, best)? {
            best = x;
        }
    }
    Ok(best.clone())
}

// --------------------------------------------------------- containers

fn index_of(len: usize, key: &Py, what: &str) -> Result<usize> {
    let i = match key {
        Py::Int(i) => i.clone(),
        Py::Bool(b) => BigInt::from(*b as u8),
        k => return Err(type_error(format!("{what} indices must be integers or slices, not {}", k.type_name()))),
    };
    let n = BigInt::from(len);
    let j = if i.sign() == Sign::Minus { &i + &n } else { i };
    if j.sign() == Sign::Minus || j >= n {
        return Err(index_error(format!("{what} index out of range")));
    }
    Ok(j.to_usize().unwrap_or(usize::MAX))
}

/// Python `obj[key]`.
pub fn getitem(obj: &Py, key: &Py) -> Result<Py> {
    match obj {
        Py::List(v) => Ok(v[index_of(v.len(), key, "list")?].clone()),
        Py::Tuple(v) => Ok(v[index_of(v.len(), key, "tuple")?].clone()),
        Py::Str(s) => {
            let c: Vec<char> = s.chars().collect();
            let i = match key {
                Py::Int(_) | Py::Bool(_) => index_of(c.len(), key, "string")?,
                k => return Err(type_error(format!("string indices must be integers, not '{}'", k.type_name()))),
            };
            Ok(Py::Str(c[i].to_string()))
        }
        Py::Dict(d) => d.item(key).cloned(),
        o => Err(type_error(format!("'{}' object is not subscriptable", o.type_name()))),
    }
}

/// `obj["key"]`.
pub fn gets(obj: &Py, key: &str) -> Result<Py> { getitem(obj, &Py::s(key)) }
/// `obj[i]`.
pub fn geti(obj: &Py, i: i64) -> Result<Py> { getitem(obj, &Py::i(i)) }

/// Python `obj[key] = value`.
pub fn setitem(obj: &mut Py, key: Py, value: Py) -> Result<()> {
    match obj {
        Py::Dict(d) => {
            d.insert(key, value);
            Ok(())
        }
        Py::List(v) => {
            let i = index_of(v.len(), &key, "list assignment")?;
            v[i] = value;
            Ok(())
        }
        o => Err(type_error(format!("'{}' object does not support item assignment", o.type_name()))),
    }
}

/// Python `item in container`.
pub fn contains(container: &Py, item: &Py) -> Result<bool> {
    match container {
        Py::Str(s) => match item {
            Py::Str(x) => Ok(s.contains(x.as_str())),
            i => Err(type_error(format!("'in <string>' requires string as left operand, not {}", i.type_name()))),
        },
        Py::List(v) | Py::Tuple(v) => Ok(v.iter().any(|x| py_eq(x, item))),
        Py::Dict(d) => Ok(d.contains(item)),
        o => Err(type_error(format!("argument of type '{}' is not iterable", o.type_name()))),
    }
}

/// `"key" in container`.
pub fn contains_s(container: &Py, item: &str) -> Result<bool> { contains(container, &Py::s(item)) }

/// Python `list(iter(obj))`.
pub fn py_iter(obj: &Py) -> Result<Vec<Py>> {
    match obj {
        Py::List(v) | Py::Tuple(v) => Ok(v.clone()),
        Py::Dict(d) => Ok(d.keys().cloned().collect()),
        Py::Str(s) => Ok(s.chars().map(|c| Py::Str(c.to_string())).collect()),
        o => Err(type_error(format!("'{}' object is not iterable", o.type_name()))),
    }
}

/// Python `len(obj)`.
pub fn py_len(obj: &Py) -> Result<usize> {
    match obj {
        Py::List(v) | Py::Tuple(v) => Ok(v.len()),
        Py::Dict(d) => Ok(d.len()),
        Py::Str(s) => Ok(s.chars().count()),
        o => Err(type_error(format!("object of type '{}' has no len()", o.type_name()))),
    }
}

/// Python `a, b, ... = obj` with `n` targets.
pub fn unpack(obj: &Py, n: usize) -> Result<Vec<Py>> {
    let v = py_iter(obj).map_err(|_| type_error(format!("cannot unpack non-iterable {} object", obj.type_name())))?;
    if v.len() > n {
        return Err(value_error(format!("too many values to unpack (expected {n})")));
    }
    if v.len() < n {
        return Err(value_error(format!("not enough values to unpack (expected {n}, got {})", v.len())));
    }
    Ok(v)
}

/// `a, b = obj`.
pub fn unpack2(obj: &Py) -> Result<(Py, Py)> {
    let mut v = unpack(obj, 2)?;
    let b = v.pop().unwrap_or(Py::None);
    let a = v.pop().unwrap_or(Py::None);
    Ok((a, b))
}

/// Python `obj.append(x)` on a list.
pub fn append(obj: &mut Py, x: Py) -> Result<()> {
    match obj {
        Py::List(v) => {
            v.push(x);
            Ok(())
        }
        o => Err(attribute_error(format!("'{}' object has no attribute 'append'", o.type_name()))),
    }
}

/// Python `s.lower()`.
pub fn lower(obj: &Py) -> Result<String> {
    match obj {
        Py::Str(s) => Ok(s.to_lowercase()),
        o => Err(attribute_error(format!("'{}' object has no attribute 'lower'", o.type_name()))),
    }
}

/// Python `int(s, 16)`.
pub fn int16(obj: &Py) -> Result<BigInt> {
    let Py::Str(s) = obj else {
        return Err(type_error("int() can't convert non-string with explicit base"));
    };
    parse_int16(s).ok_or_else(|| value_error(format!("invalid literal for int() with base 16: {}", str_repr(s))))
}

fn parse_int16(s: &str) -> Option<BigInt> {
    let t = s.trim_matches(|c: char| c.is_whitespace());
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).map(|r| r.strip_prefix('_').unwrap_or(r)).unwrap_or(t);
    if t.is_empty() || t.starts_with('_') || t.ends_with('_') || t.contains("__") {
        return None;
    }
    let digits: String = t.chars().filter(|&c| c != '_').collect();
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = BigInt::parse_bytes(digits.as_bytes(), 16)?;
    Some(if neg { -v } else { v })
}

// ------------------------------------------------------------ repr / str

/// Python `repr(float)`: shortest round-trip digits, ties broken towards the
/// exact value (like CPython `dtoa` mode 0), exponent form when the decimal
/// exponent is < -4 or >= 16.
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // number of shortest round-trip digits from Rust, then the correctly
    // rounded digits of that length (closest candidate)
    let short = format!("{:e}", f.abs());
    let ndig = short.split('e').next().unwrap_or("").chars().filter(char::is_ascii_digit).count().max(1);
    let mut sci = format!("{:.*e}", ndig - 1, f.abs());
    if sci.parse::<f64>().ok() != Some(f.abs()) {
        sci = short;
    }
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if f < 0.0 { "-" } else { "" };
    if !(-4..16).contains(&exp) {
        let m = if digits.len() == 1 { digits.to_string() } else { format!("{}.{}", &digits[..1], &digits[1..]) };
        return format!("{sign}{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let n = digits.len() as i32;
    let body = if exp < 0 {
        format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits)
    } else if exp + 1 >= n {
        format!("{}{}.0", digits, "0".repeat((exp + 1 - n) as usize))
    } else {
        let p = (exp + 1) as usize;
        format!("{}.{}", &digits[..p], &digits[p..])
    };
    format!("{sign}{body}")
}

fn is_printable(c: char) -> bool {
    let u = c as u32;
    !(u < 0x20
        || (0x7f..=0xa0).contains(&u)
        || u == 0xad
        || u == 0x1680
        || (0x2000..=0x200f).contains(&u)
        || (0x2028..=0x202f).contains(&u)
        || (0x205f..=0x206f).contains(&u)
        || u == 0x3000
        || u == 0xfeff
        || (0xe000..=0xf8ff).contains(&u)
        || (0xfff9..=0xfffb).contains(&u))
}

/// Python `repr(str)`.
pub fn str_repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut o = String::with_capacity(s.len() + 2);
    o.push(q);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c == q => {
                o.push('\\');
                o.push(c)
            }
            c if !is_printable(c) => {
                let u = c as u32;
                if u < 0x100 {
                    o.push_str(&format!("\\x{u:02x}"))
                } else if u < 0x10000 {
                    o.push_str(&format!("\\u{u:04x}"))
                } else {
                    o.push_str(&format!("\\U{u:08x}"))
                }
            }
            c => o.push(c),
        }
    }
    o.push(q);
    o
}

/// Python `repr(obj)` (dicts in insertion order, like `print(dict)`).
pub fn repr(p: &Py) -> String {
    match p {
        Py::None => "None".into(),
        Py::Bool(b) => if *b { "True" } else { "False" }.into(),
        Py::Int(i) => i.to_string(),
        Py::Float(f) => float_repr(*f),
        Py::Str(s) => str_repr(s),
        Py::List(v) => format!("[{}]", v.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Py::Tuple(v) if v.len() == 1 => format!("({},)", repr(&v[0])),
        Py::Tuple(v) => format!("({})", v.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Py::Dict(d) => format!(
            "{{{}}}",
            d.iter().map(|(k, v)| format!("{}: {}", repr(k), repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// Python `str(obj)` (also `"{}".format(obj)` and `print(obj)`).
pub fn py_str(p: &Py) -> String {
    match p {
        Py::Str(s) => s.clone(),
        p => repr(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_and_cmp() {
        assert!(py_eq(&Py::i(1), &Py::Float(1.0)));
        assert!(py_eq(&Py::Bool(true), &Py::i(1)));
        assert!(!py_eq(&Py::s("1"), &Py::i(1)));
        let big = Py::Int(BigInt::from(1u64 << 53) + 1);
        assert!(py_gt(&big, &Py::Float(9007199254740992.0)).unwrap());
        assert!(py_lt(&Py::i(1), &Py::s("a")).is_err());
        assert!(py_lt(&Py::Tuple(vec![Py::i(1), Py::i(2)]), &Py::Tuple(vec![Py::i(1), Py::i(3)])).unwrap());
    }

    #[test]
    fn division() {
        assert_eq!(int_truediv(&BigInt::from(1), &BigInt::from(10)).unwrap(), 0.1);
        let a = BigInt::parse_bytes(b"123456789012345678901234567890", 10).unwrap();
        let b = BigInt::parse_bytes(b"987654321098765432109876543210", 10).unwrap();
        assert_eq!(float_repr(int_truediv(&a, &b).unwrap()), "0.1249999988609375");
    }

    #[test]
    fn hex_parse() {
        assert_eq!(int16(&Py::s("0x1f")).unwrap(), BigInt::from(31));
        assert_eq!(int16(&Py::s(" -0XfF ")).unwrap(), BigInt::from(-255));
        assert!(int16(&Py::s("0x")).is_err());
        assert!(int16(&Py::i(3)).is_err());
    }

    #[test]
    fn reprs() {
        let t = Py::Tuple(vec![Py::s("it's"), Py::None, Py::Bool(false), Py::Float(1e-5)]);
        assert_eq!(repr(&t), "(\"it's\", None, False, 1e-05)");
        assert_eq!(repr(&Py::Tuple(vec![Py::i(1)])), "(1,)");
    }
}
