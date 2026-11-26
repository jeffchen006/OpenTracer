//! Node client trace dialects (mock RPC) and fork detection at hard-fork boundaries.

use ot_core::{Client, Fork, ForkSource};
use ot_fetch::{normalize::Dialect, EnvInputs, Fetcher, StackFormat};
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const W80: &str = "0000000000000000000000000000000000000000000000000000000000000080";
const W40: &str = "0000000000000000000000000000000000000000000000000000000000000040";
const M0: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Canonical (geth) trace after normalization.
fn geth() -> Value {
    json!({"gas": 50000, "failed": true, "returnValue": "", "structLogs": [
        {"pc": 0, "op": "PUSH1", "gas": 100, "gasCost": 3, "depth": 1, "stack": []},
        {"pc": 2, "op": "KECCAK256", "gas": 97, "gasCost": 30, "depth": 1, "stack": ["0x80", "0x40"], "memory": [M0, M0]},
        {"pc": 3, "op": "SELFDESTRUCT", "gas": 60, "gasCost": 5000, "depth": 2, "stack": ["0x0"]},
        {"pc": 4, "op": "INVALID", "gas": 10, "gasCost": 0, "depth": 1, "stack": [], "error": "invalid opcode: INVALID"}
    ]})
}

struct Case {
    version: Option<&'static str>,
    client: Client,
    trace: Value,
    stack: StackFormat,
    has_gas_cost: bool,
}

fn cases() -> Vec<Case> {
    let err_obj = json!({"message": "invalid opcode: INVALID"});
    let logs = |op_sha: &str, op_sd: &str, st: [Value; 3], mem: Value, d0: u64, err: Value, gc: bool| {
        let mut l = vec![
            json!({"pc": 0, "op": "PUSH1", "gas": 100, "gasCost": 3, "depth": d0, "stack": []}),
            json!({"pc": 2, "op": op_sha, "gas": 97, "gasCost": 30, "depth": d0, "stack": [st[0], st[1]], "memory": mem}),
            json!({"pc": 3, "op": op_sd, "gas": 60, "gasCost": 5000, "depth": d0 + 1, "stack": [st[2]]}),
            json!({"pc": 4, "op": "INVALID", "gas": 10, "gasCost": 0, "depth": d0, "stack": [], "error": err}),
        ];
        if !gc {
            for x in &mut l { x.as_object_mut().unwrap().remove("gasCost"); }
        }
        json!({"gas": 50000, "failed": true, "returnValue": "", "structLogs": l})
    };
    let hex0x = || [json!("0x80"), json!("0x40"), json!("0x0")];
    let bare = || [json!(W80), json!(W40), json!(M0)];
    let padded0x = || [json!(format!("0x{W80}")), json!(format!("0x{W40}")), json!(format!("0x{M0}"))];
    let dec = || [json!("128"), json!("64"), json!("0")];
    let err_s = json!("invalid opcode: INVALID");
    vec![
        Case { version: Some("Geth/v1.14.11-stable/linux-amd64/go1.23.2"), client: Client::Geth, trace: geth(), stack: StackFormat::Hex0x, has_gas_cost: true },
        // bsc / bor style geth forks: geth format
        Case { version: Some("Geth/v1.4.15-bsc/linux-amd64/go1.21"), client: Client::Geth, trace: geth(), stack: StackFormat::Hex0x, has_gas_cost: true },
        Case { version: Some("reth/v1.1.0-1234abcd/x86_64-unknown-linux-gnu"), client: Client::Reth, trace: geth(), stack: StackFormat::Hex0x, has_gas_cost: true },
        // anvil omits nothing important here, but no gasCost
        Case { version: Some("anvil/v0.2.0"), client: Client::Anvil,
            trace: logs("KECCAK256", "SELFDESTRUCT", hex0x(), json!([M0, M0]), 1, err_s.clone(), false), stack: StackFormat::Hex0x, has_gas_cost: false },
        // old erigon: decimal stack, SHA3, error object
        Case { version: Some("erigon/2.48.1/linux-amd64/go1.20.5"), client: Client::Erigon,
            trace: logs("SHA3", "SUICIDE", dec(), json!([M0, M0]), 1, err_obj.clone(), true), stack: StackFormat::Decimal, has_gas_cost: true },
        // nethermind: bare 64-nibble words, SHA3
        Case { version: Some("Nethermind/v1.25.4+20b10b35/linux-x64/dotnet8.0.2"), client: Client::Nethermind,
            trace: logs("SHA3", "SELFDESTRUCT", bare(), json!([M0, M0]), 1, err_s.clone(), true), stack: StackFormat::HexBare, has_gas_cost: true },
        // besu: 0x-padded words, 0x memory, error object
        Case { version: Some("besu/v24.1.2/linux-x86_64/openjdk-java-21"), client: Client::Besu,
            trace: logs("SHA3", "SELFDESTRUCT", padded0x(), json!([format!("0x{M0}"), format!("0x{M0}")]), 1, err_obj.clone(), true), stack: StackFormat::Hex0x, has_gas_cost: true },
        // hardhat: bare words, memory as one string, depth from 0, lower-case op
        Case { version: Some("HardhatNetwork/2.22.6/@ethereumjs/vm/7.0.0"), client: Client::Hardhat,
            trace: logs("sha3", "SELFDESTRUCT", bare(), json!(format!("0x{M0}{M0}")), 0, err_s.clone(), true), stack: StackFormat::HexBare, has_gas_cost: true },
        // web3_clientVersion blocked: sniff (decimal stack, depth from 0)
        Case { version: None, client: Client::Unknown,
            trace: logs("KECCAK256", "SELFDESTRUCT", dec(), json!([M0, M0]), 0, err_s.clone(), true), stack: StackFormat::Decimal, has_gas_cost: true },
    ]
}

async fn mock(version: Option<&str>, trace: &Value, chain: &str) -> MockServer {
    let s = MockServer::start().await;
    let ok = |r: Value| ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": 1, "result": r}));
    let cv = match version {
        Some(v) => ok(json!(v)),
        None => ResponseTemplate::new(200).set_body_json(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found"}})),
    };
    Mock::given(method("POST")).and(body_partial_json(json!({"method": "web3_clientVersion"}))).respond_with(cv).mount(&s).await;
    Mock::given(method("POST")).and(body_partial_json(json!({"method": "eth_chainId"}))).respond_with(ok(json!(chain))).mount(&s).await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "debug_traceTransaction"})))
        .respond_with(ok(trace.clone()))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn every_client_dialect_normalizes_to_geth() {
    let want = ot_fetch::trace_from_value(&geth()).unwrap();
    for c in cases() {
        let s = mock(c.version, &c.trace, "0x1").await;
        let f = Fetcher::with_urls(vec![s.uri()], ".");
        let (got, d): (_, Dialect) = f.trace_transaction_dialect("0xabc", true).await.unwrap();
        let name = c.version.unwrap_or("unknown");
        assert_eq!(d.client, c.client, "{name}");
        assert_eq!(d.stack, c.stack, "{name}");
        let mut want = want.clone();
        if !c.has_gas_cost {
            for l in &mut want.struct_logs { l.gas_cost = None }
        }
        assert_eq!(got, want, "{name}");
        // the cache layout is the same for every client
        assert_eq!(ot_fetch::trace_to_value(&got), ot_fetch::trace_to_value(&want), "{name}");
    }
}

#[test]
fn python_cache_files_are_not_rewritten() {
    // Unknown client (cache file): keep SHA3 and error objects as stored.
    let v = json!({"structLogs": [{"pc": 0, "op": "SHA3", "gas": 1, "depth": 1, "stack": ["0x1"], "error": {"message": "x"}}]});
    let t = ot_fetch::trace_from_value(&v).unwrap();
    assert_eq!(t.struct_logs[0].op, "SHA3");
    assert_eq!(t.struct_logs[0].error, Some(json!({"message": "x"})));
}

fn fork(block: u64, ts: Option<u64>) -> (Fork, ForkSource) {
    let e = EnvInputs { chain_id: Some(1), block_number: Some(block), timestamp: ts, client_version: None }.detect(None, None);
    (e.fork, e.source)
}

#[test]
fn mainnet_fork_boundaries() {
    // (first block, activation timestamp) of Shanghai, Cancun, Prague on mainnet
    let cases = [
        (17_034_870, 1_681_338_455, Fork::Paris, Fork::Shanghai),
        (19_426_587, 1_710_338_135, Fork::Shanghai, Fork::Cancun),
        (22_431_084, 1_746_612_311, Fork::Cancun, Fork::Prague),
    ];
    for (b, ts, before, after) in cases {
        assert_eq!(fork(b - 1, Some(ts - 12)), (before, ForkSource::ChainSchedule), "before {after}");
        assert_eq!(fork(b, Some(ts)), (after, ForkSource::ChainSchedule), "at {after}");
    }
    // Pre-merge forks by block.
    assert_eq!(fork(12_964_999, None).0, Fork::Berlin);
    assert_eq!(fork(12_965_000, None).0, Fork::London);
    // Override wins.
    let e = EnvInputs { chain_id: Some(1), block_number: Some(1), ..Default::default() }.detect(Some(Fork::Cancun), None);
    assert_eq!((e.fork, e.source), (Fork::Cancun, ForkSource::Override));
}

#[tokio::test]
async fn env_from_rpc_at_cancun_boundary() {
    let s = MockServer::start().await;
    let ok = |r: Value| ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": 1, "result": r}));
    Mock::given(method("POST")).and(body_partial_json(json!({"method": "web3_clientVersion"}))).respond_with(ok(json!("Geth/v1.14.0"))).mount(&s).await;
    Mock::given(method("POST")).and(body_partial_json(json!({"method": "eth_chainId"}))).respond_with(ok(json!("0x1"))).mount(&s).await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "eth_getBlockByNumber", "params": ["0x1286d1b", false]})))
        .respond_with(ok(json!({"number": "0x1286d1b", "timestamp": format!("{:#x}", 1_710_338_135u64)})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"method": "eth_getBlockByNumber", "params": ["0x1286d1a", false]})))
        .respond_with(ok(json!({"number": "0x1286d1a", "timestamp": format!("{:#x}", 1_710_338_123u64)})))
        .mount(&s)
        .await;
    let f = Fetcher::with_urls(vec![s.uri()], ".");
    let at = f.env_inputs(19_426_587).await.unwrap();
    assert_eq!((at.chain_id, at.timestamp), (Some(1), Some(1_710_338_135)));
    assert_eq!(at.detect(None, None).fork, Fork::Cancun);
    assert_eq!(at.detect(None, None).client, Client::Geth);
    assert_eq!(f.env_inputs(19_426_586).await.unwrap().detect(None, None).fork, Fork::Shanghai);
}

#[test]
fn trace_proves_newer_fork() {
    // TLOAD at a Shanghai block: detection moves to Cancun and warns.
    let t = ot_fetch::trace_from_value(&json!({"structLogs": [{"pc": 0, "op": "TLOAD", "gas": 1, "depth": 1, "stack": ["0x0"]}]})).unwrap();
    let e = EnvInputs { chain_id: Some(1), block_number: Some(17_100_000), timestamp: Some(1_682_000_000), client_version: None }.detect(None, Some(&t));
    assert_eq!(e.fork, Fork::Cancun);
    assert!(!e.warnings.is_empty());
}
