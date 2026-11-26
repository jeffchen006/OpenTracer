//! ot-difftest: differential testing of the OpenTracer Rust rewrite.
//!
//! Oracles: A (revm ground truth: A1 opcode arity, A2 fuzzed programs),
//! B (ethereum/tests GeneralStateTests opcode coverage),
//! C (Rust vs Python OpenTracer on real mainnet traces).
pub mod oracle;
pub mod a1;
pub mod a2;
pub mod fuzz;
pub mod treecmp;
pub mod mainnet;
pub mod statetests;

/// Run `f` on a thread with a 1 GiB stack (call depth 1024 traces recurse deeply,
/// in revm, in the parser and in serde).
pub fn with_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(1 << 30).spawn(f).unwrap().join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}
pub mod forks;
