//! Shared CLI state: settings, cache root, fetchers, trace/meta resolution.

use crate::Cli;
use anyhow::{bail, Context, Result};
use ot_core::{Trace, TxMeta};
use ot_fetch::{compressor, normalize, paths, Crawler, Etherscan, Fetcher, HistorySource, NodeKind, Settings};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use ot_core::{EvmEnv, Fork};
use ot_fetch::EnvInputs;

pub struct App {
    pub settings: Settings,
    /// Folder of settings.toml (Python repo root): caches live here.
    pub root: PathBuf,
    pub rpc: Vec<String>,
    pub node: NodeKind,
    pub offline: bool,
    /// `--evm-version`, else `[settings] evmVersion`; `None` = detect.
    pub evm_override: Option<Fork>,
    pub show_evm: bool,
    /// EvmEnv of the transaction being parsed (set by `evm_env`).
    pub evm: Mutex<Option<EvmEnv>>,
    etherscan: OnceLock<Etherscan>,
}

impl App {
    pub fn new(cli: &Cli) -> Result<Self> {
        let settings = match &cli.settings {
            Some(p) => Settings::load(p)?,
            None => match Settings::find() {
                Ok(p) => Settings::load(p)?,
                // No settings.toml: offline use still works (root = current dir).
                Err(_) => {
                    let mut s = Settings::parse("")?;
                    s.root = std::env::current_dir()?;
                    s.path = PathBuf::new();
                    s
                }
            },
        };
        let root = settings.root.clone();
        let evm_override = match cli.evm_version.as_deref().map(str::trim) {
            None => settings.evm_version,
            Some(v) if v.eq_ignore_ascii_case("auto") => None,
            Some(v) => Some(v.parse::<Fork>().map_err(|e| anyhow::anyhow!("--evm-version: {e}"))?),
        };
        Ok(App {
            settings,
            root,
            rpc: cli.rpc.clone(),
            node: cli.node,
            offline: cli.offline,
            evm_override,
            show_evm: cli.show_evm,
            evm: Mutex::new(None),
            etherscan: OnceLock::new(),
        })
    }

    pub fn fetcher(&self) -> Result<Fetcher> {
        if self.offline {
            bail!("--offline: network access needed (trace or metadata not in the cache)")
        }
        let urls = if self.rpc.is_empty() { self.settings.rpc_providers.clone() } else { self.rpc.clone() };
        let mut f = Fetcher::with_urls(urls, &self.root);
        f.set_node_kind(self.node);
        Ok(f)
    }

    pub fn etherscan(&self) -> &Etherscan {
        self.etherscan.get_or_init(|| Etherscan::new(&self.settings))
    }

    /// Archive-node URLs: `--rpc` when given, else `ethArchives` then `rpcProviders`
    /// (retries rotate, so a dead archive falls back to the trace providers).
    pub fn archive_urls(&self) -> Vec<String> {
        if !self.rpc.is_empty() {
            return self.rpc.clone();
        }
        let mut v = self.settings.eth_archives.clone();
        for u in &self.settings.rpc_providers {
            if !v.contains(u) {
                v.push(u.clone());
            }
        }
        v
    }

    /// Python `CrawlQuickNode()` over [`Self::archive_urls`].
    pub fn quicknode(&self) -> ot_fetch::CrawlQuickNode {
        ot_fetch::CrawlQuickNode::with_urls(self.archive_urls(), self.root.clone())
    }

    pub fn crawler(&self, src: HistorySource) -> Result<Crawler> {
        if self.offline {
            bail!("--offline: history needs the network")
        }
        let mut c = Crawler::new(&self.settings);
        c.crawl_quicknode = self.quicknode();
        c.source = src;
        Ok(c)
    }

    /// Python `tomlHandler.changeLoggingUpperBound(value)` (writes settings.toml only on change).
    pub fn change_logging_upper_bound(&self, v: i64) -> Result<()> {
        if self.settings.logging_upper_bound != v && self.settings.path.is_file() {
            let mut s = self.settings.clone();
            s.change_logging_upper_bound(v)?;
        }
        Ok(())
    }

    pub fn logging_upper_bound(&self) -> i64 {
        // Re-read: Python functions read settings.toml at call time.
        Settings::load(&self.settings.path).map(|s| s.logging_upper_bound).unwrap_or(self.settings.logging_upper_bound)
    }

    /// `main.py storeATrace(txHash)`.
    pub async fn store_a_trace(&self, tx: &str) -> Result<PathBuf> {
        let p = paths::a_trace_path(&self.root, tx);
        if p.exists() {
            return Ok(p);
        }
        self.fetcher()?.store_a_trace(tx).await
    }

    /// Trace from `file`, else `cache/<tx>.json.gz`, else fetch (and cache, unless `full`).
    pub async fn load_trace(&self, tx: &str, file: Option<&Path>, full: bool) -> Result<Trace> {
        if let Some(f) = file {
            return normalize::read_trace_file(f);
        }
        if full {
            return self.fetcher()?.trace_transaction(tx, true).await;
        }
        let p = self.store_a_trace(tx).await?;
        normalize::trace_from_value(&compressor::read_compressed_json(&p)?)
    }

    /// `fetch` subcommand.
    pub async fn fetch(&self, tx: &str, out: Option<PathBuf>, full: bool) -> Result<PathBuf> {
        let Some(out) = out else {
            if full {
                let t = self.fetcher()?.trace_transaction(tx, true).await?;
                let p = paths::a_trace_path(&self.root, tx);
                compressor::write_compressed_json(&p, &normalize::trace_to_value(&t))?;
                return Ok(p);
            }
            return self.store_a_trace(tx).await;
        };
        let t = self.fetcher()?.trace_transaction(tx, full).await?;
        let v = normalize::trace_to_value(&t);
        if out.to_string_lossy().ends_with(".gz") {
            compressor::write_compressed_json(&out, &v)?;
        } else {
            std::fs::write(&out, serde_json::to_vec(&v)?)?;
        }
        Ok(out)
    }

    fn meta_sidecar(&self, tx: &str) -> PathBuf {
        self.root.join("cache").join(format!("{tx}.meta.json"))
    }

    /// TxMeta from `file`, else `cache/<tx>.meta.json`, else RPC, else etherScan.db / Etherscan.
    /// A fetched meta is saved to `cache/<tx>.meta.json` so later runs work offline.
    pub async fn load_meta(&self, tx: &str, file: Option<&Path>) -> Result<TxMeta> {
        if let Some(f) = file {
            return normalize::read_tx_meta_file(f);
        }
        let side = self.meta_sidecar(tx);
        if side.is_file() {
            return normalize::read_tx_meta_file(&side);
        }
        let mut meta = None;
        let mut errs = vec![];
        if !self.offline {
            match self.fetcher() {
                Ok(f) if !f.rpc.urls.is_empty() => match f.tx_meta_env(tx).await {
                    Ok((m, env)) => {
                        self.save_env(tx, &env);
                        meta = Some(m)
                    }
                    Err(e) => errs.push(format!("rpc: {e:#}")),
                },
                _ => {}
            }
        }
        if meta.is_none() {
            match self.meta_from_etherscan(tx).await {
                Ok(m) => meta = Some(m),
                Err(e) => errs.push(format!("etherscan: {e:#}")),
            }
        }
        let meta = meta.with_context(|| format!("no metadata for {tx} (pass --meta F): {}", errs.join("; ")))?;
        if let Some(p) = side.parent() {
            std::fs::create_dir_all(p).ok();
        }
        std::fs::write(&side, serde_json::to_vec_pretty(&meta)?).ok();
        Ok(meta)
    }

    fn env_sidecar(&self, tx: &str) -> PathBuf {
        self.root.join("cache").join(format!("{tx}.env.json"))
    }

    fn save_env(&self, tx: &str, env: &EnvInputs) {
        let p = self.env_sidecar(tx);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).ok();
        }
        if let Ok(b) = serde_json::to_vec_pretty(env) {
            std::fs::write(p, b).ok();
        }
    }

    /// Detection inputs: `cache/<tx>.env.json`, else the RPC provider (saved), else
    /// what the metadata gives (block number; chain 1 when it came from etherScan.db).
    async fn env_inputs(&self, meta: &TxMeta) -> EnvInputs {
        let side = self.env_sidecar(&meta.hash);
        if let Some(e) = std::fs::read(&side).ok().and_then(|b| serde_json::from_slice::<EnvInputs>(&b).ok()) {
            return e;
        }
        let block = Some(meta.block_number).filter(|&b| b > 0);
        if let (Some(b), Ok(f)) = (block, self.fetcher()) {
            if !f.rpc.urls.is_empty() {
                if let Ok(e) = f.env_inputs(b).await {
                    self.save_env(&meta.hash, &e);
                    return e;
                }
            }
        }
        // Python caches are mainnet (Etherscan chainid=1): use that when the receipt is in etherScan.db.
        let in_db = self
            .etherscan()
            .db
            .as_ref()
            .and_then(|d| d.lock().unwrap().load_transaction_receipt(&meta.hash).ok().flatten())
            .is_some();
        EnvInputs { chain_id: in_db.then_some(self.etherscan().chain_id), block_number: block, ..Default::default() }
    }

    /// Detect the EVM version of a transaction, report it on stderr (and stdout with
    /// `--show-evm`), and remember it for the parser.
    pub async fn evm_env(&self, meta: &TxMeta, trace: &Trace) -> EvmEnv {
        let env = self.env_inputs(meta).await.detect(self.evm_override, Some(trace));
        let line = ot_fetch::env::describe(&env);
        eprintln!("{line}");
        for w in &env.warnings {
            eprintln!("warning: {w}");
        }
        if self.show_evm {
            println!("{}", ot_viz::env_badge(&env));
        }
        *self.evm.lock().unwrap() = Some(env.clone());
        env
    }

    /// Python `setupGlobalState`: `Tx2Receipt` + `Tx2Receipt2` (cached in etherScan.db).
    async fn meta_from_etherscan(&self, tx: &str) -> Result<TxMeta> {
        let es = self.etherscan();
        let cached = es.db.as_ref().and_then(|d| d.lock().unwrap().load_transaction_receipt(tx).ok().flatten());
        let receipt = match cached {
            Some(r) => r,
            None if self.offline => bail!("{tx} not in etherScan.db"),
            None => es.tx2_receipt(tx).await?,
        };
        let complete = |r: &Value| !r.get("input").map_or(true, Value::is_null) && !r.get("value").map_or(true, Value::is_null);
        let mut r = receipt.clone();
        if !complete(&r) {
            if self.offline {
                bail!("{tx}: input/value not in etherScan.db")
            }
            let t = es.tx2_receipt2(tx).await?;
            for (k, v) in t.as_object().into_iter().flatten() {
                if r.get(k).map_or(true, Value::is_null) {
                    r[k] = v.clone();
                }
            }
        }
        if r.get("hash").is_none() {
            r["hash"] = r.get("transactionHash").cloned().unwrap_or(Value::String(tx.into()));
        }
        normalize::tx_meta_from_rpc(&r, Some(&receipt))
    }

    /// Python `collectTransactionHistory(contractAddress, endBlock)`.
    pub async fn history(&self, contract: &str, end_block: Option<u64>, max_txs: Option<usize>, src: HistorySource) -> Result<Vec<String>> {
        let c = self.crawler(src)?;
        c.contract2_tx_history(contract, end_block.unwrap_or(999_999_999_999_999), max_txs).await
    }
}
