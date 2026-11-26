use ot_fetch::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use wiremock::matchers::{body_partial_json, method, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn fixture(n: &str) -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(n) }

/// Walk up from the crate dir (no hard-coded "rust/").
fn find_up(rel: &str) -> Option<PathBuf> {
    let mut d = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        let p = d.join(rel);
        if p.exists() { return Some(p) }
        if !d.pop() { return None }
    }
}

// ------------------------------------------------------------------ compressor

#[test]
fn reads_python_written_gzip_pickle() {
    let mut v = read_compressed_json(fixture("python_trace.json.gz")).unwrap();
    let want: Value = serde_json::from_str(&std::fs::read_to_string(fixture("python_trace.expected.json")).unwrap()).unwrap();
    // 2**200: exact number when serde_json has arbitrary_precision (workspace feature unification), else hex.
    if v["big"].is_number() {
        assert_eq!(v["big"].to_string(), "1606938044258990275541962092341162602522202993782792835301376");
        v["big"] = want["big"].clone();
    }
    assert_eq!(v, want);
    let t = trace_from_value(&v).unwrap();
    assert_eq!(t.struct_logs.len(), 6);
    assert_eq!(t.struct_logs[4].op, "TLOAD");
}

#[test]
fn rust_written_file_round_trips_and_python_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a/b.json.gz");
    let v = read_compressed_json(fixture("python_trace.json.gz")).unwrap();
    write_compressed_json(&p, &v).unwrap();
    assert_eq!(read_compressed_json(&p).unwrap(), v);
    // Python check (skipped when python3 is missing).
    let code = "import gzip,pickle,json,sys;print(json.dumps(pickle.load(gzip.open(sys.argv[1],'rb'))))";
    if let Ok(out) = std::process::Command::new("python3").args(["-I", "-c", code]).arg(&p).output() {
        if out.status.success() {
            let py: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(py, v);
        }
    }
}

// ------------------------------------------------------------------ sqlite

#[test]
fn reads_python_etherscan_db() {
    let Some(db) = find_up("crawlPackage/database/etherScan.db") else {
        eprintln!("skip: etherScan.db not found");
        return;
    };
    // Copy: never modify the shared cache from a test.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("etherScan.db");
    std::fs::copy(db, &p).unwrap();
    let db = CacheDb::open(&p).unwrap();
    let c = db.load_contract("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48").unwrap().expect("USDC proxy cached");
    assert_eq!(c["ContractName"], "FiatTokenProxy");
    let abi: Value = serde_json::from_str(c["ABI"].as_str().unwrap()).unwrap();
    assert!(abi.is_array());
    let r = db.load_transaction_receipt("0xed2e82bb59e2ea39bfdc7d08ae2f7fcad7200e00163f6e3440b9a5d72fc3ef5d").unwrap().unwrap();
    assert_eq!(r["blockNumber"], 20099133);
    assert_eq!(r["status"], "0x1");
}

#[test]
fn db_round_trip_like_python() {
    let db = CacheDb::memory().unwrap();
    let rec = json!({"transactionHash":"0xab","blockNumber":"0x10","contractAddress":null,"cumulativeGasUsed":"0x5",
        "effectiveGasPrice":7,"from":"0x1","gasUsed":"0x3","status":1,"to":"0x2","transactionIndex":"0x0","type":"0x2"});
    db.save_transaction_receipt(&rec, "0xab").unwrap();
    let r = db.load_transaction_receipt("0xab").unwrap().unwrap();
    assert_eq!(r["blockNumber"], 16);
    assert_eq!(r["status"], "0x1");
    assert_eq!(r["input"], Value::Null);
    assert!(db.save_contract(&json!({"ABI": "[]"}), "0x1").is_err());
}

// ------------------------------------------------------------------ RPC (mock)

fn geth_trace() -> Value {
    json!({"gas": 30000, "failed": false, "returnValue": "", "structLogs": [
        {"pc":0,"op":"PUSH1","gas":100,"gasCost":3,"depth":1,"stack":[],"memory":[]},
        // decimal stack words (old erigon/geth): 255 -> 0xff
        {"pc":2,"op":"PUSH1","gas":97,"gasCost":3,"depth":1,"stack":["255"],"memory":[]},
        {"pc":4,"op":"ADD","gas":94,"gasCost":3,"depth":1,"stack":["255","1"],"memory":[]},
        {"pc":5,"op":"STOP","gas":91,"gasCost":0,"depth":1,"stack":["256"],"memory":[]}
    ]})
}

#[tokio::test]
async fn trace_transaction_mock() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "debug_traceTransaction"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"jsonrpc":"2.0","id":1,"result": geth_trace()})))
        .mount(&s)
        .await;
    let f = Fetcher::with_urls(vec![s.uri()], ".");
    let full = f.trace_transaction("0xabc", true).await.unwrap();
    assert_eq!(full.struct_logs[2].stack.as_ref().unwrap(), &vec!["0xff".to_string(), "0x1".to_string()]);
    assert_eq!(full.struct_logs[2].gas_cost, Some(3));
    let cooked = f.get_trace("0xabc", false).await.unwrap();
    assert_eq!(cooked.struct_logs.len(), 4);
    assert_eq!(cooked.struct_logs[2].gas_cost, None, "Python prune 1 drops gasCost");
    assert!(cooked.struct_logs[2].memory.is_none(), "Python prune 3 drops memory for ADD");
    // JSON in Python cache layout
    let v = trace_to_value(&cooked);
    assert!(v["structLogs"][2].get("gasCost").is_none());
    let keys: Vec<_> = v["structLogs"][2].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["pc", "op", "gas", "depth", "stack"], "geth/Python key order");
}

/// 429 twice, then OK: retry/backoff and round robin.
struct Flaky(std::sync::atomic::AtomicUsize);
impl Respond for Flaky {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
            ResponseTemplate::new(429)
        } else {
            ResponseTemplate::new(200).set_body_json(json!({"jsonrpc":"2.0","id":1,"result":"0x10"}))
        }
    }
}

#[tokio::test]
async fn retry_on_429() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(Flaky(Default::default())).mount(&s).await;
    let mut c = RpcClient::new(vec![s.uri(), s.uri()]);
    c.backoff = std::time::Duration::from_millis(5);
    assert_eq!(c.call("eth_blockNumber", json!([])).await.unwrap(), "0x10");
}

#[tokio::test]
async fn rpc_error_not_retried_and_batch_order() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "bad"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found"}})))
        .expect(1)
        .mount(&s)
        .await;
    // batch reply in reverse order: matched back by id
    Mock::given(method("POST"))
        .and(body_partial_json(json!([{"method": "eth_getTransactionByHash"}])))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"jsonrpc":"2.0","id":1,"result":{"status":"0x1","blockNumber":"0x5","transactionHash":"0xaa"}},
            {"jsonrpc":"2.0","id":0,"result":{"hash":"0xAA","from":"0xF","to":"0xT","input":"0x12","value":"0x0","gas":"0x5208","blockNumber":"0x5"}}
        ])))
        .mount(&s)
        .await;
    let f = Fetcher::with_urls(vec![s.uri()], ".");
    let e = f.rpc.call("bad", json!([])).await.unwrap_err();
    assert!(e.to_string().contains("method not found"));
    let m = f.tx_meta("0xaa").await.unwrap();
    assert_eq!((m.hash.as_str(), m.gas, m.block_number, m.status), ("0xaa", 21000, 5, Some(1)));
    assert_eq!(m.to.as_deref(), Some("0xt"));
}

#[tokio::test]
async fn etherscan_mock_abi_and_rate_limit() {
    let s = MockServer::start().await;
    struct Rl(std::sync::atomic::AtomicUsize);
    impl Respond for Rl {
        fn respond(&self, _r: &Request) -> ResponseTemplate {
            if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                ResponseTemplate::new(200).set_body_json(json!({"status":"0","message":"NOTOK","result":"Max rate limit reached"}))
            } else {
                ResponseTemplate::new(200).set_body_json(json!({"status":"1","message":"OK",
                    "result":"[{\"type\":\"function\",\"name\":\"transfer\",\"inputs\":[{\"type\":\"address\"},{\"type\":\"uint256\"}],\"outputs\":[]}]"}))
            }
        }
    }
    Mock::given(method("GET")).and(query_param("action", "getabi")).and(query_param("chainid", "1"))
        .respond_with(Rl(Default::default())).mount(&s).await;
    let dir = tempfile::tempdir().unwrap();
    let mut e = Etherscan::with_keys(vec!["k".into()], dir.path().into(), None);
    e.base_url = s.uri();
    let sel = e.contract2_func_selectors("0x1").await.unwrap();
    assert_eq!(sel, vec!["0xa9059cbb"]);
}

#[test]
fn settings_and_paths() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("settings.toml");
    std::fs::write(&p, "# keep me\n[settings]\nEtherScanApiKeys=[\"x\"]\nrpcProviders=[\"http://a\"]\n[runtime]\nLoggingUpperBound = 1000\n").unwrap();
    let mut s = Settings::load(&p).unwrap();
    s.change_logging_upper_bound(8).unwrap();
    assert_eq!(Settings::load(&p).unwrap().logging_upper_bound, 8);
    assert!(std::fs::read_to_string(&p).unwrap().contains("# keep me"));
    let root = s.root.clone();
    assert_eq!(paths::a_trace_path(&root, "0x1"), root.join("cache/0x1.json.gz"));
    assert_eq!(
        paths::get_path_from_category_tx_hash(&root, "DeFiHackLabs", "0xc", "0x1"),
        root.join("Benchmarks_Traces/DeFiHackLabs/Txs/0xc/0x1.json.gz")
    );
}

/// Live smoke test against the providers in the repo's settings.toml.
#[tokio::test]
#[ignore]
async fn live_smoke() {
    let s = Settings::load(find_up("settings.toml").expect("settings.toml")).unwrap();
    let f = Fetcher::new(&s);
    let tx = "0xed2e82bb59e2ea39bfdc7d08ae2f7fcad7200e00163f6e3440b9a5d72fc3ef5d";
    let m = f.tx_meta(tx).await.unwrap();
    assert_eq!(m.block_number, 20099133);
    let t = f.get_trace(tx, false).await.unwrap();
    assert!(!t.struct_logs.is_empty());
}
