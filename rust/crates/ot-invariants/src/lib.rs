//! ot-invariants: Rust port of OpenTracer `constraintPackage/` (invariant
//! inference from transaction history). Every `infer_*` function writes the
//! same text as the Python original to a `Write`; external data comes from
//! a [`Services`] implementation. See `DEVIATIONS.md`.

pub mod error;
pub mod numpy;
pub mod pprint;
pub mod pyobj;
pub mod services;

mod common;

pub mod access_control_infer;
pub mod data_flow_infer;
pub mod gas_control_infer;
pub mod money_flow_infer;
pub mod oracle_control;
pub mod reentrancy_infer;
pub mod special_storage;
pub mod time_lock_infer;

pub use access_control_infer::infer_access_control;
pub use data_flow_infer::infer_data_flows;
pub use error::{ExitStatus, InvError, Result};
pub use gas_control_infer::{infer_gas_control, infer_gas_control_at};
pub use money_flow_infer::infer_money_flows;
pub use oracle_control::infer_oracle_range;
pub use pyobj::{Py, PyDict};
pub use reentrancy_infer::infer_reentrancy;
pub use services::{JsonServices, Services};
pub use special_storage::infer_special_storage;
pub use time_lock_infer::infer_time_locks;
