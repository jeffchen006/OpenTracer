//! ot-parser: port of OpenTracer `parserPackage/` (parser.py, parserGlobal.py,
//! traceTree.py, decoder.py, locator.py, functions.py).
//!
//! Turns a geth struct-log trace into an [`ot_core::TraceTree`] whose `info`
//! dicts use exactly the Python keys and value formats, so
//! `serde_json::to_value(tree.to_dict())` equals Python `TraceTree.to_dict()`.
//!
//! Thin API: [`parse`] + [`decode_abi_storage`] with a [`ParseCtx`].
//! Python API: [`VmtraceParserGlobal`], [`VmtraceParser`], [`TraceTreeExt`].
//!
//! `ParseCtx::extended` (default `true`) adds Rust-only keys (see
//! DEVIATIONS.md); [`ParseCtx::python_compat`] turns them off.

pub mod decode;
pub mod decoder;
mod engine;
pub mod functions;
pub mod locator;
pub mod parser;
pub mod trace_tree;
#[cfg(feature = "tracking")]
mod track;

use anyhow::Result;
use ot_core::{Trace, TraceTree, TxMeta};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub use decoder::Decoder;
pub use engine::{create2_address, create_address, is_precompile, py_addr, Mode};
pub use functions::{add_leadning_zero_func_selector, contract2func_sig_map2, get_trace, FuncSigMap, FuncSpec};
pub use locator::Locator;
#[cfg(feature = "tracking")]
pub use parser::analyze_one_tx;
pub use parser::{analyze_one_tx_global, unify_selectors, GlobalState, VmtraceParser, VmtraceParserGlobal};
pub use trace_tree::{dict2_trace_tree, py_json_dumps, TraceTreeExt};

/// Everything the Python parser fetched from Etherscan / staticAnalyzer.
#[derive(Debug, Clone)]
pub struct ParseCtx {
    /// selector ("0xa9059cbb") -> text signature ("transfer(address,uint256)"),
    /// e.g. from 4byte/openchain. Used only when `extended`.
    pub selectors: HashMap<String, String>,
    /// lower-case address -> Etherscan ABI (JSON array or JSON string).
    /// Python `CrawlEtherscan.Contract2ABI` / `Contract2funcSigMap2`.
    pub abis: HashMap<String, Value>,
    /// lower-case address -> funcSigMap overriding `abis` (Python
    /// `Analyzer.contract2funcSigMap`, slither/vyper types). Used by `VmtraceParser`.
    pub func_sig_maps: HashMap<String, FuncSigMap>,
    /// lower-case address -> JSON form of `staticAnalyzer/cache/<addr>_storageMapping.pickle`.
    pub storage_mappings: HashMap<String, Value>,
    /// lower-case addresses compiled with Vyper (Python `Analyzer.isVyper`).
    pub vyper: HashSet<String>,
    /// Created contract for a creation tx (receipt `contractAddress`).
    pub created_address: Option<String>,
    /// parser.py writes the receipt's `type` field into meta "status".
    pub tx_type: Option<Value>,
    /// [ext] account nonces before the tx (lower-case address -> nonce); lets the
    /// parser name the address of a CREATE that failed (struct logs show 0x0).
    pub nonces: HashMap<String, u64>,
    /// EVM version (fork, client) the trace ran under; filled by ot-fetch. With
    /// `ForkSource::Default` the parser detects it from the trace itself.
    pub evm: ot_core::EvmEnv,
    /// settings.toml `[runtime] LoggingUpperBound`.
    pub logging_upper_bound: i64,
    /// Add Rust-only keys and parse reverted txs (see DEVIATIONS.md).
    pub extended: bool,
}

impl Default for ParseCtx {
    fn default() -> Self {
        ParseCtx {
            selectors: HashMap::new(), abis: HashMap::new(), func_sig_maps: HashMap::new(),
            storage_mappings: HashMap::new(), vyper: HashSet::new(), created_address: None, tx_type: None, nonces: HashMap::new(), evm: ot_core::EvmEnv::default(),
            logging_upper_bound: 1000, extended: true,
        }
    }
}

impl ParseCtx {
    /// Output identical to the Python tool (no Rust-only keys).
    pub fn python_compat() -> Self { ParseCtx { extended: false, ..Default::default() } }

    /// funcSigMap for the local parser: `func_sig_maps`, else from `abis`.
    pub fn func_sig_map(&self, addr: &str) -> FuncSigMap {
        let a = addr.to_lowercase();
        if let Some(m) = self.func_sig_maps.get(&a) { return m.clone() }
        self.abi_func_sig_map(&a)
    }
    /// Python `CrawlEtherscan.Contract2funcSigMap2(addr)` from `abis`.
    pub fn abi_func_sig_map(&self, addr: &str) -> FuncSigMap {
        self.abis.get(&addr.to_lowercase()).map(contract2func_sig_map2).unwrap_or_default()
    }
}

/// Parse a transaction (Python `VmtraceParserGlobal().parseLogsGlobal`).
pub fn parse(meta: &TxMeta, trace: &Trace, ctx: &ParseCtx) -> Result<TraceTree> {
    engine::run(meta, trace, ctx, Mode::Global)
}

/// Python `TraceTree.decodeABIStorage(structLogs)`.
pub fn decode_abi_storage(tree: &mut TraceTree, trace: &Trace, ctx: &ParseCtx) {
    tree.decode_abi_storage(trace, ctx)
}

/// Python `str(x)` for JSON scalars (no quotes for strings).
pub(crate) fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        other => other.to_string(),
    }
}
