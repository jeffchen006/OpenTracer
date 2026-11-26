//! ot-tracker: Rust port of OpenTracer `trackerPackage/` (tracker.py,
//! stackTracker.py, memoryTracker.py, storageTracker.py, dataSource.py) and
//! `fetchPackage/StackCarpenter.py`.
//!
//! Symbolic data-flow tracker: for each stack word and memory byte range it
//! records where the data came from (msg.data[a:b], CALLER, SLOAD slot, ...).
//! See `DEVIATIONS.md` for intended differences to the Python code.

pub mod carpenter;
pub mod datasource;
pub mod effect;
pub mod memory_tracker;
pub mod prune;
pub mod pyrepr;
pub mod stack_tracker;
pub mod storage_tracker;
pub mod tracker;

pub use carpenter::StackCarpenter;
pub use datasource::{Atom, DataSource, Source, SrcRef};
pub use effect::{step_effect, step_effect_at, StepEffect};
pub use memory_tracker::MemoryTracker;
pub use prune::{cook_result, prune_struct_log};
pub use stack_tracker::{Bound, StackEntry, StackTracker};
pub use storage_tracker::StorageTracker;
pub use tracker::{Preimage, StateChange, Tracker};
