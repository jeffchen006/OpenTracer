//! Hex helpers matching the formats Python OpenTracer emits.

/// Normalise "0x0001ab" / "1ab" / decimal-string to minimal "0x1ab" ("0x0" for zero).
pub fn norm(s: &str) -> String {
    let s = s.trim();
    let h = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        h.to_ascii_lowercase()
    } else if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() {
        return dec_to_hex(s);
    } else {
        s.to_ascii_lowercase()
    };
    let t = h.trim_start_matches('0');
    if t.is_empty() { "0x0".into() } else { format!("0x{t}") }
}

/// Left-pad a hex word to 64 nibbles, no 0x.
pub fn pad64(s: &str) -> String {
    let h = s.trim_start_matches("0x");
    format!("{:0>64}", h.to_ascii_lowercase())
}

/// Address (last 20 bytes) from a stack word, as "0x" + 40 hex.
pub fn word_to_addr(s: &str) -> String {
    let p = pad64(s);
    format!("0x{}", &p[24..])
}

fn dec_to_hex(dec: &str) -> String {
    // arbitrary precision base conversion (stack words are up to 2^256)
    let mut digits: Vec<u32> = dec.bytes().map(|b| (b - b'0') as u32).collect();
    let mut out = Vec::new();
    while !(digits.is_empty() || digits.iter().all(|&d| d == 0)) {
        let mut rem = 0u32;
        let mut next = Vec::with_capacity(digits.len());
        for d in digits {
            let cur = rem * 10 + d;
            let q = cur / 16;
            rem = cur % 16;
            if !(next.is_empty() && q == 0) { next.push(q) }
        }
        out.push(std::char::from_digit(rem, 16).unwrap());
        digits = next;
    }
    if out.is_empty() { return "0x0".into() }
    out.reverse();
    format!("0x{}", out.into_iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t() {
        assert_eq!(norm("0x000"), "0x0");
        assert_eq!(norm("255"), "0xff");
        assert_eq!(norm("0x00AB"), "0xab");
        assert_eq!(word_to_addr("0x1"), "0x0000000000000000000000000000000000000001");
    }
}
