//! Port of `crawlPackage/crawlEtherscan.py` (`class CrawlEtherscan`), Etherscan v2 API.
//! Method names are the Python names in snake_case (`Contract2ABI` → `contract2_abi`).
//! Results are cached in `crawlPackage/database/etherScan.db` and
//! `crawlPackage/cache/*.pickle`, shared with Python.

use crate::compressor::{read_pickle, write_pickle};
use crate::db::CacheDb;
use crate::paths;
use crate::settings::Settings;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Default Etherscan v2 endpoint.
pub const ETHERSCAN_V2: &str = "https://api.etherscan.io/v2/api";

/// Python `CrawlEtherscan`.
pub struct Etherscan {
    keys: Vec<String>,
    counter: AtomicUsize,
    http: reqwest::Client,
    /// API base URL (tests point this at a mock server).
    pub base_url: String,
    /// `chainid` query parameter (1 = Ethereum mainnet).
    pub chain_id: u64,
    pub root: PathBuf,
    /// sqlite cache; `None` when the file cannot be opened.
    pub db: Option<Mutex<CacheDb>>,
    abi_map: Mutex<HashMap<String, Value>>,
    verify_map: Mutex<HashMap<String, bool>>,
    /// Max retries after "Max rate limit reached".
    pub rate_limit_retries: u32,
}

/// Selector (`0x` + 4 bytes hex) of a function signature like `transfer(address,uint256)`.
pub fn function_selector(sig: &str) -> String {
    use tiny_keccak::{Hasher, Keccak};
    let mut k = Keccak::v256();
    k.update(sig.as_bytes());
    let mut out = [0u8; 32];
    k.finalize(&mut out);
    format!("0x{}", out[..4].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn type_list(v: Option<&Value>) -> Vec<Value> {
    v.and_then(|x| x.as_array())
        .map(|a| a.iter().map(|i| i.get("type").cloned().unwrap_or(Value::Null)).collect())
        .unwrap_or_default()
}

fn signature(f: &Value) -> String {
    let name = f.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let types: Vec<String> = type_list(f.get("inputs")).iter().map(|t| t.as_str().unwrap_or("").to_string()).collect();
    format!("{name}({})", types.join(","))
}

impl Etherscan {
    /// Python `CrawlEtherscan.__init__()`: keys from `[settings] EtherScanApiKeys`, db in `crawlPackage/database`.
    pub fn new(settings: &Settings) -> Self {
        let db = CacheDb::open(paths::etherscan_db_path(&settings.root)).ok().map(Mutex::new);
        Self::with_keys(settings.etherscan_api_keys.clone(), settings.root.clone(), db)
    }

    pub fn with_keys(keys: Vec<String>, root: PathBuf, db: Option<Mutex<CacheDb>>) -> Self {
        let start = if keys.is_empty() { 0 } else { rand::random::<usize>() % keys.len() };
        Etherscan {
            keys,
            counter: AtomicUsize::new(start),
            http: reqwest::Client::builder().timeout(Duration::from_secs(60)).build().expect("http client"),
            base_url: ETHERSCAN_V2.into(),
            chain_id: 1,
            root,
            db,
            abi_map: Mutex::default(),
            verify_map: Mutex::default(),
            rate_limit_retries: 10,
        }
    }

    /// Python `getEtherScanAPIkey()`: round robin.
    pub fn get_ether_scan_api_key(&self) -> Result<String> {
        if self.keys.is_empty() {
            bail!("no Etherscan API key (set [settings] EtherScanApiKeys in settings.toml)")
        }
        let i = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(self.keys[i % self.keys.len()].clone())
    }

    /// GET with `chainid`/`apikey` added; retries on "Max rate limit reached".
    /// Errors never include the URL (it holds the API key).
    pub async fn get(&self, query: &[(&str, String)]) -> Result<Value> {
        let mut delay = Duration::from_millis(1000);
        for attempt in 0..=self.rate_limit_retries {
            let mut q: Vec<(&str, String)> = vec![("chainid", self.chain_id.to_string())];
            q.extend(query.iter().cloned());
            q.push(("apikey", self.get_ether_scan_api_key()?));
            let r = self.http.get(&self.base_url).query(&q).send().await.map_err(|e| anyhow!("etherscan: {}", e.without_url()))?;
            let st = r.status();
            let v: Value = r.json().await.map_err(|e| anyhow!("etherscan HTTP {st}: {}", e.without_url()))?;
            let limited = v.get("result").and_then(|r| r.as_str()).map_or(false, |s| s.contains("rate limit"))
                || st.as_u16() == 429;
            if !limited || attempt == self.rate_limit_retries {
                return Ok(v);
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(10));
        }
        unreachable!()
    }

    fn db<T>(&self, f: impl FnOnce(&CacheDb) -> Result<T>) -> Option<Result<T>> {
        self.db.as_ref().map(|m| f(&m.lock().unwrap()))
    }

    /// Python `Contract2Sourcecode(contractAddress)`: the `getsourcecode` record
    /// (`SourceCode`, `ABI`, `ContractName`, ...), cached in the `contracts` table.
    pub async fn contract2_sourcecode(&self, contract_address: &str) -> Result<Value> {
        let a = contract_address.to_ascii_lowercase();
        if let Some(Ok(Some(c))) = self.db(|d| d.load_contract(&a)) {
            return Ok(c);
        }
        let r = self.get(&[("module", "contract".into()), ("action", "getsourcecode".into()), ("address", a.clone())]).await?;
        let mut res = r.get("result").cloned().unwrap_or(Value::Null);
        if let Value::Array(ref mut l) = res {
            if l.len() == 1 {
                res = l.remove(0);
            }
        }
        if res.is_object() {
            if let Some(Err(e)) = self.db(|d| d.save_contract(&res, &a)) {
                eprintln!("warning: cannot cache contract {a}: {e}");
            }
        }
        Ok(res)
    }

    /// Python `Contract2ABI(contractAddress)`: parsed ABI list; `{}` when not verified.
    /// Uses the `contracts` table first (offline use), then `getabi`.
    pub async fn contract2_abi(&self, contract_address: &str) -> Result<Value> {
        if let Some(v) = self.abi_map.lock().unwrap().get(contract_address) {
            return Ok(v.clone());
        }
        let cached = self
            .db(|d| d.load_contract(&contract_address.to_ascii_lowercase()))
            .and_then(|r| r.ok().flatten())
            .and_then(|c| c.get("ABI").and_then(|a| a.as_str()).and_then(|s| serde_json::from_str::<Value>(s).ok()))
            .filter(|v| v.is_array());
        let abi = match cached {
            Some(v) => v,
            None => {
                let r = self.get(&[("module", "contract".into()), ("action", "getabi".into()), ("address", contract_address.into())]).await?;
                match r.get("result").and_then(|x| x.as_str()) {
                    Some("Contract source code not verified") | None => json!({}),
                    Some(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                }
            }
        };
        self.abi_map.lock().unwrap().insert(contract_address.to_string(), abi.clone());
        Ok(abi)
    }

    /// Modern name for [`Self::contract2_abi`].
    pub async fn abi(&self, contract: &str) -> Result<Value> { self.contract2_abi(contract).await }
    /// Modern name for [`Self::contract2_sourcecode`].
    pub async fn source(&self, contract: &str) -> Result<Value> { self.contract2_sourcecode(contract).await }

    /// Python `isVerified(contractAddress)`.
    pub async fn is_verified(&self, contract_address: &str) -> Result<bool> {
        if let Some(&v) = self.verify_map.lock().unwrap().get(contract_address) {
            return Ok(v);
        }
        let r = self.get(&[("module", "contract".into()), ("action", "getabi".into()), ("address", contract_address.into())]).await?;
        let ok = r.get("status").and_then(|s| s.as_str()) == Some("1");
        self.verify_map.lock().unwrap().insert(contract_address.to_string(), ok);
        Ok(ok)
    }

    /// Python `Contract2funcSigMap(contractAddress, abi)`:
    /// `{selector: [name, [inputTypes], [outputTypes]], "constructor": ["constructor", [inputTypes]]}`.
    pub async fn contract2_func_sig_map(&self, contract_address: &str, abi: Option<Value>) -> Result<Map<String, Value>> {
        let abi = match abi { Some(a) => a, None => self.contract2_abi(contract_address).await? };
        Ok(func_sig_map(&abi))
    }

    /// Python `Contract2funcSigMap2(contractAddress, abi)`: adds a read-only flag and skips
    /// functions whose first input is a tuple (as Python does).
    pub async fn contract2_func_sig_map2(&self, contract_address: &str, abi: Option<Value>) -> Result<Map<String, Value>> {
        let abi = match abi { Some(a) => a, None => self.contract2_abi(contract_address).await? };
        func_sig_map2(&abi)
    }

    /// Python `Contract2funcSelectors(contractAddress)`.
    pub async fn contract2_func_selectors(&self, contract_address: &str) -> Result<Vec<String>> {
        let mut m = self.contract2_func_sig_map(contract_address, None).await?;
        m.retain(|k, _| k != "constructor"); // keep order (Python `del`)
        Ok(m.keys().cloned().collect())
    }

    /// Python `Contract2Bytecode(contractAddress)` (proxy `eth_getCode`, latest).
    pub async fn contract2_bytecode(&self, contract_address: &str) -> Result<String> {
        let r = self
            .get(&[("module", "proxy".into()), ("action", "eth_getCode".into()), ("address", contract_address.into()), ("tag", "latest".into())])
            .await?;
        Ok(r.get("result").and_then(|x| x.as_str()).unwrap_or("").to_string())
    }

    async fn creation(&self, contract: &str, cache_name: &str, field: &str) -> Result<Option<String>> {
        let p = paths::crawl_object_path(&self.root, cache_name);
        let mut cache = read_pickle(&p).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
        if let Some(v) = cache.get(contract) {
            return Ok(v.as_str().map(String::from));
        }
        let r = self
            .get(&[("module", "contract".into()), ("action", "getcontractcreation".into()), ("contractaddresses", contract.into())])
            .await?;
        let status = r.get("status").and_then(|s| s.as_str()).unwrap_or("");
        let msg = r.get("message").and_then(|s| s.as_str()).unwrap_or("");
        let out = if status == "0" && msg == "No data found" {
            None
        } else {
            let v = r.get("result").and_then(|x| x.get(0)).and_then(|x| x.get(field)).and_then(|x| x.as_str());
            Some(v.ok_or_else(|| anyhow!("getcontractcreation: unexpected reply ({msg})"))?.to_string())
        };
        cache.insert(contract.to_string(), out.clone().map(Value::String).unwrap_or(Value::Null));
        if let Err(e) = write_pickle(&p, &Value::Object(cache)) {
            eprintln!("Error during pickling object (Possibly unsupported): {e}");
        }
        Ok(out)
    }

    /// Python `Contract2Deployer(contractAddress)`; cache `crawlPackage/cache/cacheDeployer.pickle`.
    pub async fn contract2_deployer(&self, contract_address: &str) -> Result<Option<String>> {
        self.creation(contract_address, "cacheDeployer", "contractCreator").await
    }

    /// Python `Contract2DeployTx(contractAddress)`; cache `crawlPackage/cache/cacheDeployTx.pickle`.
    pub async fn contract2_deploy_tx(&self, contract_address: &str) -> Result<Option<String>> {
        self.creation(contract_address, "cacheDeployTx", "txHash").await
    }

    /// Modern name: `(deployer, deploy tx)`.
    pub async fn creation_info(&self, contract: &str) -> Result<(Option<String>, Option<String>)> {
        Ok((self.contract2_deployer(contract).await?, self.contract2_deploy_tx(contract).await?))
    }

    /// Python `Contract2DeployBlock(contractAddress)`.
    pub async fn contract2_deploy_block(&self, contract_address: &str) -> Result<Option<u64>> {
        match self.contract2_deploy_tx(contract_address).await? {
            Some(tx) => Ok(Some(self.tx2_block(&tx).await?)),
            None => Ok(None),
        }
    }

    /// Python `Tx2Status(Tx)`.
    pub async fn tx2_status(&self, tx: &str) -> Result<i64> {
        let r = self.get(&[("module", "transaction".into()), ("action", "gettxreceiptstatus".into()), ("txhash", tx.into())]).await?;
        r.get("status").and_then(|s| s.as_str()).and_then(|s| s.parse().ok()).context("gettxreceiptstatus: no status")
    }

    /// Python `Tx2Receipt(Tx)`: cached in the `transactions` table.
    pub async fn tx2_receipt(&self, tx: &str) -> Result<Value> {
        if let Some(Ok(Some(r))) = self.db(|d| d.load_transaction_receipt(tx)) {
            return Ok(r);
        }
        let r = self.get(&[("module", "proxy".into()), ("action", "eth_getTransactionReceipt".into()), ("txhash", tx.into())]).await?;
        let mut rec = r.get("result").cloned().filter(|v| v.is_object()).ok_or_else(|| anyhow!("no receipt for {tx}"))?;
        if rec.get("status").map_or(true, |s| s.is_null()) {
            let st = self.tx2_status(tx).await?;
            rec["status"] = json!(st);
        }
        if let Some(Err(e)) = self.db(|d| d.save_transaction_receipt(&rec, tx)) {
            eprintln!("warning: cannot cache receipt {tx}: {e}");
        }
        Ok(rec)
    }

    /// Python `Tx2Receipt2(Tx)`: receipt + `input`/`value` from `eth_getTransactionByHash`.
    /// Returns the cached row when complete, else the transaction object (as Python does).
    pub async fn tx2_receipt2(&self, tx: &str) -> Result<Value> {
        let mut stored = self.tx2_receipt(tx).await?;
        if !stored.get("input").map_or(true, |v| v.is_null()) && !stored.get("value").map_or(true, |v| v.is_null()) {
            return Ok(stored);
        }
        let r = self.get(&[("module", "proxy".into()), ("action", "eth_getTransactionByHash".into()), ("txhash", tx.into())]).await?;
        let t = r.get("result").cloned().filter(|v| v.is_object()).ok_or_else(|| anyhow!("no transaction {tx}"))?;
        stored["input"] = t.get("input").cloned().unwrap_or(Value::Null);
        stored["value"] = t.get("value").cloned().unwrap_or(Value::Null);
        if let Some(Err(e)) = self.db(|d| d.save_transaction_receipt(&stored, tx)) {
            eprintln!("warning: cannot cache receipt {tx}: {e}");
        }
        Ok(t)
    }

    /// Python `Tx2SrcAddr(Tx)`: the receipt's `to`.
    pub async fn tx2_src_addr(&self, tx: &str) -> Result<Option<String>> {
        Ok(self.tx2_receipt(tx).await?.get("to").and_then(|x| x.as_str()).map(String::from))
    }

    /// Python `Tx2Details(Tx)`: `{contractAddress, from, to, status}`.
    pub async fn tx2_details(&self, tx: &str) -> Result<Value> {
        let r = self.tx2_receipt(tx).await?;
        let g = |k: &str| r.get(k).cloned().unwrap_or(Value::Null);
        Ok(json!({"contractAddress": g("contractAddress"), "from": g("from"), "to": g("to"), "status": g("status")}))
    }

    /// Python `Tx2Block(Tx)`.
    pub async fn tx2_block(&self, tx: &str) -> Result<u64> {
        let r = self.tx2_receipt(tx).await?;
        r.get("blockNumber").and_then(crate::normalize::as_u64).context("receipt without blockNumber")
    }

    /// Python `BlockIndex2Tx(block, blockIndex)`.
    pub async fn block_index2_tx(&self, block: u64, block_index: u64) -> Result<String> {
        let r = self
            .get(&[
                ("module", "proxy".into()),
                ("action", "eth_getTransactionByBlockNumberAndIndex".into()),
                ("tag", format!("{block:#x}")),
                ("index", format!("{block_index:#x}")),
            ])
            .await?;
        r.get("result").and_then(|x| x.get("hash")).and_then(|x| x.as_str()).map(String::from).context("no tx at block/index")
    }

    /// Normal + internal transactions touching `address` (`txlist` + `txlistinternal`),
    /// sorted by (block, index), unique, up to `end_block`. Used for history when
    /// TrueBlocks (`chifra`) is not installed. Returns `(block, index, hash)`.
    pub async fn tx_history(&self, address: &str, end_block: Option<u64>) -> Result<Vec<(u64, u64, String)>> {
        let mut out: Vec<(u64, u64, String)> = vec![];
        let mut seen = std::collections::HashSet::new();
        for action in ["txlist", "txlistinternal"] {
            let mut start = 0u64;
            loop {
                let r = self
                    .get(&[
                        ("module", "account".into()),
                        ("action", action.into()),
                        ("address", address.into()),
                        ("startblock", start.to_string()),
                        ("endblock", end_block.unwrap_or(99_999_999_999).to_string()),
                        ("page", "1".into()),
                        ("offset", "10000".into()),
                        ("sort", "asc".into()),
                    ])
                    .await?;
                let items = match r.get("result") {
                    Some(Value::Array(a)) => a.clone(),
                    _ => vec![],
                };
                let n = items.len();
                let mut last_block = start;
                for it in &items {
                    let b = it.get("blockNumber").and_then(crate::normalize::as_u64).unwrap_or(0);
                    let i = it.get("transactionIndex").and_then(crate::normalize::as_u64).unwrap_or(u64::MAX);
                    let h = it.get("hash").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
                    last_block = b;
                    if !h.is_empty() && seen.insert(h.clone()) {
                        out.push((b, i, h));
                    }
                }
                // Etherscan returns at most 10000 rows: continue from the last block.
                if n < 10000 || last_block == start {
                    break;
                }
                start = last_block;
            }
        }
        out.sort();
        Ok(out)
    }
}

/// `Contract2funcSigMap` on an ABI value.
pub fn func_sig_map(abi: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    for f in abi.as_array().into_iter().flatten() {
        match f.get("type").and_then(|t| t.as_str()) {
            Some("constructor") => {
                m.insert("constructor".into(), json!(["constructor", type_list(f.get("inputs"))]));
            }
            Some("function") => {
                let sel = function_selector(&signature(f));
                m.insert(sel, json!([f.get("name"), type_list(f.get("inputs")), type_list(f.get("outputs"))]));
            }
            _ => {}
        }
    }
    m
}

/// `Contract2funcSigMap2` on an ABI value.
pub fn func_sig_map2(abi: &Value) -> Result<Map<String, Value>> {
    let mut m = Map::new();
    for f in abi.as_array().into_iter().flatten() {
        let ty = f.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let mut read_only = ty != "constructor";
        if ty == "function" {
            if let Some(sm) = f.get("stateMutability").and_then(|s| s.as_str()) {
                read_only = sm == "view" || sm == "pure";
            } else if let Some(c) = f.get("constant") {
                read_only = c.as_bool().unwrap_or(false);
            } else {
                bail!("stateMutability or constant not found");
            }
        }
        if ty == "constructor" {
            m.insert("constructor".into(), json!(["constructor", type_list(f.get("inputs")), read_only]));
        } else if ty == "function" {
            let ins = type_list(f.get("inputs"));
            let contains_tuple = ins.first().and_then(|t| t.as_str()).map_or(false, |t| t.contains("tuple"));
            if !contains_tuple {
                let sel = function_selector(&signature(f));
                m.insert(sel, json!([f.get("name"), ins, type_list(f.get("outputs")), read_only]));
            }
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selector() {
        assert_eq!(function_selector("transfer(address,uint256)"), "0xa9059cbb");
        let abi = json!([{"type":"function","name":"transfer","inputs":[{"type":"address"},{"type":"uint256"}],"outputs":[{"type":"bool"}],"stateMutability":"nonpayable"},
                         {"type":"constructor","inputs":[{"type":"uint8"}]}]);
        let m = func_sig_map(&abi);
        assert_eq!(m["0xa9059cbb"], json!(["transfer", ["address", "uint256"], ["bool"]]));
        assert_eq!(m["constructor"], json!(["constructor", ["uint8"]]));
        let m2 = func_sig_map2(&abi).unwrap();
        assert_eq!(m2["0xa9059cbb"][3], json!(false));
    }
}
