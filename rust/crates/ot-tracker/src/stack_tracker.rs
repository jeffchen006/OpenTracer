//! Port of `trackerPackage/stackTracker.py` (classes `stackEntry`, `stackTracker`).

use crate::datasource::{DataSource, SrcRef};
use crate::pyrepr::py_float;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

/// A Python number used as an interval bound: `int` or `float`
/// (SHL/SHR shift by `shift / 8`, which is a float in Python 3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bound {
    pub v: f64,
    pub float: bool,
}

impl Bound {
    pub const fn int(v: i64) -> Self { Bound { v: v as f64, float: false } }
    pub const fn flt(v: f64) -> Self { Bound { v, float: true } }
    pub fn add(self, o: Bound) -> Bound { Bound { v: self.v + o.v, float: self.float || o.float } }
    pub fn sub(self, o: Bound) -> Bound { Bound { v: self.v - o.v, float: self.float || o.float } }
    /// Python `max(self, o)` (returns the first on ties).
    pub fn py_max(self, o: Bound) -> Bound { if o.v > self.v { o } else { self } }
    /// Python `min(self, o)` (returns the first on ties).
    pub fn py_min(self, o: Bound) -> Bound { if o.v < self.v { o } else { self } }
    /// Python `int(x)` (truncation).
    pub fn to_int(self) -> Bound { Bound::int(self.v.trunc() as i64) }
}

impl fmt::Display for Bound {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.float { f.write_str(&py_float(self.v)) } else { write!(f, "{}", self.v as i128) }
    }
}

impl From<i64> for Bound { fn from(v: i64) -> Self { Bound::int(v) } }

/// One interval `(start, end, dataSource)` of a stack word or memory.
pub type Interval = (Bound, Bound, SrcRef);

/// Python `stackEntry`: data sources of the bytes of one stack word.
#[derive(Debug, Clone, Default)]
pub struct StackEntry {
    pub data_src_map: Vec<Interval>,
    /// data length in bytes
    pub length: i64,
}

impl StackEntry {
    /// Python `stackEntry(length)`.
    pub fn new(length: i64) -> Self { Self { data_src_map: vec![], length } }
    /// Python `stackEntry(length, dataSource)`.
    pub fn with_source(length: i64, ds: SrcRef) -> Self {
        Self { data_src_map: vec![(Bound::int(0), Bound::int(length), ds)], length }
    }
    /// Python `stackEntry(length, [intervals])` (deep-copies the list).
    pub fn with_list(length: i64, v: &[Interval]) -> Self {
        let mut memo = HashMap::new();
        let m = v.iter().map(|(s, e, d)| (*s, *e, DataSource::deep_copy(d, &mut memo))).collect();
        Self { data_src_map: m, length }
    }
    /// Python `copy.deepcopy(entry)`.
    pub fn deep_copy(&self) -> Self { Self::with_list(self.length, &self.data_src_map) }

    /// Python `gc()`: drop intervals with an empty data source.
    pub fn gc(&mut self) { self.data_src_map.retain(|(_, _, d)| !d.borrow().is_empty()) }

    /// Python `mergeList(dataSrcVec)`.
    pub fn merge_list(&mut self, v: &[Interval]) {
        for (s, e, d) in v { self.add_interval(*s, *e, d.clone()) }
        self.gc();
    }
    /// Python `merge(other)`.
    pub fn merge(&mut self, other: &StackEntry) {
        for (s, e, d) in &other.data_src_map { self.add_interval(*s, *e, d.clone()) }
        self.gc();
    }
    /// Python `addInterval(start, end, dataSrcInfo)`.
    pub fn add_interval(&mut self, start: Bound, end: Bound, ds: SrcRef) {
        for (s, e, d) in &self.data_src_map {
            if s.v == start.v && e.v == end.v {
                DataSource::merge_ref(d, &ds);
                return;
            }
        }
        self.data_src_map.push((start, end, ds));
        self.gc();
    }
    /// Python `overwriteInterval(start, end, dataSrcInfo)`.
    pub fn overwrite_interval(&mut self, start: Bound, end: Bound, ds: SrcRef) {
        let mut m: Vec<(Option<Bound>, Bound, SrcRef)> =
            self.data_src_map.drain(..).map(|(s, e, d)| (Some(s), e, d)).collect();
        overwrite(&mut m, start, end, ds);
        self.data_src_map = m.into_iter().filter_map(|(s, e, d)| s.map(|s| (s, e, d))).collect();
        self.gc();
    }
    /// Python `getInterval(start=-1, end=99999999)`.
    pub fn get_interval(&self, start: f64, end: f64) -> DataSource {
        let mut out = DataSource::new();
        for (s, e, d) in &self.data_src_map {
            if e.v <= start || s.v >= end { continue }
            let d = d.borrow().clone();
            out.merge(&d);
        }
        out
    }
    /// `getInterval()` with Python default bounds.
    pub fn get_interval_all(&self) -> DataSource { self.get_interval(-1.0, 99999999.0) }
    /// Python `removeInterval(start, end)`.
    pub fn remove_interval(&mut self, start: Bound, end: Bound) {
        self.overwrite_interval(start, end, DataSource::new().shared());
        self.gc();
    }
    /// Python `shiftInterval(shift)`: shift < 0 moves left, clamps to [0, 32].
    pub fn shift_interval(&mut self, shift: Bound) {
        let (z, t) = (Bound::int(0), Bound::int(32));
        let mut out = Vec::with_capacity(self.data_src_map.len());
        for (s, e, d) in self.data_src_map.drain(..) {
            let ns = z.py_max(s.add(shift)).py_min(t);
            let ne = z.py_max(e.add(shift)).py_min(t);
            if (ns.v == 0.0 && ne.v == 0.0) || (ns.v == 32.0 && ne.v == 32.0) { continue }
            out.push((ns, ne, d));
        }
        self.data_src_map = out;
        self.gc();
    }
    /// Python `find`-style check over all intervals.
    pub fn find(&self, name: &str) -> bool { self.data_src_map.iter().any(|(_, _, d)| d.borrow().find(name)) }
}

/// Shared interval-overwrite algorithm of `stackEntry` / `memoryTracker`.
pub(crate) fn overwrite(m: &mut Vec<(Option<Bound>, Bound, SrcRef)>, start: Bound, end: Bound, ds: SrcRef) {
    let mut has_it = false;
    let n = m.len();
    for ii in 0..n {
        let (Some(is), ie) = (m[ii].0, m[ii].1) else { continue };
        if ie.v <= start.v || is.v >= end.v { continue }
        if start.v <= is.v && end.v >= ie.v {
            if !has_it {
                m[ii] = (Some(start), end, ds.clone());
                has_it = true;
            } else {
                m[ii].0 = None;
            }
        } else if start.v <= is.v && end.v < ie.v {
            m[ii].0 = Some(end);
        } else if start.v > is.v && end.v >= ie.v {
            m[ii].1 = start;
        } else {
            let d = m[ii].2.clone();
            m.push((Some(end), ie, d));
            m[ii].1 = start;
        }
    }
    if !has_it { m.push((Some(start), end, ds)) }
}

impl fmt::Display for StackEntry {
    /// Python `stackEntry.__str__`: `[[0, 32, [msg.data+4-36]], ...]`.
    /// Python also de-duplicates (and reorders by hash) the intervals as a side
    /// effect; Rust only de-duplicates, keeps order and does not mutate.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut seen: Vec<&Interval> = vec![];
        for it in &self.data_src_map {
            if !seen.iter().any(|o| o.0 == it.0 && o.1 == it.1 && Rc::ptr_eq(&o.2, &it.2)) { seen.push(it) }
        }
        let parts: Vec<String> = seen.iter().map(|(s, e, d)| format!("[{}, {}, {}]", s, e, d.borrow())).collect();
        write!(f, "[{}]", parts.join(", "))
    }
}

/// Python `stackTracker`.
#[derive(Debug, Clone, Default)]
pub struct StackTracker {
    pub stack: Vec<StackEntry>,
}

impl StackTracker {
    pub fn new() -> Self { Self::default() }
    /// Make sure at least `n` entries exist (Python would `sys.exit`).
    /// Missing entries are added at the bottom with no data source.
    pub fn ensure(&mut self, n: usize) -> bool {
        if self.stack.len() >= n { return true }
        let k = n - self.stack.len();
        self.stack.splice(0..0, (0..k).map(|_| StackEntry::new(32)));
        false
    }
    /// Python `swap(n)`: swap top with the element n below it.
    pub fn swap(&mut self, n: usize) {
        self.ensure(n + 1);
        if n == 0 { return }
        let l = self.stack.len();
        self.stack.swap(l - 1, l - 1 - n);
    }
    /// Python `dup(n)`: push a deep copy of the n-th element from the top.
    pub fn dup(&mut self, n: usize) {
        if n == 0 { return }
        self.ensure(n);
        let e = self.stack[self.stack.len() - n].deep_copy();
        self.stack.push(e);
    }
    /// Python `push(entry)`.
    pub fn push(&mut self, e: StackEntry) { self.stack.push(e) }
    /// Python `pop(n)`. Like Python, returns the popped entry only for n == 1
    /// and only when the stack is not empty afterwards.
    pub fn pop(&mut self, n: usize) -> Option<StackEntry> {
        self.ensure(n);
        match n {
            0 => None,
            1 => {
                let last = self.stack.pop();
                if self.stack.is_empty() { None } else { last }
            }
            _ => {
                let l = self.stack.len();
                self.stack.truncate(l - n);
                None
            }
        }
    }
    /// Pop one entry and always return it (Rust helper).
    pub fn pop_entry(&mut self) -> StackEntry {
        self.ensure(1);
        self.stack.pop().unwrap_or_default()
    }
    /// Python `merge_last_n(n, length)`: replace the top n entries by one
    /// entry holding all their sources. Like Python, the entries below are
    /// deep-copied (each on its own).
    pub fn merge_last_n(&mut self, n: usize, length: i64) {
        if self.stack.is_empty() || n == 0 { return }
        self.ensure(n);
        let l = self.stack.len();
        let mut res: Vec<StackEntry> = self.stack[..l - n].iter().map(|e| e.deep_copy()).collect();
        let mut merged = StackEntry::new(length);
        for e in &self.stack[l - n..] { merged.merge(e) }
        res.push(merged);
        self.stack = res;
    }
}
