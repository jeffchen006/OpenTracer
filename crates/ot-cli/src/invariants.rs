//! `main.py` `feature1()` / `collectTraceAndInvariants()`: history -> traces ->
//! `analyzeOneTx` per tx -> cached pickles -> access-list / execution tables ->
//! the `infer*` functions of `constraintPackage` (ot-invariants).
//!
//! The three per-tx pickles hold real `trackerPackage.dataSource.dataSource` and
//! `parserPackage.traceTree.TraceTree` instances (see `ot_fetch::pyclass`), so
//! Python and Rust read each other's caches.

use crate::app::App;
use crate::glue::Locators;
use anyhow::{anyhow, Context, Result};
use ot_fetch::compressor::{read_list, read_pickle, write_pickle_py};
use ot_fetch::pyclass;
use ot_fetch::{paths, CrawlQuickNode, HistorySource};
use ot_invariants::{InvError, Services};
use ot_parser::{Locator, ParseCtx, TraceTreeExt};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::io::Write;

/// `exitFuncs` hard-coded in `main.py` for Punk_1 (used by both functions).
const EXIT_FUNCS: [&str; 3] = ["withdrawAllToForge", "withdrawTo", "withdrawToForge"];
/// `transferToken` of `feature1()` (USDC).
const TRANSFER_TOKEN: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

fn inv(e: InvError) -> anyhow::Error {
    anyhow!("{e}")
}

/// [`Services`] for the CLI: Etherscan / archive node / Python caches under the root.
pub struct CliServices<'a> {
    app: &'a App,
    qn: CrawlQuickNode,
    /// `CrawlQuickNode.cacheBalanceMapName` / `cacheBalanceMap`.
    balance_cache: RefCell<Option<(String, Option<Map<String, Value>>)>>,
}

impl<'a> CliServices<'a> {
    pub fn new(app: &'a App) -> Self {
        CliServices { app, qn: app.quicknode(), balance_cache: RefCell::new(None) }
    }
    fn err(e: anyhow::Error) -> InvError {
        InvError::Py { kind: "Exception", msg: format!("{e:#}") }
    }
    fn hex_int(v: &Value) -> Value {
        // eth_getBalance / eth_call result -> Python int (exact; decimal digits)
        let h = v.as_str().unwrap_or("0x0").trim_start_matches("0x");
        let n = num_bigint::BigUint::parse_bytes(if h.is_empty() { b"0" } else { h.as_bytes() }, 16).unwrap_or_default();
        serde_json::from_str(&n.to_string()).unwrap_or(Value::Null)
    }
}

impl Services for CliServices<'_> {
    fn contract2_abi(&self, c: &str) -> ot_invariants::Result<Value> {
        block_on(self.app.etherscan().contract2_abi(c)).map_err(Self::err)
    }
    fn tx2_details(&self, tx: &str) -> ot_invariants::Result<Value> {
        block_on(self.qn.tx2_details(tx)).map_err(Self::err)
    }
    fn tx2_block(&self, tx: &str) -> ot_invariants::Result<Value> {
        block_on(self.qn.tx2_block(tx)).map(Value::from).map_err(Self::err)
    }
    /// Python `CrawlQuickNode.TokenBalanceOf(address, contract, block)` incl. its prints.
    fn token_balance_of(&self, out: &mut dyn Write, token: &str, account: &str, block: &Value) -> ot_invariants::Result<Value> {
        let filename = format!("{token}_{account}");
        let mut cache = self.balance_cache.borrow_mut();
        if cache.as_ref().map(|c| &c.0) != Some(&filename) {
            let p = self.app.root.join("crawlPackage/cache/balances").join(format!("{filename}.pickle"));
            let m = read_pickle(p).ok().and_then(|v| v.as_object().cloned());
            writeln!(out, "{filename}")?;
            writeln!(out, "load balance map from file")?;
            *cache = Some((filename, m));
        }
        let key = block.to_string();
        if let Some(v) = cache.as_ref().and_then(|c| c.1.as_ref()).and_then(|m| m.get(&key)) {
            return Ok(v.clone());
        }
        writeln!(out, "querying rpc once")?;
        let b = block.as_u64().ok_or_else(|| Self::err(anyhow!("block is not an int")))?;
        let erc20 = |t: &str| block_on(self.qn.erc20_token_balance_of(t, account, b)).map(|v| Self::hex_int(&v)).map_err(Self::err);
        let bal = if token == "ether" || token.eq_ignore_ascii_case("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2") {
            let e = Self::hex_int(&block_on(self.qn.eth_balance_of(account, b)).map_err(Self::err)?);
            let w = erc20("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2")?;
            let sum = num_bigint::BigInt::parse_bytes(e.to_string().as_bytes(), 10).unwrap_or_default()
                + num_bigint::BigInt::parse_bytes(w.to_string().as_bytes(), 10).unwrap_or_default();
            serde_json::from_str(&sum.to_string()).unwrap_or(Value::Null)
        } else {
            erc20(token)?
        };
        if let Some((_, m)) = cache.as_mut() {
            m.get_or_insert_with(Map::new).insert(key, bal.clone());
        }
        Ok(bal)
    }
    /// Python `Analyzer().contract2funcSigMap(contract)`: `staticAnalyzer/cache/<addr>_funcSigMap.pickle`,
    /// else the Etherscan ABI (`Contract2funcSigMap2`). Unverified contracts: `{}`.
    fn contract2_func_sig_map(&self, c: &str) -> ot_invariants::Result<Value> {
        let p = self.app.root.join("staticAnalyzer/cache").join(format!("{}_funcSigMap.pickle", c.to_ascii_lowercase()));
        if let Ok(v) = read_pickle(&p) {
            return Ok(v);
        }
        let m = block_on(self.app.etherscan().contract2_func_sig_map2(c, None)).map_err(Self::err)?;
        Ok(Value::Object(m))
    }
    fn splited_trace_tree_exists(&self, c: &str) -> bool {
        self.app.root.join("cache").join(format!("{c}_SplitedTraceTree")).exists()
    }
    fn read_data_source(&self, path: &str) -> ot_invariants::Result<Value> {
        read_list(self.app.root.join("constraintPackage").join(path)).map(Value::Array).map_err(Self::err)
    }
    fn read_splited_trace_tree(&self, c: &str, tx: &str) -> ot_invariants::Result<Value> {
        read_list(paths::splited_trace_tree_path(&self.app.root, c, tx)).map(Value::Array).map_err(Self::err)
    }
}

fn locators(v: &[Value]) -> Result<Vec<Option<Locator>>> {
    v.iter().map(Locator::from_json).collect()
}

fn banner(out: &mut dyn Write, title: &str) -> Result<()> {
    writeln!(out, "=====================================================")?;
    writeln!(out, "{title}")?;
    writeln!(out, "=====================================================")?;
    Ok(())
}

/// `main.py reformatExecutionTable(executionTable)`.
pub fn reformat_execution_table(out: &mut dyn Write, table: &[(String, Vec<(String, Vec<Value>)>)]) -> Result<Value> {
    let mut new_table = vec![];
    for (contract, list) in table {
        let mut counter = 0;
        let mut new_list = vec![];
        for (tx, dss) in list {
            if dss.len() == 1 {
                new_list.push(json!([tx, dss[0]]));
            } else {
                if counter == 0 {
                    writeln!(out, "{contract} has one function call with several transfers")?;
                    counter = 1;
                }
                for d in dss {
                    new_list.push(json!([tx, d]));
                }
            }
        }
        new_table.push(json!([contract, new_list]));
    }
    Ok(Value::Array(new_table))
}

/// ParseCtx for `analyzeOneTx`: Python-compatible, ABIs of the target (and its
/// implementation), receipt `type` as `tx_type`.
async fn analysis_ctx(app: &App, contract: &str, tx: &str) -> ParseCtx {
    let mut ctx = ParseCtx::python_compat();
    ctx.logging_upper_bound = app.logging_upper_bound();
    let mut addrs = vec![contract.to_ascii_lowercase()];
    if let Some(i) = ot_invariants::services::proxy_lookup(&contract.to_ascii_lowercase()) {
        addrs.push(i.to_string());
    }
    for a in addrs {
        if let Ok(abi) = app.etherscan().contract2_abi(&a).await {
            if abi.is_array() {
                ctx.abis.insert(a.clone(), abi);
            }
        }
        if let Some(m) = crate::glue::storage_mapping(app, &a) {
            ctx.storage_mappings.insert(a, m);
        }
    }
    if let Some(db) = app.etherscan().db.as_ref() {
        if let Ok(Some(r)) = db.lock().unwrap().load_transaction_receipt(tx) {
            ctx.tx_type = r.get("type").cloned();
        }
    }
    ctx
}

/// Shared body of `feature1()` (`feature1 = true`) and `collectTraceAndInvariants()`.
pub async fn run(app: &App, contract: &str, end_block: u64, loc: Locators, src: HistorySource, feature1: bool) -> Result<()> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if !feature1 {
        app.change_logging_upper_bound(8)?;
    }
    // Step 1.1: Collect transactions
    let tx_hashes = app.history(contract, Some(end_block), None, src).await?;
    writeln!(out, "total transactions:  {}", tx_hashes.len())?;
    // Step 1.2: Download history transaction traces
    let mut path_list = vec![];
    for tx in &tx_hashes {
        path_list.push(app.store_a_trace(tx).await?);
    }
    // Step 2: Parse the transactions and Collect Invariant Related Data
    app.change_logging_upper_bound(8)?;
    let (l1, l2, l3) = (locators(&loc.l1)?, locators(&loc.l2)?, locators(&loc.l3)?);
    paths::set_up_directories(&app.root, contract)?;
    for (tx, path) in tx_hashes.iter().zip(&path_list) {
        if !feature1 {
            writeln!(out, "{tx}")?;
            out.flush()?;
        }
        let trace = ot_fetch::trace_from_value(&ot_fetch::read_compressed_json(path)?)?;
        let meta = app.load_meta(tx, None).await?;
        let mut ctx = analysis_ctx(app, contract, tx).await;
        ctx.evm = app.evm_env(&meta, &trace).await;
        let (data_sources, access_list, splited) = ot_parser::analyze_one_tx(contract, &meta, &trace, &l1, &l2, &l3, &ctx)
            .with_context(|| format!("Some error happened when analyzing tx: {tx} path: {}", path.display()))?;
        // Real Python class instances (TraceTree, dataSource), as main.py pickles them.
        let ds: Vec<Vec<Value>> = data_sources.iter().map(|l| l.iter().map(|d| d.to_dict()).collect()).collect();
        write_pickle_py(paths::data_source_path(&app.root, contract, tx), &pyclass::data_source_map_list(&ds))?;
        let al: Vec<Value> = access_list.into_iter().map(Value::Object).collect();
        write_pickle_py(paths::access_list_path(&app.root, contract, tx), &pyclass::access_list(&al))?;
        let st: Vec<Value> = splited.iter().map(|t| t.to_dict()).collect();
        write_pickle_py(paths::splited_trace_tree_path(&app.root, contract, tx), &pyclass::splited_trace_tree(&st))?;
    }

    // Here we use 70% of the data as training data, same as in Trace2Inv Paper
    let training = (app.settings.training_set_ratio * tx_hashes.len() as f64) as usize;
    let mut accesslist_list = vec![];
    for tx in &tx_hashes {
        let al = read_list(paths::access_list_path(&app.root, contract, tx))?;
        if !al.is_empty() {
            accesslist_list.push(json!([tx, al]));
        }
        if al.len() == 1 && al[0].as_array().map_or(false, |a| a.is_empty()) {
            writeln!(out, "no access for tx:  {tx}")?;
        }
    }
    let accesslist_table = json!([[contract, accesslist_list]]);
    let mut execution_list = vec![];
    for tx in tx_hashes.iter().take(training) {
        let el = read_list(paths::data_source_path(&app.root, contract, tx))?;
        if let Some(Value::Array(first)) = el.first() {
            for e in first {
                execution_list.push((tx.clone(), e.as_array().cloned().unwrap_or_else(|| vec![e.clone()])));
            }
        }
    }
    let execution_table = vec![(contract.to_string(), execution_list)];

    let svc = CliServices::new(app);
    let enter: [&str; 0] = [];
    banner(&mut out, "=============== Access Control ======================")?;
    ot_invariants::infer_access_control(&mut out, &svc, &accesslist_table).map_err(inv)?;
    banner(&mut out, "=================== Time Locks ======================")?;
    ot_invariants::infer_time_locks(&mut out, &svc, &accesslist_table, &enter, &EXIT_FUNCS).map_err(inv)?;
    banner(&mut out, "=================== Gas Control =====================")?;
    ot_invariants::infer_gas_control(&mut out, &svc, &accesslist_table).map_err(inv)?;
    banner(&mut out, "=================== Re-entrancy =====================")?;
    ot_invariants::infer_reentrancy(&mut out, &svc, &accesslist_table, &enter, &EXIT_FUNCS).map_err(inv)?;
    banner(&mut out, "================ Special Storage ====================")?;
    ot_invariants::infer_special_storage(&mut out, &svc, &accesslist_table).map_err(inv)?;
    let execution_table = reformat_execution_table(&mut out, &execution_table)?;
    banner(&mut out, "=================== DataFlow ========================")?;
    ot_invariants::infer_data_flows(&mut out, &svc, &execution_table, &enter, &EXIT_FUNCS).map_err(inv)?;
    if feature1 {
        banner(&mut out, "=================== MoneyFlow =======================")?;
        ot_invariants::infer_money_flows(&mut out, &svc, &execution_table, contract, TRANSFER_TOKEN).map_err(inv)?;
    }
    out.flush()?;
    Ok(())
}
