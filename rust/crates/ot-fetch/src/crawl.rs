//! Ports of `crawlPackage/crawlQuicknode.py` (`CrawlQuickNode`, archive-node RPC),
//! `crawlPackage/crawlTrueBlocks.py` (`CrawlTrueBlocks`, `chifra` CLI) and
//! `crawlPackage/crawl.py` (`Crawler`).

use crate::compressor::{read_pickle, write_pickle};
use crate::etherscan::Etherscan;
use crate::normalize::as_u64;
use crate::paths;
use crate::rpc::RpcClient;
use crate::settings::Settings;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

/// Python `CrawlQuickNode`: queries `[settings] ethArchives`.
pub struct CrawlQuickNode {
    pub rpc: RpcClient,
    pub root: PathBuf,
}

impl CrawlQuickNode {
    pub fn new(settings: &Settings) -> Self {
        CrawlQuickNode { rpc: RpcClient::new(settings.eth_archives.clone()), root: settings.root.clone() }
    }
    pub fn with_urls(urls: Vec<String>, root: PathBuf) -> Self {
        CrawlQuickNode { rpc: RpcClient::new(urls), root }
    }

    /// Python `Tx2Receipt(Tx)`.
    pub async fn tx2_receipt(&self, tx: &str) -> Result<Value> {
        let r = self.rpc.call("eth_getTransactionReceipt", json!([tx])).await?;
        if r.is_null() { bail!("receipt of {tx} not found") }
        Ok(r)
    }

    /// Python `Tx2Details(Tx)`: `{contractAddress, from, to, status (= type, as Python), gasUsed}`.
    pub async fn tx2_details(&self, tx: &str) -> Result<Value> {
        let r = self.tx2_receipt(tx).await?;
        let g = |k: &str| r.get(k).cloned().unwrap_or(Value::Null);
        Ok(json!({"contractAddress": g("contractAddress"), "from": g("from"), "to": g("to"), "status": g("type"), "gasUsed": g("gasUsed")}))
    }

    /// Python `Tx2Block(Tx)`.
    pub async fn tx2_block(&self, tx: &str) -> Result<u64> {
        self.tx2_receipt(tx).await?.get("blockNumber").and_then(as_u64).context("no blockNumber")
    }

    /// Python `ContractTx2Block(contract, Tx)`.
    pub async fn contract_tx2_block(&self, _contract: &str, tx: &str) -> Result<u64> { self.tx2_block(tx).await }

    /// Python `Tx2BlockIndex(Tx)`.
    pub async fn tx2_block_index(&self, tx: &str) -> Result<u64> {
        self.tx2_receipt(tx).await?.get("transactionIndex").and_then(as_u64).context("no transactionIndex")
    }

    /// Python `BlockIndex2TxGasUsed(block, blockIndex)` → `(hash, gas)` (gas limit, as Python).
    pub async fn block_index2_tx_gas_used(&self, block: u64, block_index: u64) -> Result<(String, u64)> {
        let t = self.rpc.call("eth_getTransactionByBlockNumberAndIndex", json!([format!("{block:#x}"), format!("{block_index:#x}")])).await?;
        let h = t.get("hash").and_then(|x| x.as_str()).context("no tx at block/index")?.to_string();
        Ok((h, t.get("gas").and_then(as_u64).unwrap_or(0)))
    }

    /// Python `BlockIndex2Tx(block, blockIndex)`.
    pub async fn block_index2_tx(&self, block: u64, block_index: u64) -> Result<String> {
        Ok(self.block_index2_tx_gas_used(block, block_index).await?.0)
    }

    /// Python `batchRequests(calls)`.
    pub async fn batch_requests(&self, calls: &[(String, Value)]) -> Result<Vec<Value>> { self.rpc.batch_requests(calls).await }

    /// Python `batch_BlockIndex2Tx(BlockIndexPairs)`.
    pub async fn batch_block_index2_tx(&self, pairs: &[(u64, u64)]) -> Result<Vec<String>> {
        let calls: Vec<_> = pairs
            .iter()
            .map(|(b, i)| ("eth_getTransactionByBlockNumberAndIndex".to_string(), json!([format!("{b:#x}"), format!("{i:#x}")])))
            .collect();
        self.rpc
            .batch_requests(&calls)
            .await?
            .iter()
            .map(|v| v.get("hash").and_then(|h| h.as_str()).map(String::from).ok_or_else(|| anyhow!("missing tx hash in batch reply")))
            .collect()
    }

    /// Python `batch_Blocks2Receipts(blocks)` (blocks with full transactions).
    pub async fn batch_blocks2_receipts(&self, blocks: &[u64]) -> Result<Vec<Value>> {
        let calls: Vec<_> = blocks.iter().map(|b| ("eth_getBlockByNumber".to_string(), json!([format!("{b:#x}"), true]))).collect();
        self.rpc.batch_requests(&calls).await
    }

    /// Python `Tx2GasUsed(Tx)` (returns `cumulativeGasUsed`, as Python).
    pub async fn tx2_gas_used(&self, tx: &str) -> Result<u64> {
        self.tx2_receipt(tx).await?.get("cumulativeGasUsed").and_then(as_u64).context("no cumulativeGasUsed")
    }

    /// Python `Txs2GasUsed(Txs)`.
    pub async fn txs2_gas_used(&self, txs: &[String]) -> Result<Vec<u64>> {
        let mut out = vec![];
        for t in txs { out.push(self.tx2_gas_used(t).await?) }
        Ok(out)
    }

    /// Python `Block2Receipt(block)`; cache `crawlPackage/cache/blocks/<block>_Receipt.pickle`.
    pub async fn block2_receipt(&self, block: u64) -> Result<Value> {
        let p = paths::crawl_object_path(&self.root, &format!("blocks/{block}_Receipt"));
        if let Ok(v) = read_pickle(&p) { return Ok(v) }
        let v = self.rpc.call("eth_getBlockByNumber", json!([format!("{block:#x}"), false])).await?;
        write_pickle(&p, &v).ok();
        Ok(v)
    }

    /// Python `Block2Txs(block)`.
    pub async fn block2_txs(&self, block: u64) -> Result<Vec<String>> {
        let r = self.block2_receipt(block).await?;
        Ok(r.get("transactions")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str().or_else(|| t.get("hash").and_then(|h| h.as_str())).map(String::from)).collect())
            .unwrap_or_default())
    }

    /// Python `ETHBalanceOf(address, block)`.
    pub async fn eth_balance_of(&self, address: &str, block: u64) -> Result<Value> {
        self.rpc.call("eth_getBalance", json!([address, format!("{block:#x}")])).await
    }

    /// Python `ERC20TokenBalanceOf(erc20, contract, block)`: `balanceOf(contract)` via `eth_call`.
    pub async fn erc20_token_balance_of(&self, erc20: &str, contract: &str, block: u64) -> Result<Value> {
        let data = format!("0x70a08231{:0>64}", contract.trim_start_matches("0x").to_ascii_lowercase());
        self.rpc.call("eth_call", json!([{"to": erc20, "data": data}, format!("{block:#x}")])).await
    }
}

/// Python `CrawlTrueBlocks`: wraps the `chifra` CLI.
#[derive(Default)]
pub struct CrawlTrueBlocks {
    /// Program name (default `chifra`).
    pub chifra: Option<String>,
}

impl CrawlTrueBlocks {
    fn run(&self, args: &[&str]) -> Result<Value> {
        let prog = self.chifra.clone().unwrap_or_else(|| "chifra".into());
        let out = std::process::Command::new(&prog)
            .args(args)
            .output()
            .with_context(|| format!("run `{prog}` (TrueBlocks); install it or use the Etherscan history source"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        serde_json::from_str(&text).with_context(|| format!("`{prog} {}`: output is not JSON", args.join(" ")))
    }

    /// Is `chifra` on PATH?
    pub fn available(&self) -> bool {
        let prog = self.chifra.clone().unwrap_or_else(|| "chifra".into());
        std::process::Command::new(prog).arg("--version").output().is_ok()
    }

    /// Python `Block2Txs(block)`.
    pub fn block2_txs(&self, block: u64) -> Result<Vec<String>> {
        let v = self.run(&["blocks", "-e", &block.to_string()])?;
        Ok(v["data"][0]["tx_hashes"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect())
    }

    /// Python `BlockIndex2TxHash(block, blockIndex)`.
    pub fn block_index2_tx_hash(&self, block: u64, block_index: usize) -> Result<String> {
        self.block2_txs(block)?.get(block_index).cloned().context("block index out of range")
    }

    /// Python `Contract2TxHistoryBlockIndex(contractAddress)`: `[(block, index)]` from `chifra list`.
    pub fn contract2_tx_history_block_index(&self, contract_address: &str) -> Result<Vec<(u64, u64)>> {
        self.contract2_tx_history_warm_up(contract_address);
        let v = self.run(&["list", "--fmt", "json", contract_address])?;
        Ok(v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| (d.get("blockNumber").and_then(as_u64).unwrap_or(0), d.get("transactionIndex").and_then(as_u64).unwrap_or(0)))
            .collect())
    }

    /// Python `Contract2TxHistoryWarmUp(contractAddress)`.
    pub fn contract2_tx_history_warm_up(&self, contract_address: &str) {
        let _ = self.run(&["list", "--fmt", "json", contract_address]);
    }
}

/// Where `Crawler` gets a contract's transaction list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistorySource {
    /// TrueBlocks when `chifra` is installed, else Etherscan.
    #[default]
    Auto,
    TrueBlocks,
    Etherscan,
}

/// Python `Crawler`.
pub struct Crawler {
    pub crawl_etherscan: Etherscan,
    pub crawl_quicknode: CrawlQuickNode,
    pub crawl_true_blocks: CrawlTrueBlocks,
    pub source: HistorySource,
    /// Python `batchSize = 1000` for `batch_BlockIndex2Tx`.
    pub batch_size: usize,
}

impl Crawler {
    pub fn new(settings: &Settings) -> Self {
        Crawler {
            crawl_etherscan: Etherscan::new(settings),
            crawl_quicknode: CrawlQuickNode::new(settings),
            crawl_true_blocks: CrawlTrueBlocks::default(),
            source: HistorySource::Auto,
            batch_size: 1000,
        }
    }

    fn use_trueblocks(&self) -> bool {
        match self.source {
            HistorySource::TrueBlocks => true,
            HistorySource::Etherscan => false,
            HistorySource::Auto => self.crawl_true_blocks.available(),
        }
    }

    /// Python `Contract2TxHistoryBlockIndex(contractAddress, endBlock, maxTxs)`.
    pub async fn contract2_tx_history_block_index(&self, contract: &str, end_block: u64, max_txs: Option<usize>) -> Result<Vec<(u64, u64)>> {
        let all = if self.use_trueblocks() {
            self.crawl_true_blocks.contract2_tx_history_block_index(contract)?
        } else {
            self.crawl_etherscan.tx_history(&contract.to_ascii_lowercase(), Some(end_block)).await?.into_iter().map(|(b, i, _)| (b, i)).collect()
        };
        // Python keeps everything up to the last entry with block <= endBlock.
        let index = all.iter().rposition(|(b, _)| *b <= end_block).unwrap_or(0);
        let mut end = if all.is_empty() { 0 } else { index + 1 };
        if let Some(m) = max_txs { end = end.min(m) }
        Ok(all[..end].to_vec())
    }

    /// Python `Contract2TxHistory(contractAddress, endBlock, maxTxs)`: tx hashes from deploy to `endBlock`.
    pub async fn contract2_tx_history(&self, contract: &str, end_block: u64, max_txs: Option<usize>) -> Result<Vec<String>> {
        if !self.use_trueblocks() {
            // Etherscan already gives the hashes; skip the archive-node round trip.
            let mut h = self.crawl_etherscan.tx_history(&contract.to_ascii_lowercase(), Some(end_block)).await?;
            h.retain(|(b, _, _)| *b <= end_block);
            if let Some(m) = max_txs { h.truncate(m) }
            return Ok(h.into_iter().map(|(_, _, x)| x).collect());
        }
        let mut idx = self.contract2_tx_history_block_index(contract, end_block, max_txs).await?;
        let mut seen = std::collections::HashSet::new();
        idx.retain(|p| seen.insert(*p));
        self.block_indexes2_txs(&idx).await
    }

    /// Python `blockIndexes2Txs(HistoryBlockIndex)`: batches of `batch_size`, retried.
    pub async fn block_indexes2_txs(&self, idx: &[(u64, u64)]) -> Result<Vec<String>> {
        let mut out = vec![];
        for (k, chunk) in idx.chunks(self.batch_size.max(1)).enumerate() {
            let mut tries = 0;
            loop {
                match self.crawl_quicknode.batch_block_index2_tx(chunk).await {
                    Ok(t) => { out.extend(t); break }
                    Err(e) if tries < 10 => { tries += 1; eprintln!("retry batch {k}: {e}"); tokio::time::sleep(std::time::Duration::from_secs(tries)).await }
                    Err(e) => return Err(e),
                }
            }
            if out.len() < idx.len() {
                println!("start: {} end: {}", k * self.batch_size, out.len());
            }
        }
        Ok(out)
    }

    /// Python `Contract2TxHistoryRankedbyGasUsed(contractAddress, endBlock)`: `(hash, gas)` sorted desc.
    pub async fn contract2_tx_history_rankedby_gas_used(&self, contract: &str, end_block: u64) -> Result<Vec<(String, u64)>> {
        let idx = self.contract2_tx_history_block_index(contract, end_block, None).await?;
        let mut out = vec![];
        for (b, i) in idx {
            if b > end_block { break }
            out.push(self.block_index2_tx_gas_used(b, i).await?);
        }
        out.sort_by(|a, b| b.1.cmp(&a.1));
        Ok(out)
    }

    /// Python `Tx2Block(Tx)`.
    pub async fn tx2_block(&self, tx: &str) -> Result<u64> { self.crawl_quicknode.tx2_block(tx).await }
    /// Python `Tx2BlockIndex(Tx)`.
    pub async fn tx2_block_index(&self, tx: &str) -> Result<u64> { self.crawl_quicknode.tx2_block_index(tx).await }
    /// Python `BlockIndex2Tx(block, blockIndex)`.
    pub async fn block_index2_tx(&self, block: u64, i: u64) -> Result<String> { self.crawl_quicknode.block_index2_tx(block, i).await }
    /// Python `BlockIndex2TxGasUsed(block, blockIndex)`.
    pub async fn block_index2_tx_gas_used(&self, block: u64, i: u64) -> Result<(String, u64)> {
        self.crawl_quicknode.block_index2_tx_gas_used(block, i).await
    }
}
