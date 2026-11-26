//! Minimal Python `repr()`/`str()` of JSON values and numbers, so Rust prints
//! the same text as the Python original (`str(list)`, `str(dict)`, floats).

use serde_json::Value;

/// Python `repr(str)`: single quotes unless the text has `'` and no `"`.
pub fn py_str_repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut o = String::with_capacity(s.len() + 2);
    o.push(q);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c == q => { o.push('\\'); o.push(c) }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => o.push_str(&format!("\\x{:02x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push(q);
    o
}

/// Python `repr(float)`: shortest round-trip digits (ties to even, like
/// CPython), fixed notation for exponents in [-4, 16), else `1e+16` style.
pub fn py_float(f: f64) -> String {
    if f.is_nan() { return "nan".into() }
    if f.is_infinite() { return if f > 0.0 { "inf".into() } else { "-inf".into() } }
    if f == 0.0 { return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() } }
    // number of significant digits of the shortest round-trip form
    let short = format!("{:e}", f.abs());
    let mant = short.split('e').next().unwrap();
    let n = mant.chars().filter(|c| c.is_ascii_digit()).count();
    // correctly rounded (half-even on the exact value) with n digits
    let e = format!("{:.*e}", n - 1, f.abs());
    let (m, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let digits: String = m.chars().filter(|c| c.is_ascii_digit()).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if f < 0.0 { "-" } else { "" };
    let body = if (-4..16).contains(&exp) {
        if exp < 0 {
            format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits)
        } else {
            let k = exp as usize + 1;
            if digits.len() <= k {
                format!("{}{}.0", digits, "0".repeat(k - digits.len()))
            } else {
                format!("{}.{}", &digits[..k], &digits[k..])
            }
        }
    } else {
        let m = if digits.len() == 1 { digits.to_string() } else { format!("{}.{}", &digits[..1], &digits[1..]) };
        format!("{}e{}{:02}", m, if exp < 0 { '-' } else { '+' }, exp.abs())
    };
    format!("{sign}{body}")
}

/// Python `repr()` of a JSON-like value (dict/list/str/int/float/bool/None).
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Number(n) => {
            if n.is_f64() { py_float(n.as_f64().unwrap()) } else { n.to_string() }
        }
        Value::String(s) => py_str_repr(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", py_str_repr(k), py_repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// Python `str()` of a JSON-like value (strings are bare, the rest is repr).
pub fn py_str(v: &Value) -> String {
    match v { Value::String(s) => s.clone(), v => py_repr(v) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn repr() {
        assert_eq!(py_repr(&json!([1, "a", true, null, 1.5, 2.0])), "[1, 'a', True, None, 1.5, 2.0]");
        assert_eq!(py_repr(&json!({"k": "it's"})), "{'k': \"it's\"}");
        assert_eq!(py_float(31.5), "31.5");
        assert_eq!(py_float(-0.0), "-0.0");
    }
}

#[cfg(test)]
mod float_vs_python {
    #[test]
    fn floats() {
        let s = include_str!("../tests/py_floats.txt"); // made by Python repr()
        for l in s.lines() {
            let (h, r) = l.split_once(' ').unwrap();
            let b: Vec<u8> = (0..8).map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap()).collect();
            let f = f64::from_le_bytes(b.try_into().unwrap());
            assert_eq!(super::py_float(f), r, "{h}");
        }
    }
}
