//! JSON-RPC client: round-robin over providers, batch calls, retry with
//! exponential backoff on transient errors (transport, HTTP 429/5xx, rate limits).

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Error returned by the node in a JSON-RPC `error` object.
#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RPC error {}: {}", self.code, self.message)
    }
}
impl std::error::Error for RpcError {}

impl RpcError {
    fn from_value(v: &Value) -> Self {
        RpcError {
            code: v.get("code").and_then(|c| c.as_i64()).unwrap_or(0),
            message: v.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| v.to_string()),
        }
    }
    /// Rate limits, timeouts and busy nodes are worth a retry; bad params are not.
    pub fn is_transient(&self) -> bool {
        let m = self.message.to_ascii_lowercase();
        matches!(self.code, -32005 | -32603 | 429)
            || ["rate", "limit", "timeout", "timed out", "busy", "try again", "too many", "capacity"].iter().any(|k| m.contains(k))
    }
}

/// Static facts about one provider, fetched once (`eth_chainId`, `web3_clientVersion`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderInfo {
    pub chain_id: Option<u64>,
    pub client_version: Option<String>,
}

impl ProviderInfo {
    pub fn client(&self) -> ot_core::Client {
        self.client_version.as_deref().map(ot_core::fork::detect_client).unwrap_or_default()
    }
}

/// Round-robin JSON-RPC client (Python `fetcher.get_url` / `get_w3`).
pub struct RpcClient {
    pub urls: Vec<String>,
    counter: AtomicUsize,
    http: reqwest::Client,
    /// Attempts per call (>= 1).
    pub max_attempts: u32,
    /// First backoff delay; doubles each retry.
    pub backoff: Duration,
    info: Mutex<HashMap<String, ProviderInfo>>,
}

impl RpcClient {
    pub fn new(urls: Vec<String>) -> Self {
        // Python starts the counter at a random index.
        let start = if urls.is_empty() { 0 } else { rand::random::<usize>() % urls.len() };
        RpcClient {
            urls,
            counter: AtomicUsize::new(start),
            http: reqwest::Client::builder().timeout(Duration::from_secs(600)).build().expect("http client"),
            max_attempts: 5,
            backoff: Duration::from_millis(500),
            info: Mutex::default(),
        }
    }

    /// Python `get_url()`: next provider, round robin.
    pub fn get_url(&self) -> Result<&str> {
        if self.urls.is_empty() {
            bail!("no RPC provider configured (set rpcProviders/ethArchives in settings.toml or pass --rpc URL)")
        }
        let i = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(&self.urls[i % self.urls.len()])
    }

    async fn post(&self, url: &str, body: &Value) -> Result<Value> {
        let r = self.http.post(url).json(body).send().await?;
        let st = r.status();
        if st.as_u16() == 429 || st.is_server_error() {
            bail!(Transient(format!("HTTP {st} from {}", redact(url))))
        }
        let text = r.text().await?;
        serde_json::from_str(&text).map_err(|e| {
            anyhow!("bad JSON from {} (HTTP {st}): {e}: {}", redact(url), text.chars().take(200).collect::<String>())
        })
    }

    async fn with_retry_at<T, F, Fut>(&self, fixed: Option<&str>, mut f: F) -> Result<T>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let mut delay = self.backoff;
        let mut last = None;
        for attempt in 0..self.max_attempts.max(1) {
            let url = match fixed { Some(u) => u.to_string(), None => self.get_url()?.to_string() };
            match f(url).await {
                Ok(v) => return Ok(v),
                Err(e) => {
                    let transient = e.downcast_ref::<reqwest::Error>().is_some()
                        || e.downcast_ref::<Transient>().is_some()
                        || e.downcast_ref::<RpcError>().map_or(false, |r| r.is_transient());
                    if !transient || attempt + 1 == self.max_attempts {
                        return Err(e);
                    }
                    last = Some(e);
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
            }
        }
        Err(last.unwrap_or_else(|| anyhow!("no attempt made")))
    }

    /// One call; returns `result`.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        Ok(self.call_traced(method, params).await?.0)
    }

    /// One call; returns `(result, url of the provider that answered)`.
    pub async fn call_traced(&self, method: &str, params: Value) -> Result<(Value, String)> {
        self.call_inner(None, method, params).await
    }

    /// One call to a given provider (retries stay on it).
    pub async fn call_at(&self, url: &str, method: &str, params: Value) -> Result<Value> {
        Ok(self.call_inner(Some(url), method, params).await?.0)
    }

    async fn call_inner(&self, fixed: Option<&str>, method: &str, params: Value) -> Result<(Value, String)> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        self.with_retry_at(fixed, |url| {
            let body = body.clone();
            async move {
                let v = self.post(&url, &body).await?;
                if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                    return Err(RpcError::from_value(e).into());
                }
                Ok((v.get("result").cloned().unwrap_or(Value::Null), url))
            }
        })
        .await
    }

    /// `eth_chainId` + `web3_clientVersion` of `url`, fetched once per provider.
    /// Failures give `None` fields (some providers block `web3_clientVersion`).
    pub async fn provider_info(&self, url: &str) -> ProviderInfo {
        if let Some(i) = self.info.lock().unwrap().get(url) {
            return i.clone();
        }
        let chain_id = self.call_at(url, "eth_chainId", json!([])).await.ok().as_ref().and_then(crate::normalize::as_u64);
        let client_version = self.call_at(url, "web3_clientVersion", json!([])).await.ok().and_then(|v| v.as_str().map(String::from));
        let i = ProviderInfo { chain_id, client_version };
        self.info.lock().unwrap().insert(url.to_string(), i.clone());
        i
    }

    /// Python `batchRequests(calls)`: one HTTP batch; results in call order.
    /// Errors in any item fail the batch (as Python raises `ValueError`).
    pub async fn batch_requests(&self, calls: &[(String, Value)]) -> Result<Vec<Value>> {
        Ok(self.batch_inner(None, calls).await?.0)
    }

    /// Batch; also returns the url of the provider that answered.
    pub async fn batch_requests_traced(&self, calls: &[(String, Value)]) -> Result<(Vec<Value>, String)> {
        self.batch_inner(None, calls).await
    }

    /// Batch to one given provider.
    pub async fn batch_requests_at(&self, url: &str, calls: &[(String, Value)]) -> Result<Vec<Value>> {
        Ok(self.batch_inner(Some(url), calls).await?.0)
    }

    async fn batch_inner(&self, fixed: Option<&str>, calls: &[(String, Value)]) -> Result<(Vec<Value>, String)> {
        if calls.is_empty() {
            return Ok((vec![], fixed.unwrap_or("").to_string()));
        }
        let payload: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, (m, p))| json!({"jsonrpc": "2.0", "id": i, "method": m, "params": p}))
            .collect();
        let payload = Value::Array(payload);
        self.with_retry_at(fixed, |url| {
            let payload = payload.clone();
            async move {
                let v = self.post(&url, &payload).await?;
                let arr = match v {
                    Value::Array(a) => a,
                    Value::Object(ref o) if o.contains_key("error") => {
                        return Err(RpcError::from_value(&o["error"]).into())
                    }
                    other => bail!("batch response is not a list: {}", other.to_string().chars().take(200).collect::<String>()),
                };
                let mut out = vec![Value::Null; calls.len()];
                for (k, r) in arr.into_iter().enumerate() {
                    if let Some(e) = r.get("error").filter(|e| !e.is_null()) {
                        return Err(RpcError::from_value(e).into());
                    }
                    // Nodes may reorder batch replies; match by id when present.
                    let idx = r.get("id").and_then(|i| i.as_u64()).map(|i| i as usize).filter(|&i| i < out.len()).unwrap_or(k);
                    if idx < out.len() {
                        out[idx] = r.get("result").cloned().unwrap_or(Value::Null);
                    }
                }
                Ok((out, url))
            }
        })
        .await
    }
}

#[derive(Debug)]
struct Transient(String);
impl std::fmt::Display for Transient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}
impl std::error::Error for Transient {}

/// URL without path/query (provider URLs often embed API keys).
pub fn redact(url: &str) -> String {
    match url.find("://") {
        Some(i) => {
            let rest = &url[i + 3..];
            let host = rest.split(['/', '?']).next().unwrap_or(rest);
            format!("{}://{}/…", &url[..i], host)
        }
        None => "<url>".into(),
    }
}
