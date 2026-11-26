//! Faithful Python `repr()` / `str()` for `serde_json::Value`, plus the
//! `format(int, ".2e")` quirk used by `traceTree.py`.

use serde_json::{Map, Number, Value};

/// Info keys the live Python parser fills with lists of *tuples*.
/// `str(info)` prints their elements as `(a, b)` instead of `[a, b]`.
pub const TUPLE_LIST_KEYS: &[&str] = &["sload/sstore", "sload/sstore_decoded", "sstore", "selfbalance", "balance"];

/// Python `repr(s)` for a str.
pub fn repr_str(s: &str, out: &mut String) {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c)
            }
            c if (c as u32) < 0x20 || (0x7f..=0xa0).contains(&(c as u32)) || c as u32 == 0xad => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if is_unprintable(c) => {
                let u = c as u32;
                if u <= 0xffff {
                    out.push_str(&format!("\\u{u:04x}"))
                } else {
                    out.push_str(&format!("\\U{u:08x}"))
                }
            }
            c => out.push(c),
        }
    }
    out.push(q);
}

/// Approximation of `not str.isprintable()` beyond Latin-1: Unicode
/// separators (Zs/Zl/Zp), common format chars (Cf) and private use.
fn is_unprintable(c: char) -> bool {
    let u = c as u32;
    (c.is_whitespace() && u > 0xa0)
        || matches!(u, 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0x2066..=0x206f | 0xfeff | 0xfff9..=0xfffb)
        || (0xe000..=0xf8ff).contains(&u)
        || (0xd800..=0xdfff).contains(&u)
}

/// Python `repr(float)`.
pub fn repr_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // shortest round-trip digits via Rust's `{:e}`: "d.ddde-5"
    let e = format!("{:e}", f);
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    if !(-4..16).contains(&exp) {
        s.push_str(&digits[..1]);
        if digits.len() > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push_str(&format!("e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs()));
    } else if exp < 0 {
        s.push_str("0.");
        for _ in 0..(-exp - 1) {
            s.push('0');
        }
        s.push_str(&digits);
    } else {
        let p = exp as usize + 1;
        if digits.len() <= p {
            s.push_str(&digits);
            for _ in digits.len()..p {
                s.push('0');
            }
            s.push_str(".0");
        } else {
            s.push_str(&digits[..p]);
            s.push('.');
            s.push_str(&digits[p..]);
        }
    }
    s
}

fn repr_num(n: &Number) -> String {
    if n.is_f64() {
        repr_float(n.as_f64().unwrap())
    } else {
        n.to_string()
    }
}

/// Python `repr(v)`.
pub fn repr(v: &Value) -> String {
    let mut s = String::new();
    repr_into(v, &mut s, false);
    s
}

/// Python `str(v)`: strings unquoted, everything else as `repr`.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => repr(v),
    }
}

fn repr_into(v: &Value, out: &mut String, tuple: bool) {
    match v {
        Value::Null => out.push_str("None"),
        Value::Bool(b) => out.push_str(if *b { "True" } else { "False" }),
        Value::Number(n) => out.push_str(&repr_num(n)),
        Value::String(s) => repr_str(s, out),
        Value::Array(a) => {
            out.push(if tuple { '(' } else { '[' });
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                repr_into(x, out, false);
            }
            if tuple && a.len() == 1 {
                out.push(',');
            }
            out.push(if tuple { ')' } else { ']' });
        }
        Value::Object(m) => repr_dict(m, out, false),
    }
}

fn repr_dict(m: &Map<String, Value>, out: &mut String, tuple_keys: bool) {
    out.push('{');
    for (i, (k, x)) in m.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        repr_str(k, out);
        out.push_str(": ");
        match x {
            Value::Array(a) if tuple_keys && TUPLE_LIST_KEYS.contains(&k.as_str()) => {
                out.push('[');
                for (j, e) in a.iter().enumerate() {
                    if j > 0 {
                        out.push_str(", ");
                    }
                    repr_into(e, out, matches!(e, Value::Array(_)));
                }
                out.push(']');
            }
            _ => repr_into(x, out, false),
        }
    }
    out.push('}');
}

/// `str(self.info)` exactly as the live Python parser prints it: elements of
/// [`TUPLE_LIST_KEYS`] lists are shown as tuples.
pub fn repr_info(m: &Map<String, Value>) -> String {
    let mut s = String::new();
    repr_dict(m, &mut s, true);
    s
}

/// Parse a Python-`int(x, 16)`-style hex string (optional 0x, `_` ignored) into
/// big-endian u32 limbs.  None if not valid hex.
fn parse_hex_big(s: &str) -> Option<Vec<u32>> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if neg {
        return None;
    }
    let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    let h: String = h.chars().filter(|&c| c != '_').collect();
    if h.is_empty() || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut limbs: Vec<u32> = vec![0];
    for c in h.chars() {
        let d = c.to_digit(16).unwrap();
        let mut carry = d as u64;
        for l in limbs.iter_mut().rev() {
            let x = ((*l as u64) << 4) | carry;
            *l = x as u32;
            carry = x >> 32;
        }
        if carry > 0 {
            limbs.insert(0, carry as u32);
        }
    }
    Some(limbs)
}

/// Decimal digits of a big integer (big-endian u32 limbs).
fn big_to_dec(mut limbs: Vec<u32>) -> String {
    let mut parts: Vec<u32> = vec![];
    while limbs.iter().any(|&l| l != 0) {
        let mut rem = 0u64;
        for l in limbs.iter_mut() {
            let x = (rem << 32) | *l as u64;
            *l = (x / 1_000_000_000) as u32;
            rem = x % 1_000_000_000;
        }
        parts.push(rem as u32);
    }
    if parts.is_empty() {
        return "0".into();
    }
    let mut s = parts.last().unwrap().to_string();
    for p in parts.iter().rev().skip(1) {
        s.push_str(&format!("{p:09}"));
    }
    s
}

/// Hex string -> decimal string (Python `str(int(x, 16))`). None if not hex.
pub fn hex_to_dec(s: &str) -> Option<String> {
    parse_hex_big(s).map(big_to_dec)
}

/// Round a non-negative big integer (limbs) to the nearest f64 (half-even),
/// returned as an exact decimal digit string of that f64 (which is an integer).
fn big_to_f64_exact_dec(limbs: &[u32]) -> String {
    // bit length
    let first = limbs.iter().position(|&l| l != 0);
    let Some(first) = first else { return "0".into() };
    let limbs = &limbs[first..];
    let bitlen = (limbs.len() as u32 - 1) * 32 + (32 - limbs[0].leading_zeros());
    if bitlen <= 53 {
        return big_to_dec(limbs.to_vec());
    }
    let bit = |i: u32| -> u32 {
        // bit i counted from LSB
        let li = limbs.len() - 1 - (i / 32) as usize;
        (limbs[li] >> (i % 32)) & 1
    };
    let shift = bitlen - 53;
    let mut mant: u64 = 0;
    for i in (shift..bitlen).rev() {
        mant = (mant << 1) | bit(i) as u64;
    }
    let half = bit(shift - 1) == 1;
    let sticky = (0..shift - 1).any(|i| bit(i) == 1);
    let mut exp = shift;
    if half && (sticky || mant & 1 == 1) {
        mant += 1;
        if mant == 1 << 53 {
            mant >>= 1;
            exp += 1;
        }
    }
    if exp + 53 > 1024 {
        return "inf".into();
    }
    // mant * 2^exp as limbs
    let mut v: Vec<u32> = vec![(mant >> 32) as u32, mant as u32];
    for _ in 0..exp {
        let mut carry = 0u32;
        for l in v.iter_mut().rev() {
            let x = ((*l as u64) << 1) | carry as u64;
            *l = x as u32;
            carry = (x >> 32) as u32;
        }
        if carry > 0 {
            v.insert(0, carry);
        }
    }
    big_to_dec(v)
}

/// Round decimal integer digits to `.2e` (half-even on the exact value).
fn dec_to_e2(d: &str) -> String {
    if d == "inf" {
        return "inf".into();
    }
    let d = d.trim_start_matches('0');
    if d.is_empty() {
        return "0.00e+00".into();
    }
    let mut exp = d.len() as i32 - 1;
    let b = d.as_bytes();
    let mut keep: Vec<u8> = (0..3).map(|i| if i < b.len() { b[i] - b'0' } else { 0 }).collect();
    if b.len() > 3 {
        let next = b[3] - b'0';
        let rest_nonzero = b[4..].iter().any(|&c| c != b'0');
        let up = next > 5 || (next == 5 && (rest_nonzero || keep[2] % 2 == 1));
        if up {
            let mut i = 2i32;
            loop {
                if i < 0 {
                    keep.insert(0, 1);
                    keep.pop();
                    exp += 1;
                    break;
                }
                keep[i as usize] += 1;
                if keep[i as usize] == 10 {
                    keep[i as usize] = 0;
                    i -= 1;
                } else {
                    break;
                }
            }
        }
    }
    format!("{}.{}{}e{}{:02}", keep[0], keep[1], keep[2], if exp < 0 { '-' } else { '+' }, exp.abs())
}

/// Python `format(value, ".2e")` where `value` is `int(v, 16)` if `v` is a str
/// else `v` itself.  Returns None where Python would raise.
pub fn format_e2(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let limbs = parse_hex_big(s)?;
            Some(dec_to_e2(&big_to_f64_exact_dec(&limbs)))
        }
        Value::Bool(b) => Some(if *b { "1.00e+00".into() } else { "0.00e+00".into() }),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                let limbs = vec![(u >> 32) as u32, u as u32];
                Some(dec_to_e2(&big_to_f64_exact_dec(&limbs)))
            } else if let Some(i) = n.as_i64() {
                let u = i.unsigned_abs();
                let limbs = vec![(u >> 32) as u32, u as u32];
                Some(format!("-{}", dec_to_e2(&big_to_f64_exact_dec(&limbs))))
            } else {
                let f = n.as_f64()?;
                Some(py_float_e2(f))
            }
        }
        _ => None,
    }
}

fn py_float_e2(f: f64) -> String {
    // Rust's exact formatting rounds half-to-even on the exact binary value,
    // like CPython's dtoa; only the exponent syntax differs.
    let s = format!("{:.2e}", f);
    let (m, e) = s.split_once('e').unwrap();
    let e: i32 = e.parse().unwrap();
    format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
}

/// Python `str(int(v, 16))` if str else `str(v)` (the `gas` field).
pub fn gas_str(v: &Value) -> String {
    match v {
        Value::String(s) => hex_to_dec(s).unwrap_or_else(|| s.clone()),
        _ => py_str(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn e2() {
        assert_eq!(format_e2(&json!("0x0")).unwrap(), "0.00e+00");
        assert_eq!(format_e2(&json!(1125)).unwrap(), "1.12e+03");
        assert_eq!(format_e2(&json!(1135)).unwrap(), "1.14e+03");
        assert_eq!(format_e2(&json!("0xde0b6b3a7640000")).unwrap(), "1.00e+18");
        assert_eq!(format_e2(&json!(format!("0x{}", "f".repeat(64)))).unwrap(), "1.16e+77");
        assert_eq!(format_e2(&json!(999)).unwrap(), "9.99e+02");
        assert_eq!(format_e2(&json!(9995)).unwrap(), "1.00e+04");
    }
    #[test]
    fn floats() {
        assert_eq!(repr_float(1e20), "1e+20");
        assert_eq!(repr_float(0.0001), "0.0001");
        assert_eq!(repr_float(1.5e-7), "1.5e-07");
        assert_eq!(repr_float(2.5), "2.5");
        assert_eq!(repr_float(1e16), "1e+16");
        assert_eq!(repr_float(1e15), "1000000000000000.0");
        assert_eq!(repr_float(123.0), "123.0");
    }
    #[test]
    fn strs() {
        assert_eq!(repr(&json!("it's")), "\"it's\"");
        assert_eq!(repr(&json!("both'\"")), "'both\\'\"'");
        assert_eq!(hex_to_dec("0x1d4c0").unwrap(), "120000");
    }
}
