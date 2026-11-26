//! Python-compatible classes: `VmtraceParser` (parser.py) and
//! `VmtraceParserGlobal` (parserGlobal.py). Network lookups of the Python
//! (QuickNode/Etherscan receipts, Analyzer ABIs) are replaced by
//! [`TxMeta`] and [`ParseCtx`] supplied by the caller (ot-fetch).

use anyhow::{bail, Result};
use ot_core::{Trace, TraceTree, TxMeta};
use serde_json::Value;
use std::path::Path;

use crate::engine::{run, Mode};
use crate::functions::{get_trace, FuncSigMap};
use crate::ParseCtx;

/// State that Python `setupGlobalState(txHash)` derives from the receipt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlobalState {
    pub input: String,
    pub origin: String,
    pub value: String,
    pub status: u64,
    pub msg_sender_stack: Vec<String>,
    pub contract_address_stack: Vec<String>,
    pub is_delegate_call_stack: Vec<bool>,
    pub create_contract: Option<String>,
}

fn setup(meta: &TxMeta, trace: &Trace, ctx: &ParseCtx) -> Result<GlobalState> {
    let origin = meta.from.to_lowercase();
    let (addr, create) = match (&meta.to, &ctx.created_address) {
        (Some(t), _) => (t.to_lowercase(), None),
        (None, Some(c)) => (c.to_lowercase(), Some(c.to_lowercase())),
        (None, None) => bail!("Error: both toAddress and interactContract are None"),
    };
    Ok(GlobalState {
        input: meta.input.clone(),
        origin: origin.clone(),
        value: meta.value.clone(),
        status: meta.status.unwrap_or(if trace.failed { 0 } else { 1 }),
        msg_sender_stack: vec![origin],
        contract_address_stack: vec![addr],
        is_delegate_call_stack: vec![false],
        create_contract: create,
    })
}

/// Python `VmtraceParserGlobal` (parserGlobal.py): the transaction explorer parser.
#[derive(Debug, Clone, Default)]
pub struct VmtraceParserGlobal {
    pub ctx: ParseCtx,
    /// Python `self.txHash`.
    pub tx_hash: Option<String>,
    /// Python `self.structLogs` (last parsed trace).
    pub trace: Option<Trace>,
}

impl VmtraceParserGlobal {
    /// Python `VmtraceParserGlobal()`; compat mode (no Rust-only keys).
    pub fn new() -> Self { Self { ctx: ParseCtx::python_compat(), ..Default::default() } }
    pub fn with_ctx(ctx: ParseCtx) -> Self { Self { ctx, ..Default::default() } }

    /// Python `setupGlobalState(txHash)`; the receipt is `meta`.
    pub fn setup_global_state(&self, meta: &TxMeta, trace: &Trace) -> Result<GlobalState> { setup(meta, trace, &self.ctx) }

    /// Python `parseLogsGlobal(contractAddress, txHash, trace)`. `contractAddress`
    /// is ignored like in Python (the target is tx.to).
    pub fn parse_logs_global(&mut self, meta: &TxMeta, trace: &Trace) -> Result<TraceTree> {
        self.tx_hash = Some(meta.hash.clone());
        let t = run(meta, trace, &self.ctx, Mode::Global)?;
        self.trace = Some(trace.clone());
        Ok(t)
    }
}

/// Python `analyzeOneTxGlobal(txHash, path, cache_path)` minus the cache write:
/// read a trace (.json or .json.gz) and parse it. Python returns None on any
/// error; we return the error.
pub fn analyze_one_tx_global(meta: &TxMeta, trace: &Trace, ctx: &ParseCtx) -> Result<TraceTree> {
    VmtraceParserGlobal::with_ctx(ctx.clone()).parse_logs_global(meta, trace)
}

/// Python `VmtraceParser` (parser.py): parse only the frames of one contract
/// (used by the invariant miner).
#[derive(Debug, Clone, Default)]
pub struct VmtraceParser {
    pub ctx: ParseCtx,
    /// Receipt for the tx being parsed (Python fetched it with `Tx2Details`).
    pub meta: Option<TxMeta>,
    pub contract_address: Option<String>,
    pub tx_hash: Option<String>,
    pub trace: Option<Trace>,
}

impl VmtraceParser {
    /// Python `VmtraceParser()`; compat mode.
    pub fn new() -> Self { Self { ctx: ParseCtx::python_compat(), ..Default::default() } }
    pub fn with_ctx(ctx: ParseCtx) -> Self { Self { ctx, ..Default::default() } }

    /// Python `setupGlobalState(txHash)`.
    pub fn setup_global_state(&self, meta: &TxMeta, trace: &Trace) -> Result<GlobalState> { setup(meta, trace, &self.ctx) }

    /// Python `parseLogs(contractAddress, txHash, trace)`. Set `self.meta` (the
    /// receipt) first, or use [`Self::parse_logs_meta`].
    pub fn parse_logs(&mut self, contract_address: &str, tx_hash: &str, trace: &Trace) -> Result<TraceTree> {
        let mut meta = self.meta.clone().unwrap_or_default();
        if meta.from.is_empty() { bail!("VmtraceParser.parse_logs: set .meta (tx receipt) first") }
        meta.hash = tx_hash.to_string();
        self.parse_logs_meta(contract_address, &meta, trace)
    }

    pub fn parse_logs_meta(&mut self, contract_address: &str, meta: &TxMeta, trace: &Trace) -> Result<TraceTree> {
        self.contract_address = Some(contract_address.to_lowercase());
        self.tx_hash = Some(meta.hash.clone());
        let t = run(meta, trace, &self.ctx, Mode::Local(contract_address.to_lowercase()))?;
        self.trace = Some(trace.clone());
        Ok(t)
    }

    /// Python `parseLogsJson(contractAddress, txHash, jsonFile)`.
    pub fn parse_logs_json(&mut self, contract_address: &str, tx_hash: &str, json_file: impl AsRef<Path>) -> Result<TraceTree> {
        let trace = get_trace(json_file)?;
        self.parse_logs(&contract_address.to_lowercase(), tx_hash, &trace)
    }

    /// Python `getFuncName(funcSigMapMap, currentContract, funcSelector)`.
    pub fn get_func_name(&self, map: &FuncSigMap, func_selector: &str) -> Option<String> {
        if map.is_empty() { return None }
        Some(map.get(func_selector).filter(|_| !func_selector.is_empty()).map(|s| s.0.clone()).unwrap_or_else(|| "fallback".into()))
    }

    /// Python `getFuncSpecs(funcSigMapMap, currentContract, funcSelector, calldata,
    /// memoryList, offset, length)` -> `(name, Ctypes, Cdecoded, Rtypes, Rdecoded)`.
    pub fn get_func_specs(&self, map: &FuncSigMap, func_selector: &str, calldata: &str,
                          ret: Option<(Option<&[String]>, &str, &str)>) -> [Value; 5] {
        crate::engine::get_func_specs_pub(map, func_selector, calldata, ret)
    }

    /// Python `track(contractAddress, traceTree, locator, trace)`: follow the
    /// value named by `locator` inside `trace_tree` via the ot-tracker data-flow
    /// engine. Returns the data sources found.
    #[cfg(feature = "tracking")]
    pub fn track(&self, contract_address: &str, trace_tree: &mut TraceTree, locator: &crate::locator::Locator,
                 trace: Option<&Trace>) -> Result<Vec<ot_tracker::DataSource>> {
        let Some(trace) = trace.or(self.trace.as_ref()) else { bail!("track: no trace") };
        crate::track::track(contract_address, trace_tree, locator, trace, !self.ctx.extended)
    }
}

/// Python `unifySelectors(accessList)`: lower-case every "Selector".
pub fn unify_selectors(access_list: &mut [serde_json::Map<String, Value>]) {
    for m in access_list {
        if let Some(Value::String(s)) = m.get_mut("Selector") { *s = s.to_lowercase() }
    }
}

/// Python `proxyMap` (parser.py): proxy -> implementation for benchmark contracts.
pub fn proxy_map() -> Vec<(&'static str, &'static str)> {
    vec![
        ("0xf0358e8c3cd5fa238a29301d0bea3d63a17bedbe", "0x9b3be0cc5dd26fd0254088d03d8206792715588b"),
        ("0x053c80ea73dc6941f518a68e2fc52ac45bde7c9c", "0x9b3be0cc5dd26fd0254088d03d8206792715588b"),
        ("0x2db6c82ce72c8d7d770ba1b5f5ed0b6e075066d6", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"),
        ("0x44fbebd2f576670a6c33f6fc0b00aa8c5753b322", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"),
        ("0x797aab1ce7c01eb727ab980762ba88e7133d2157", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"),
        ("0xe89a6d0509faf730bd707bf868d9a2a744a363c7", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"),
        ("0x8c3b7a4320ba70f8239f83770c4015b5bc4e6f91", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"),
        ("0x3a70dfa7d2262988064a2d051dd47521e43c9bdd", "0x5f890841f657d90e081babdb532a05996af79fe6"),
        ("0xd652c40fbb3f06d6b58cb9aa9cff063ee63d465d", "0x6523ac15ec152cb70a334230f6c5d62c5bd963f1"),
        ("0x26267e41ceca7c8e0f143554af707336f27fa051", "0xd77e28a1b9a9cfe1fc2eee70e391c05d25853cbf"),
        ("0xebe0d1cb6a0b8569929e062d67bfbc07608f0a47", "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9"),
        ("0xe097783483d1b7527152ef8b150b99b9b2700c8d", "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9"),
        ("0x8922c1147e141c055fddfc0ed5a119f3378c8ef8", "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9"),
        ("0x88a69b4e698a4b090df6cf5bd7b2d47325ad30a3", "0x15fda9f60310d09fea54e3c99d1197dff5107248"),
        ("0x051ebd717311350f1684f89335bed4abd083a2b6", "0x2bbd66fc4898242bdbd2583bbe1d76e8b8f71445"),
        ("0xc1e088fc1323b20bcbee9bd1b9fc9546db5624c5", "0xf480ee81a54e21be47aa02d0f9e29985bc7667c4"),
    ]
}

/// Python `furtherExpandable` (parser.py).
pub const FURTHER_EXPANDABLE: [&str; 1] = ["calculateSaleReturn"];


/// Python `analyzeOneTx(contract, Tx, path, depositLocators, investLocators,
/// withdrawLocators)` (parser.py) -> `(executionList, accessList, splitedTraceTree)`.
/// The trace and receipt are passed in instead of a file path. `ctx` should carry
/// `func_sig_maps`/`abis` (Python `Analyzer.contract2funcSigMap`).
#[cfg(feature = "tracking")]
#[allow(clippy::type_complexity)]
pub fn analyze_one_tx(
    contract: &str, meta: &TxMeta, trace: &Trace,
    deposit: &[Option<crate::Locator>], invest: &[Option<crate::Locator>], withdraw: &[Option<crate::Locator>],
    ctx: &ParseCtx,
) -> Result<(Vec<Vec<ot_tracker::DataSource>>, Vec<serde_json::Map<String, Value>>, Vec<TraceTree>)> {
    use crate::locator::SELFCALLVALUE;
    use crate::trace_tree::TraceTreeExt;
    use ot_tracker::{DataSource, Source};

    let tx = meta.hash.to_lowercase();
    if tx == "0x5282d512c2dafa117ca97f7d0fc052e2ac716b87c06113246a5e5a8cad67c156"
        || tx == "0x58c5eb412f4d0e88d32eba118e74efe438baaeec300d8c28a390e454af996afe" {
        return Ok((vec![], vec![], vec![]));
    }
    let mut contract = contract.to_lowercase();
    let mut proxy: Option<String> = None;
    if let Some((_, imp)) = proxy_map().into_iter().find(|(p, _)| *p == contract) {
        proxy = Some(contract.clone());
        contract = imp.to_string();
    }
    let groups = [deposit, invest, withdraw];
    let all: Vec<&crate::Locator> = groups.iter().flat_map(|g| g.iter().flatten()).collect();
    let target_funcs: Vec<String> = all.iter().filter_map(|l| l.target_func.clone()).collect();

    let mut p = VmtraceParser::with_ctx(ctx.clone());
    let parse_as = match &proxy {
        Some(px) if contract == "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754" => px.clone(),
        _ => contract.clone(),
    };
    let tree = p.parse_logs_meta(&parse_as, meta, trace)?;
    let mut split = tree.split_trace_tree(&contract, proxy.as_deref());

    let fsm = ctx.func_sig_map(&contract);
    let selectors: Vec<&String> = fsm.iter().filter(|(_, s)| target_funcs.contains(&s.0)).map(|(k, _)| k).collect();
    let trace_str = serde_json::to_string(trace)?;
    let finish = |split: &mut Vec<TraceTree>| -> Vec<serde_json::Map<String, Value>> {
        let mut acc: Vec<_> = split.iter().map(|t| t.info.clone()).collect();
        unify_selectors(&mut acc);
        for (t, a) in split.iter_mut().zip(&acc) { t.info = a.clone() } // Python mutates the shared dicts
        acc
    };
    if !selectors.iter().any(|s| trace_str.contains(s.as_str())) {
        let acc = finish(&mut split);
        return Ok((vec![], acc, split));
    }

    let mut execution: Vec<Vec<DataSource>> = vec![];
    let s = |t: &TraceTree, k: &str| t.info.get(k).and_then(Value::as_str).map(str::to_string);
    for t in split.iter_mut() {
        if s(t, "name").as_deref() == Some("fallback") && s(t, "Selector").as_deref() != Some("0x") {
            if let Some(spec) = s(t, "Selector").and_then(|x| fsm.get(&x.to_lowercase()).cloned()) {
                t.info.insert("name".into(), json_str(&spec.0));
            }
        }
        let name = s(t, "name").unwrap_or_default();
        if !(target_funcs.contains(&name) && s(t, "addr").map(|a| a.to_lowercase()) == Some(contract.clone())) { continue }
        for l in all.iter().filter(|l| l.target_func.as_deref() == Some(name.as_str())) {
            let mut dss = if l.r#type == SELFCALLVALUE {
                let mut d = DataSource::with(Source::Op("msg.value".into()));
                d.meta_data = t.info.clone();
                vec![d]
            } else {
                p.track(&contract, t, l, Some(trace))?
            };
            if dss.is_empty() { continue }
            for d in dss.iter_mut() {
                d.meta_data.insert("targetFunc".into(), json_str(&name));
                d.meta_data.insert("msg.sender".into(), t.info.get("msg.sender").cloned().unwrap_or(Value::Null));
                d.meta_data.insert("tx.origin".into(), tree.info.get("origin").cloned().unwrap_or(Value::Null));
                let kind = ["deposit", "invest", "withdraw"].iter().zip(groups.iter())
                    .find(|(_, g)| g.iter().flatten().any(|x| x.target_func.as_deref() == Some(name.as_str())))
                    .map(|(k, _)| *k);
                let Some(kind) = kind else { bail!("Error: targetFuncType not in dataSource.metaData") };
                d.meta_data.insert("targetFuncType".into(), json_str(kind));
                let drop: Vec<usize> = d.sources.iter().enumerate().filter_map(|(i, src)| match src {
                    Source::Func(m) if m.contains_key("Selector")
                        && m.get("name").and_then(Value::as_str).map_or(false, |n| FURTHER_EXPANDABLE.contains(&n)) => Some(i),
                    _ => None,
                }).collect();
                for i in drop.into_iter().rev() { d.sources.remove(i); d.children.remove(i); }
            }
            execution.push(dss);
        }
    }
    let acc = finish(&mut split);
    Ok((execution, acc, split))
}

fn json_str(s: &str) -> Value { Value::String(s.to_string()) }
