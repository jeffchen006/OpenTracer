//! Calls into ot-parser / ot-viz / ot-invariants. Kept in one file so API
//! changes of the other crates touch only this module.

use crate::app::App;
use crate::OutArgs;
use anyhow::Result;
use ot_core::{Trace, TraceTree, TxMeta};
use ot_fetch::HistorySource;
use ot_parser::ParseCtx;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

/// Every contract address in the tree (`info["addr"]`).
fn addresses(t: &TraceTree) -> BTreeSet<String> {
    let mut s = BTreeSet::new();
    t.walk(&mut |n, _| {
        if let Some(a) = n.get("addr").and_then(|a| a.as_str()) {
            s.insert(a.to_ascii_lowercase());
        }
    });
    s
}

/// ParseCtx with settings, receipt data and the ABIs of `addrs`
/// (etherScan.db first; Etherscan only when online and a key is set).
async fn ctx_for(app: &App, meta: &TxMeta, addrs: &BTreeSet<String>) -> ParseCtx {
    let mut ctx = ParseCtx::python_compat();
    ctx.logging_upper_bound = app.logging_upper_bound();
    if let Some(env) = app.evm.lock().unwrap().clone() {
        ctx.evm = env;
    }
    let es = app.etherscan();
    if let Some(db) = es.db.as_ref() {
        if let Ok(Some(r)) = db.lock().unwrap().load_transaction_receipt(&meta.hash) {
            if let Some(c) = r.get("contractAddress").and_then(|c| c.as_str()) {
                ctx.created_address = Some(c.to_ascii_lowercase());
            }
        }
    }
    for a in addrs {
        let abi = if app.offline {
            es.db.as_ref().and_then(|d| d.lock().unwrap().load_contract(a).ok().flatten()).and_then(|c| {
                c.get("ABI").and_then(|x| x.as_str()).and_then(|s| serde_json::from_str::<Value>(s).ok())
            })
        } else {
            es.contract2_abi(a).await.ok()
        };
        if let Some(abi) = abi.filter(|v| v.is_array()) {
            ctx.abis.insert(a.clone(), abi);
        }
        if let Some(m) = storage_mapping(app, a) {
            ctx.storage_mappings.insert(a.clone(), m);
        }
    }
    ctx
}

/// Python `analyzeOneTxGlobal(txHash, path)`: parse, then parse again with the ABIs of every callee.
pub async fn parse(app: &App, trace: &Trace, meta: &TxMeta) -> Result<TraceTree> {
    app.evm_env(meta, trace).await;
    let ctx0 = ctx_for(app, meta, &BTreeSet::new()).await;
    let first = ot_parser::parse(meta, trace, &ctx0)?;
    let addrs = addresses(&first);
    let ctx = ctx_for(app, meta, &addrs).await;
    ot_parser::parse(meta, trace, &ctx)
}

/// Python `metaTraceTree.decodeABIStorage(structLogs)`.
pub async fn decode(app: &App, tree: &mut TraceTree, trace: &Trace) -> Result<()> {
    let meta = TxMeta { hash: tree.get("txHash").and_then(|h| h.as_str()).unwrap_or("").into(), ..Default::default() };
    let ctx = ctx_for(app, &meta, &addresses(tree)).await;
    ot_parser::decode_abi_storage(tree, trace, &ctx);
    Ok(())
}

/// `trace` / `parse` output: text tree, optional JSON and HTML files.
pub async fn show(app: &App, trace: &Trace, meta: &TxMeta, out: &OutArgs) -> Result<()> {
    let mut tree = parse(app, trace, meta).await?;
    if out.decoded {
        decode(app, &mut tree, trace).await?;
    }
    if !out.quiet {
        let env = app.evm.lock().unwrap().clone();
        let s = if out.ansi { ot_viz::render_ansi_env(&tree, out.decoded, env.as_ref()) } else { ot_viz::render_text(&tree, out.decoded) };
        println!("{s}");
    }
    if let Some(p) = &out.json {
        let s = ot_parser::TraceTreeExt::to_json(&tree); // Python json.dumps format
        if p.as_os_str() == "-" { println!("{s}") } else { std::fs::write(p, s)? }
    }
    if let Some(p) = &out.html {
        let env = app.evm.lock().unwrap().clone();
        std::fs::write(p, ot_viz::render_html_env(&tree, Some(trace), env.as_ref()))?;
        eprintln!("wrote {}", p.display());
    }
    Ok(())
}

/// Locators l1 (deposit), l2 (invest), l3 (withdraw) as JSON lists.
#[derive(Default)]
pub struct Locators {
    pub l1: Vec<Value>,
    pub l2: Vec<Value>,
    pub l3: Vec<Value>,
}

/// Python `feature1()` locators (Punk_1 withdrawTo / withdrawToForge → USDC transfer).
pub fn feature1_locators() -> Locators {
    let l = |f: &str| {
        json!({"targetFunc": f, "type": "FUNCTION", "fromAddr": "0x3bc6aa2d25313ad794b2d67f83f21d341cc3f5fb",
               "funcAddress": "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", "name": "transfer", "position": 1})
    };
    Locators { l1: vec![], l2: vec![], l3: vec![l("withdrawTo"), l("withdrawToForge")] }
}

fn read_locators(p: Option<&Path>) -> Result<Locators> {
    let Some(p) = p else { return Ok(Locators::default()) };
    let v: Value = serde_json::from_slice(&std::fs::read(p)?)?;
    let g = |k: &str| v.get(k).and_then(|x| x.as_array()).cloned().unwrap_or_default();
    Ok(Locators { l1: g("l1"), l2: g("l2"), l3: g("l3") })
}

/// Python `collectTraceAndInvariants(contract, endBlock, l1, l2, l3)`.
pub async fn collect_trace_and_invariants(app: &App, contract: &str, end_block: u64, loc: Option<&Path>, src: HistorySource) -> Result<()> {
    let l = read_locators(loc)?;
    collect_trace_and_invariants_with(app, contract, end_block, l, src, false).await
}

/// Shared body of `feature1` (`feature1 = true`: no per-tx print, adds MoneyFlow) and `collectTraceAndInvariants`.
pub async fn collect_trace_and_invariants_with(
    app: &App,
    contract: &str,
    end_block: u64,
    loc: Locators,
    src: HistorySource,
    feature1: bool,
) -> Result<()> {
    crate::invariants::run(app, contract, end_block, loc, src, feature1).await
}

/// `staticAnalyzer/cache/<addr>_storageMapping.pickle` (JSON form; int slots become string keys).
pub fn storage_mapping(app: &App, addr: &str) -> Option<Value> {
    let p = app.root.join("staticAnalyzer/cache").join(format!("{}_storageMapping.pickle", addr.to_ascii_lowercase()));
    ot_fetch::compressor::read_pickle(p).ok()
}
