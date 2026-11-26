//! Port of CPython 3.10 `pprint.PrettyPrinter` (`compact=False`,
//! `sort_dicts=True`, no depth limit) for dict/list/tuple/str/int/float/
//! bool/None, including line wrapping of long containers and strings.

use crate::pyobj::{py_cmp, repr, str_repr, CmpOp, Py, PyDict};
use std::cmp::Ordering;
use std::io::{self, Write};

/// Python `pprint.PrettyPrinter(indent=..., width=...)`.
#[derive(Clone, Debug)]
pub struct PrettyPrinter {
    pub indent: usize,
    pub width: usize,
    pub sort_dicts: bool,
}

impl Default for PrettyPrinter {
    fn default() -> Self { PrettyPrinter { indent: 1, width: 80, sort_dicts: true } }
}

fn clen(s: &str) -> isize { s.chars().count() as isize }

fn type_str(p: &Py) -> String { format!("<class '{}'>", p.type_name()) }

/// `pprint._safe_key.__lt__` (falls back to type names on `TypeError`;
/// Python then compares object ids, which we treat as equal).
fn safe_lt(a: &Py, b: &Py) -> bool {
    match py_cmp(a, b, CmpOp::Lt) {
        Ok(r) => r,
        Err(_) => type_str(a) < type_str(b),
    }
}

/// `sorted(d.items(), key=_safe_tuple)` (keys are unique, so only keys matter).
fn sorted_items(d: &PyDict) -> Vec<&(Py, Py)> {
    let mut v: Vec<&(Py, Py)> = d.iter().collect();
    v.sort_by(|x, y| {
        if safe_lt(&x.0, &y.0) {
            Ordering::Less
        } else if safe_lt(&y.0, &x.0) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    });
    v
}

/// Python `str.isspace()` for one char.
fn is_space(c: char) -> bool { c.is_whitespace() || ('\x1c'..='\x1f').contains(&c) }

/// Python `str.splitlines(keepends=True)`.
fn splitlines_keep(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut start = 0;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let brk = matches!(ch, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if brk {
            if ch == '\r' && i + 1 < c.len() && c[i + 1] == '\n' {
                i += 1;
            }
            out.push(c[start..=i].iter().collect());
            start = i + 1;
        }
        i += 1;
    }
    if start < c.len() {
        out.push(c[start..].iter().collect());
    }
    out
}

/// `re.findall(r'\S*\s*', line)` without the final empty match.
fn space_parts(line: &str) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        let st = i;
        while i < c.len() && !is_space(c[i]) {
            i += 1;
        }
        while i < c.len() && is_space(c[i]) {
            i += 1;
        }
        out.push(c[st..i].iter().collect());
    }
    out
}

impl PrettyPrinter {
    /// `PrettyPrinter(indent=indent)` with width 80.
    pub fn new(indent: usize) -> Self { PrettyPrinter { indent, ..Default::default() } }

    /// `pp.pprint(obj)`: formatted text plus a newline.
    pub fn pprint(&self, out: &mut dyn Write, obj: &Py) -> io::Result<()> {
        let s = self.pformat(obj);
        out.write_all(s.as_bytes())?;
        out.write_all(b"\n")
    }

    /// `pp.pformat(obj)`.
    pub fn pformat(&self, obj: &Py) -> String {
        let mut s = String::new();
        self.format(obj, &mut s, 0, 0, 0);
        s
    }

    /// `_safe_repr`: like `repr` but with sorted dict keys.
    pub fn safe_repr(&self, p: &Py) -> String {
        match p {
            Py::Dict(d) => {
                if d.is_empty() {
                    return "{}".into();
                }
                let items: Vec<&(Py, Py)> = if self.sort_dicts { sorted_items(d) } else { d.iter().collect() };
                let parts: Vec<String> =
                    items.iter().map(|(k, v)| format!("{}: {}", self.safe_repr(k), self.safe_repr(v))).collect();
                format!("{{{}}}", parts.join(", "))
            }
            Py::List(v) => format!("[{}]", v.iter().map(|x| self.safe_repr(x)).collect::<Vec<_>>().join(", ")),
            Py::Tuple(v) if v.len() == 1 => format!("({},)", self.safe_repr(&v[0])),
            Py::Tuple(v) => format!("({})", v.iter().map(|x| self.safe_repr(x)).collect::<Vec<_>>().join(", ")),
            p => repr(p),
        }
    }

    fn format(&self, obj: &Py, s: &mut String, indent: isize, allowance: isize, level: usize) {
        let rep = self.safe_repr(obj);
        let max_width = self.width as isize - indent - allowance;
        if clen(&rep) > max_width {
            match obj {
                Py::Dict(d) => return self.pprint_dict(d, s, indent, allowance, level + 1),
                Py::List(v) => {
                    s.push('[');
                    self.format_items(v, s, indent, allowance + 1, level + 1);
                    s.push(']');
                    return;
                }
                Py::Tuple(v) => {
                    s.push('(');
                    let end = if v.len() == 1 { ",)" } else { ")" };
                    self.format_items(v, s, indent, allowance + end.len() as isize, level + 1);
                    s.push_str(end);
                    return;
                }
                Py::Str(t) => return self.pprint_str(t, s, indent, allowance, level + 1),
                _ => {}
            }
        }
        s.push_str(&rep);
    }

    fn pprint_dict(&self, d: &PyDict, s: &mut String, indent: isize, allowance: isize, level: usize) {
        s.push('{');
        if self.indent > 1 {
            s.push_str(&" ".repeat(self.indent - 1));
        }
        if !d.is_empty() {
            let items: Vec<&(Py, Py)> = if self.sort_dicts { sorted_items(d) } else { d.iter().collect() };
            self.format_dict_items(&items, s, indent, allowance + 1, level);
        }
        s.push('}');
    }

    fn format_dict_items(&self, items: &[&(Py, Py)], s: &mut String, indent: isize, allowance: isize, level: usize) {
        let indent = indent + self.indent as isize;
        let delimnl = format!(",\n{}", " ".repeat(indent.max(0) as usize));
        let last_index = items.len() - 1;
        for (i, (k, v)) in items.iter().map(|x| (&x.0, &x.1)).enumerate() {
            let last = i == last_index;
            let rep = self.safe_repr(k);
            s.push_str(&rep);
            s.push_str(": ");
            self.format(v, s, indent + clen(&rep) + 2, if last { allowance } else { 1 }, level);
            if !last {
                s.push_str(&delimnl);
            }
        }
    }

    fn format_items(&self, items: &[Py], s: &mut String, indent: isize, allowance: isize, level: usize) {
        let indent = indent + self.indent as isize;
        if self.indent > 1 {
            s.push_str(&" ".repeat(self.indent - 1));
        }
        let delimnl = format!(",\n{}", " ".repeat(indent.max(0) as usize));
        let n = items.len();
        for (i, ent) in items.iter().enumerate() {
            let last = i + 1 == n;
            if i > 0 {
                s.push_str(&delimnl);
            }
            self.format(ent, s, indent, if last { allowance } else { 1 }, level);
        }
    }

    fn pprint_str(&self, obj: &str, s: &mut String, mut indent: isize, mut allowance: isize, level: usize) {
        if obj.is_empty() {
            s.push_str(&str_repr(obj));
            return;
        }
        let mut chunks: Vec<String> = vec![];
        let lines = splitlines_keep(obj);
        if level == 1 {
            indent += 1;
            allowance += 1;
        }
        let max_width = self.width as isize - indent;
        let mut max_width1 = max_width;
        for (i, line) in lines.iter().enumerate() {
            let rep = str_repr(line);
            if i == lines.len() - 1 {
                max_width1 -= allowance;
            }
            if clen(&rep) <= max_width1 {
                chunks.push(rep);
            } else {
                let parts = space_parts(line);
                let mut max_width2 = max_width;
                let mut current = String::new();
                for (j, part) in parts.iter().enumerate() {
                    let candidate = format!("{current}{part}");
                    if j == parts.len() - 1 && i == lines.len() - 1 {
                        max_width2 -= allowance;
                    }
                    if clen(&str_repr(&candidate)) > max_width2 {
                        if !current.is_empty() {
                            chunks.push(str_repr(&current));
                        }
                        current = part.clone();
                    } else {
                        current = candidate;
                    }
                }
                if !current.is_empty() {
                    chunks.push(str_repr(&current));
                }
            }
        }
        if chunks.len() == 1 {
            s.push_str(&chunks[0]);
            return;
        }
        if level == 1 {
            s.push('(');
        }
        for (i, rep) in chunks.iter().enumerate() {
            if i > 0 {
                s.push('\n');
                s.push_str(&" ".repeat(indent.max(0) as usize));
            }
            s.push_str(rep);
        }
        if level == 1 {
            s.push(')');
        }
    }
}

/// `pprint.PrettyPrinter(indent=2).pprint(obj)` as used by `constraintPackage`.
pub fn pprint2(out: &mut dyn Write, obj: &Py) -> io::Result<()> { PrettyPrinter::new(2).pprint(out, obj) }

#[cfg(test)]
mod tests {
    use super::*;

    fn d(items: Vec<(Py, Py)>) -> Py { Py::Dict(PyDict(items)) }

    #[test]
    fn short_and_sorted() {
        let p = d(vec![(Py::s("b"), Py::i(1)), (Py::s("a"), Py::Tuple(vec![Py::i(1)]))]);
        assert_eq!(PrettyPrinter::new(2).pformat(&p), "{'a': (1,), 'b': 1}");
        assert_eq!(PrettyPrinter::new(2).pformat(&d(vec![])), "{}");
    }

    #[test]
    fn wraps_dict() {
        let long = "x".repeat(70);
        let p = d(vec![(Py::s("k2"), Py::s(long.clone())), (Py::s("k1"), Py::List(vec![Py::i(1), Py::Bool(true)]))]);
        let want = format!("{{ 'k1': [1, True],\n  'k2': '{long}'}}");
        assert_eq!(PrettyPrinter::new(2).pformat(&p), want);
    }

    #[test]
    fn wraps_string_on_spaces() {
        let words = (0..30).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let out = PrettyPrinter::new(1).pformat(&Py::s(words));
        assert!(out.starts_with("('w0 w1"));
        assert!(out.ends_with("w29')"));
        assert!(out.lines().all(|l| l.chars().count() <= 80));
    }

    #[test]
    fn mixed_key_types_sort_by_type_name() {
        let p = d(vec![(Py::s("a"), Py::i(1)), (Py::i(3), Py::i(2)), (Py::None, Py::i(0))]);
        assert_eq!(PrettyPrinter::new(1).pformat(&p), "{None: 0, 3: 2, 'a': 1}");
    }
}
