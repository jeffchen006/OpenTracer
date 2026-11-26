//! Port of `trackerPackage/storageTracker.py` (class `storageTracker`).

use crate::datasource::DataSource;
use crate::stack_tracker::StackEntry;
use num_bigint::BigInt;

/// Python `storageTracker`: `[start, start + 32, value]` per SSTORE.
/// Python stores the value's `stackEntry`; so do we.
#[derive(Debug, Clone, Default)]
pub struct StorageTracker {
    pub storage_map: Vec<(BigInt, BigInt, StackEntry)>,
}

impl StorageTracker {
    pub fn new() -> Self { Self::default() }
    /// Python `store(start, dataSrcInfo)`.
    pub fn store(&mut self, start: BigInt, v: StackEntry) {
        let end = &start + 32;
        self.storage_map.push((start, end, v));
    }
    fn overlaps<'a>(&'a self, start: &'a BigInt) -> impl Iterator<Item = &'a (BigInt, BigInt, StackEntry)> + 'a {
        let end = start + 32;
        self.storage_map.iter().filter(move |(s, e, _)| !(e <= start || *s >= end))
    }
    /// Python `read(start)`. (Python crashes here because it merges a
    /// `stackEntry` into a `dataSource`; Rust merges the entry's sources.)
    pub fn read(&self, start: &BigInt) -> DataSource {
        let mut out = DataSource::new();
        for (_, _, v) in self.overlaps(start) { out.merge(&v.get_interval_all()) }
        out
    }
    /// Python `readDetails(start)`: `(start', end', value)` relative to `start`.
    pub fn read_details(&self, start: &BigInt) -> Vec<(BigInt, BigInt, StackEntry)> {
        self.overlaps(start).map(|(s, e, v)| (s - start, e - start, v.clone())).collect()
    }
}
