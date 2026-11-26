//! Port of `fetchPackage/fetchTrace.py` (`class fetcher`).

use crate::compressor::{read_compressed_json, write_compressed_json};
use crate::env::EnvInputs;
use crate::normalize::{trace_from_value, trace_from_value_client, trace_to_value, tx_meta_from_rpc, Dialect};
use crate::paths;
use crate::rpc::{RpcClient, RpcError};
use crate::settings::Settings;
use anyhow::{Context, Result};
use ot_core::{Client, Trace, TxMeta};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Node client flavour. Only changes the `debug_traceTransaction` config
/// object; all of them return the geth struct-logger format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NodeKind {
    /// Send the Python config; fall back to a minimal one if the node rejects it.
    #[default]
    Auto,
    Geth,
    Erigon,
    Reth,
    Anvil,
    Nethermind,
}

impl std::str::FromStr for NodeKind {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "auto" => NodeKind::Auto,
            "geth" => NodeKind::Geth,
            "erigon" => NodeKind::Erigon,
            "reth" => NodeKind::Reth,
            "anvil" | "foundry" | "hardhat" => NodeKind::Anvil,
            "nethermind" => NodeKind::Nethermind,
            o => anyhow::bail!("unknown node kind {o:?} (auto|geth|erigon|reth|anvil|nethermind)"),
        })
    }
}

impl NodeKind {
    /// `debug_traceTransaction` options. Python `debug_traceTransactionSettings`.
    pub fn trace_config(self) -> Value {
        match self {
            // geth, reth and anvil accept geth's struct-logger flags.
            NodeKind::Auto | NodeKind::Geth | NodeKind::Reth | NodeKind::Anvil => json!({
                "enableMemory": true,
                "disableMemory": false,
                "disableStack": false,
                "disableStorage": true,
                "enableReturnData": false,
            }),
            // erigon uses the old disable* flags and ignores enableMemory.
            NodeKind::Erigon => json!({"disableMemory": false, "disableStack": false, "disableStorage": true}),
            NodeKind::Nethermind => json!({"enableMemory": true, "disableStorage": true}),
        }
    }
}

/// Python `fetcher`: fetches `debug_traceTransaction` traces and cooks (prunes) them.
pub struct Fetcher {
    pub rpc: RpcClient,
    pub node: NodeKind,
    /// Repo root for cache paths (folder of `settings.toml`).
    pub root: PathBuf,
    /// Python `debug_traceTransactionSettings`.
    pub debug_trace_transaction_settings: Value,
}

impl Fetcher {
    /// Python `fetcher.__init__()`: uses `[settings] rpcProviders`.
    pub fn new(settings: &Settings) -> Self {
        Self::with_urls(settings.rpc_providers.clone(), settings.root.clone())
    }

    /// Use explicit RPC URLs (e.g. `--rpc http://127.0.0.1:8545` for a local node).
    pub fn with_urls(urls: Vec<String>, root: impl Into<PathBuf>) -> Self {
        let node = NodeKind::Auto;
        Fetcher { rpc: RpcClient::new(urls), node, root: root.into(), debug_trace_transaction_settings: node.trace_config() }
    }

    pub fn set_node_kind(&mut self, node: NodeKind) {
        self.node = node;
        self.debug_trace_transaction_settings = node.trace_config();
    }

    /// Raw `debug_traceTransaction` result, as the node sent it.
    pub async fn trace_transaction_raw(&self, tx_hash: &str) -> Result<Value> {
        Ok(self.trace_transaction_raw_traced(tx_hash).await?.0)
    }

    /// Raw result and the url of the provider that answered.
    pub async fn trace_transaction_raw_traced(&self, tx_hash: &str) -> Result<(Value, String)> {
        let r = self.rpc.call_traced("debug_traceTransaction", json!([tx_hash, self.debug_trace_transaction_settings])).await;
        match r {
            Err(e) if self.node == NodeKind::Auto && is_bad_params(&e) => {
                // Some clients reject unknown config fields: retry with the minimum.
                self.rpc.call_traced("debug_traceTransaction", json!([tx_hash, {"disableStorage": true}])).await
            }
            r => r,
        }
        .with_context(|| format!("debug_traceTransaction {tx_hash}"))
    }

    /// Client of a provider: `--node` when given, else from `web3_clientVersion`.
    async fn client_of(&self, url: &str) -> Client {
        match self.node {
            NodeKind::Geth => Client::Geth,
            NodeKind::Erigon => Client::Erigon,
            NodeKind::Reth => Client::Reth,
            NodeKind::Anvil => Client::Anvil,
            NodeKind::Nethermind => Client::Nethermind,
            NodeKind::Auto => self.rpc.provider_info(url).await.client(),
        }
    }

    /// Fetch one trace, normalize it for the node's dialect, cook it.
    pub async fn trace_transaction_dialect(&self, tx_hash: &str, full: bool) -> Result<(Trace, Dialect)> {
        let (raw, url) = self.trace_transaction_raw_traced(tx_hash).await?;
        let client = self.client_of(&url).await;
        let (t, d) = trace_from_value_client(&raw, client)?;
        Ok((self.cook_result(t, full), d))
    }

    /// Fetch and cook one trace. `full = true` keeps every field (Python `FullTrace`).
    pub async fn trace_transaction(&self, tx_hash: &str, full: bool) -> Result<Trace> {
        Ok(self.trace_transaction_dialect(tx_hash, full).await?.0)
    }

    /// Metadata plus EVM detection inputs from one provider: one batch for tx + receipt,
    /// then the block header (timestamp); chain id / client version are cached per provider.
    pub async fn tx_meta_env(&self, tx_hash: &str) -> Result<(TxMeta, EnvInputs)> {
        let url = self.rpc.get_url()?.to_string();
        let r = self
            .rpc
            .batch_requests_at(
                &url,
                &[
                    ("eth_getTransactionByHash".into(), json!([tx_hash])),
                    ("eth_getTransactionReceipt".into(), json!([tx_hash])),
                ],
            )
            .await?;
        if r[0].is_null() {
            anyhow::bail!("transaction {tx_hash} not found")
        }
        let meta = tx_meta_from_rpc(&r[0], Some(&r[1]).filter(|r| !r.is_null()))?;
        let env = self.env_inputs_at(&url, meta.block_number).await;
        Ok((meta, env))
    }

    /// EVM detection inputs for a block (any provider).
    pub async fn env_inputs(&self, block_number: u64) -> Result<EnvInputs> {
        let url = self.rpc.get_url()?.to_string();
        Ok(self.env_inputs_at(&url, block_number).await)
    }

    async fn env_inputs_at(&self, url: &str, block_number: u64) -> EnvInputs {
        let info = self.rpc.provider_info(url).await;
        let ts = self
            .rpc
            .call_at(url, "eth_getBlockByNumber", json!([format!("{block_number:#x}"), false]))
            .await
            .ok()
            .and_then(|b| b.get("timestamp").and_then(crate::normalize::as_u64));
        EnvInputs { chain_id: info.chain_id, block_number: Some(block_number), timestamp: ts, client_version: info.client_version }
    }

    /// Python `getTrace(Tx, FullTrace)`.
    pub async fn get_trace(&self, tx: &str, full_trace: bool) -> Result<Trace> {
        self.trace_transaction(tx, full_trace).await
    }

    /// Python `cookResult(result, FullTrace)`: prune each struct log, using the
    /// previous opcode at the same depth (pruning lives in `ot_tracker`).
    pub fn cook_result(&self, trace: Trace, full_trace: bool) -> Trace {
        cook_result(trace, full_trace)
    }

    /// Transaction metadata (`eth_getTransactionByHash` + receipt, one batch).
    pub async fn tx_meta(&self, tx_hash: &str) -> Result<TxMeta> {
        let r = self
            .rpc
            .batch_requests(&[
                ("eth_getTransactionByHash".into(), json!([tx_hash])),
                ("eth_getTransactionReceipt".into(), json!([tx_hash])),
            ])
            .await?;
        if r[0].is_null() {
            anyhow::bail!("transaction {tx_hash} not found")
        }
        tx_meta_from_rpc(&r[0], Some(&r[1]).filter(|r| !r.is_null()))
    }

    /// Batch of arbitrary calls (Python `batchRequests`).
    pub async fn batch(&self, calls: &[(String, Value)]) -> Result<Vec<Value>> {
        self.rpc.batch_requests(calls).await
    }

    /// Python `batchRequests(calls)`.
    pub async fn batch_requests(&self, calls: &[(String, Value)]) -> Result<Vec<Value>> {
        self.rpc.batch_requests(calls).await
    }

    /// Python `batch_getTrace(Txs, FullTrace)`.
    pub async fn batch_get_trace(&self, txs: &[String], full_trace: bool) -> Result<Vec<Trace>> {
        let calls: Vec<_> = txs
            .iter()
            .map(|t| ("debug_traceTransaction".to_string(), json!([t, self.debug_trace_transaction_settings])))
            .collect();
        let (res, url) = self.rpc.batch_requests_traced(&calls).await?;
        let client = self.client_of(&url).await;
        res.iter().map(|r| Ok(cook_result(trace_from_value_client(r, client)?.0, full_trace))).collect()
    }

    /// Python `batch_storeTrace` / `batch_storeTrace2` / `batch_storeTrace3`: fetch a batch, write each
    /// to `getPathFromCategoryTxHash(category, contract, tx)`.
    pub async fn batch_store_trace(&self, category: &str, contract: &str, txs: &[String], full_trace: bool) -> Result<()> {
        let traces = self.batch_get_trace(txs, full_trace).await?;
        for (t, tr) in txs.iter().zip(traces) {
            let p = paths::get_path_from_category_tx_hash(&self.root, category, contract, t);
            write_compressed_json(p, &trace_to_value(&tr))?;
        }
        Ok(())
    }

    /// Python `storeTrace(txHash, FullTrace)`: `<root>/Benchmarks_Traces/Txs/<tx>.json.gz`.
    pub async fn store_trace(&self, tx_hash: &str, full_trace: bool) -> Result<PathBuf> {
        let t = self.get_trace(tx_hash, full_trace).await?;
        let p = paths::store_trace_path(&self.root, tx_hash);
        write_compressed_json(&p, &trace_to_value(&t))?;
        Ok(p)
    }

    /// `main.py storeATrace(txHash)`: fetch into `<root>/cache/<tx>.json.gz` unless it exists.
    pub async fn store_a_trace(&self, tx_hash: &str) -> Result<PathBuf> {
        let p = paths::a_trace_path(&self.root, tx_hash);
        if !p.exists() {
            let t = self.get_trace(tx_hash, false).await?;
            write_compressed_json(&p, &trace_to_value(&t))?;
        }
        Ok(p)
    }

    /// `main.py readATrace(txHash)`: `None` when not cached.
    pub fn read_a_trace(&self, tx_hash: &str) -> Result<Option<Trace>> {
        read_a_trace(&self.root, tx_hash)
    }
}

/// `main.py readATrace(txHash)` without a fetcher.
pub fn read_a_trace(root: &Path, tx_hash: &str) -> Result<Option<Trace>> {
    let p = paths::a_trace_path(root, tx_hash);
    if !p.exists() {
        return Ok(None);
    }
    Ok(Some(trace_from_value(&read_compressed_json(&p)?)?))
}

/// Python `fetcher.cookResult(result, FullTrace)` (implemented in `ot_tracker`).
pub fn cook_result(trace: Trace, full_trace: bool) -> Trace {
    ot_tracker::cook_result(trace, full_trace)
}

fn is_bad_params(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<RpcError>().map_or(false, |r| {
            let m = r.message.to_ascii_lowercase();
            r.code == -32602 || m.contains("unknown field") || m.contains("invalid") && m.contains("param")
        })
    })
}
