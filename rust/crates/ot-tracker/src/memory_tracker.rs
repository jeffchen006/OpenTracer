//! Port of `trackerPackage/memoryTracker.py` (class `memoryTracker`).

use crate::datasource::{DataSource, SrcRef};
use crate::stack_tracker::{overwrite, Bound, Interval, StackEntry};

/// Python `memoryTracker`: memory ranges `[start, end, dataSource]`.
#[derive(Debug, Clone, Default)]
pub struct MemoryTracker {
    pub memory_map: Vec<Interval>,
}

impl MemoryTracker {
    pub fn new() -> Self { Self::default() }
    /// Python `find(name)`.
    pub fn find(&self, name: &str) -> bool { self.memory_map.iter().any(|(_, _, d)| d.borrow().find(name)) }
    /// Python `overwriteStackEntry(start, end, entry)` (shifts `entry` in place like Python).
    pub fn overwrite_stack_entry(&mut self, start: Bound, end: Bound, entry: &mut StackEntry) {
        self.overwrite_interval(start, end, DataSource::new().shared());
        let w = end.sub(start);
        if w.v != entry.length as f64 {
            entry.shift_interval(Bound::int(0).sub(Bound::int(entry.length).sub(w)));
        }
        for (s, e, d) in &entry.data_src_map {
            self.add_interval(start.add(*s), start.add(*e), d.clone());
        }
    }
    /// Python `addInterval(start, end, dataSrcInfo)`.
    pub fn add_interval(&mut self, start: Bound, end: Bound, d: SrcRef) { self.memory_map.push((start, end, d)) }
    /// Python `overwriteInterval(start, end, dataSrcInfo)`.
    pub fn overwrite_interval(&mut self, start: Bound, end: Bound, d: SrcRef) {
        let mut m: Vec<_> = self.memory_map.drain(..).map(|(s, e, d)| (Some(s), e, d)).collect();
        overwrite(&mut m, start, end, d);
        self.memory_map = m.into_iter().filter_map(|(s, e, d)| s.map(|s| (s, e, d))).collect();
    }
    /// Python `getInterval(start, end)`: merged sources overlapping [start, end).
    pub fn get_interval(&self, start: f64, end: f64) -> DataSource {
        let mut out = DataSource::new();
        for (s, e, d) in &self.memory_map {
            if e.v <= start || s.v >= end { continue }
            let d = d.borrow().clone();
            out.merge(&d);
        }
        out
    }
    /// Python `getIntervalDetails(start, end)`: overlapping intervals, relative to start.
    pub fn get_interval_details(&self, start: f64, end: f64) -> Vec<Interval> {
        let b = Bound::int(start as i64);
        self.memory_map
            .iter()
            .filter(|(s, e, _)| !(e.v <= start || s.v >= end))
            .map(|(s, e, d)| (s.sub(b), e.sub(b), d.clone()))
            .collect()
    }
}
