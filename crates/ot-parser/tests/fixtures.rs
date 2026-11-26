//! Differential tests: Rust output vs goldens produced by the ORIGINAL Python
//! parser (tests/fixtures/gen_goldens.py), plus Rust-only behaviour for
//! opcodes / cases where Python crashes.

use ot_core::{Trace, TraceTree, TxMeta};
use ot_parser::{decode_abi_storage, parse, py_json_dumps, ParseCtx, TraceTreeExt, VmtraceParser};
use serde_json::{json, Value};
use std::path::PathBuf;

fn dir() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures") }
fn read(name: &str, suf: &str) -> Option<Value> {
    let p = dir().join(format!("{name}{suf}"));
    std::fs::read_to_string(p).ok().map(|s| serde_json::from_str(&s).unwrap())
}
fn read_txt(name: &str, suf: &str) -> Option<String> { std::fs::read_to_string(dir().join(format!("{name}{suf}"))).ok() }

struct Fx { trace: Trace, meta: TxMeta, ctx_json: Value }
fn load(name: &str) -> Fx {
    Fx {
        trace: serde_json::from_value(read(name, ".trace.json").unwrap()).unwrap(),
        meta: serde_json::from_value(read(name, ".meta.json").unwrap()).unwrap(),
        ctx_json: read(name, ".ctx.json").unwrap_or(json!({})),
    }
}
fn ctx(name: &str, fx: &Fx, extended: bool) -> ParseCtx {
    let mut c = if extended { ParseCtx::default() } else { ParseCtx::python_compat() };
    if let Some(Value::Object(m)) = read(name, ".abis.json") {
        for (k, v) in m { c.abis.insert(k.to_lowercase(), v); }
    }
    c.created_address = fx.ctx_json.get("created_address").and_then(Value::as_str).map(String::from);
    c
}

const ALL: [&str; 12] = ["readme_tx", "nested", "create", "creation_tx", "revert", "failed_tx", "precompile", "eoa_call", "gasless", "proxy", "transient_logs", "eof"];

fn py_ok(v: &Option<Value>) -> Option<&Value> { v.as_ref().filter(|v| v.get("python_error").is_none()) }

#[test]
fn compat_tree_equals_python() {
    let mut compared = 0;
    for name in ALL {
        let fx = load(name);
        let gold = read(name, ".py_tree.json");
        let Some(gold) = py_ok(&gold) else { continue };
        let t = parse(&fx.meta, &fx.trace, &ctx(name, &fx, false)).unwrap();
        assert_eq!(py_json_dumps(&t.to_dict()), py_json_dumps(gold), "fixture {name}");
        // Python from_dict can load Rust output and vice versa
        assert_eq!(TraceTree::from_dict(gold).unwrap(), t);
        compared += 1;
    }
    assert!(compared >= 8, "only {compared} goldens");
}

#[test]
fn compat_ase_text_equals_python() {
    for name in ALL {
        let fx = load(name);
        let Some(gold) = read_txt(name, ".py_ase.txt") else { continue };
        let t = parse(&fx.meta, &fx.trace, &ctx(name, &fx, false)).unwrap();
        assert_eq!(t.visualize_ase(), gold, "fixture {name}");
    }
}

#[test]
#[cfg(feature = "tracking")]
fn compat_decoded_equals_python() {
    let mut compared = 0;
    for name in ALL {
        let fx = load(name);
        let gold = read(name, ".py_decoded.json");
        let Some(gold) = py_ok(&gold) else { continue };
        let c = ctx(name, &fx, false);
        let mut t = parse(&fx.meta, &fx.trace, &c).unwrap();
        decode_abi_storage(&mut t, &fx.trace, &c);
        assert_eq!(py_json_dumps(&t.to_dict()), py_json_dumps(gold), "fixture {name}");
        if let Some(txt) = read_txt(name, ".py_ase_decoded.txt") {
            assert_eq!(t.visualize_ase_decoded(), txt, "fixture {name} (text)");
        }
        compared += 1;
    }
    assert!(compared >= 3, "only {compared} decoded goldens");
}

#[test]
fn compat_local_parser_equals_python() {
    let mut compared = 0;
    for name in ALL {
        let fx = load(name);
        let gold = read(name, ".py_local.json");
        let Some(gold) = py_ok(&gold) else { continue };
        let contract = fx.ctx_json["local_contract"].as_str().unwrap();
        let mut c = ctx(name, &fx, false);
        c.tx_type = Some(json!("0x2"));
        let t = VmtraceParser::with_ctx(c).parse_logs_meta(contract, &fx.meta, &fx.trace).unwrap();
        assert_eq!(py_json_dumps(&t.to_dict()), py_json_dumps(gold), "fixture {name}");
        compared += 1;
    }
    assert!(compared >= 2);
}

// ---------------- Rust-only (extended) behaviour ----------------

fn ext(name: &str) -> TraceTree {
    let fx = load(name);
    parse(&fx.meta, &fx.trace, &ctx(name, &fx, true)).unwrap()
}
fn nodes(t: &TraceTree) -> Vec<(usize, serde_json::Map<String, Value>)> {
    let mut v = vec![];
    t.walk(&mut |n, d| v.push((d, n.info.clone())));
    v
}
fn ty(m: &serde_json::Map<String, Value>) -> &str { m.get("type").and_then(Value::as_str).unwrap_or("") }

#[test]
fn ext_nested_frames() {
    let t = ext("nested");
    let n = nodes(&t);
    let shape: Vec<(usize, &str)> = n.iter().map(|(d, m)| (*d, ty(m))).collect();
    assert_eq!(shape, vec![(0, ""), (1, "firstCall"), (2, "call"), (2, "staticcall")]);
    assert_eq!(n[2].1["exit"], "return");
    assert_eq!(n[2].1["Raw returnvalue"], format!("{:064x}", 1));
}

#[test]
fn ext_create_frames() {
    let n = nodes(&ext("create"));
    assert_eq!(ty(&n[2].1), "create");
    assert_eq!(n[2].1["addr"], "0xbbbb00000000000000000000000000000000000b");
    assert_eq!(n[2].1["msg.value"], "0x5");
    assert_eq!(n[2].1["calldata"], "0x6000", "init code");
    assert_eq!(ty(&n[3].1), "create2");
    assert_eq!(n[3].1["salt"], "0x1234");
    assert_eq!(n[3].1["addr"], "0xcccc00000000000000000000000000000000000c");
    let ct = nodes(&ext("creation_tx"));
    assert_eq!(ty(&ct[1].1), "create");
    assert_eq!(ct[1].1["addr"], "0xaaaa00000000000000000000000000000000000a");
}

#[test]
fn ext_revert_propagation() {
    let n = nodes(&ext("revert"));
    // A -> B (REVERT) -> C (INVALID)
    let b = &n[2].1;
    let c = &n[3].1;
    assert_eq!((b["exit"].as_str(), b["reverted"].as_bool()), (Some("revert"), Some(true)));
    assert_eq!((c["exit"].as_str(), c["reverted"].as_bool()), (Some("invalid"), Some(true)));
    assert!(n[1].1.get("reverted").is_none(), "root succeeded");
    // failed tx is parsed fully (Python returns only meta + firstCall)
    let f = nodes(&ext("failed_tx"));
    assert_eq!(f[0].1["status"], "reverted");
    assert_eq!(f[1].1["reverted"], true);
    assert_eq!(f[2].1["reverted"], true, "child of reverted root is reverted");
    assert_eq!(f.len(), 3);
}

#[test]
fn ext_precompile_and_eoa_leaves() {
    let n = nodes(&ext("precompile"));
    let leaves: Vec<_> = n.iter().filter(|(_, m)| m.get("precompile") == Some(&json!(true))).collect();
    assert_eq!(leaves.len(), 5, "0x1 0x2 0x5 0x4 0x100");
    assert!(leaves.iter().all(|(d, m)| *d == 2 && m["structLogsStart"] == m["structLogsEnd"]));
    assert_eq!(leaves[0].1["Raw returnvalue"], format!("{:0>64}", "710295b5f326c2e47e6dd2e7f6b5b0f7c5ac2f24"));
    let e = nodes(&ext("eoa_call"));
    let shape: Vec<(usize, &str, bool)> = e.iter().map(|(d, m)| (*d, ty(m), m.contains_key("precompile"))).collect();
    assert_eq!(shape, vec![(0, "", false), (1, "firstCall", false), (2, "call", false), (2, "call", false), (3, "call", false)]);
    assert_eq!(e[2].1["msg.value"], "0xde0b6b3a7640000");
    assert_eq!(e[2].1["name"], "fallback");
}

#[test]
fn ext_gasless() {
    let n = nodes(&ext("gasless"));
    let b = &n[2].1;
    assert_eq!(b["exit"], "gasless");
    assert_eq!(b["error"], "out of gas");
    assert_eq!(b["reverted"], true);
    // the faulting SSTORE is not recorded; the parent's later SSTORE is
    assert_eq!(b["sload/sstore"].as_array().unwrap().len(), 1);
    assert_eq!(n[1].1["sload/sstore"][0][0], "sstore");
}

#[test]
#[cfg(feature = "tracking")]
fn ext_proxy_delegatecall() {
    let fx = load("proxy");
    let c = ctx("proxy", &fx, true);
    let mut t = parse(&fx.meta, &fx.trace, &c).unwrap();
    decode_abi_storage(&mut t, &fx.trace, &c);
    let n = nodes(&t);
    let d = &n[2].1;
    assert_eq!(ty(d), "delegatecall");
    assert_eq!(d["proxy"], "0x0000000000085d4780b73119b644ae5ecd22b376");
    assert_eq!(d["msg.sender"], "0x710295b5f326c2e47e6dd2e7f6b5b0f7c5ac2f24");
    assert_eq!(d["msg.value"], "0x0");
    assert_eq!(d["name"], "transfer");
    assert_eq!(d["decoded calldata"], json!(["0x830eba02481b20f07cbb988312e23f3ade93cc1e", 2018031817111227915404u128]));
    assert_eq!(d["decoded returnvalue"], json!([true]));
    let logs = d["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["topics"][0], "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef");
    let dec = d["sload/sstore_decoded"].as_array().unwrap();
    assert_eq!(dec[0][1][0], format!("{:064x}", 0x16));
}

#[test]
fn ext_transient_and_logs() {
    let n = nodes(&ext("transient_logs"));
    let r = &n[1].1;
    assert_eq!(r["tload/tstore"], json!([["tstore", "0x1", "0x7", r["tload/tstore"][0][3], r["tload/tstore"][0][4]],
        ["tload", "0x1", "0x7", r["tload/tstore"][1][3], r["tload/tstore"][1][4]]]));
    let logs = r["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0]["op"], "LOG1");
    assert_eq!(logs[0]["data"], format!("{:064x}", 0xabc));
    assert_eq!(logs[1]["topics"], json!([]));
}

#[test]
fn ext_eof_frames() {
    let n = nodes(&ext("eof"));
    let shape: Vec<(usize, &str)> = n.iter().map(|(d, m)| (*d, ty(m))).collect();
    assert_eq!(shape, vec![(0, ""), (1, "firstCall"), (2, "extcall"), (3, "extstaticcall"), (2, "extdelegatecall"), (2, "eofcreate")]);
    assert_eq!(n[2].1["msg.value"], "0x3");
    assert_eq!(n[4].1["proxy"], "0xaaaa00000000000000000000000000000000000a");
    assert_eq!(n[5].1["exit"], "returncontract");
    assert_eq!(n[5].1["addr"], "0xdddd00000000000000000000000000000000000d");
    assert_eq!(n[3].1["precompile"], true);
}

#[test]
fn tree_ops() {
    let t = ext("nested");
    assert_eq!(t.get_addresses().len(), 3);
    let parts = t.split_trace_tree("0xBBBB00000000000000000000000000000000000B", None);
    assert_eq!(parts.len(), 1);
    let mut f = t.clone();
    f.filter_by_addresses(&["0xbbbb00000000000000000000000000000000000b".into()]);
    assert_eq!(nodes(&f).len(), 3);
    let mut s = t.clone();
    s.internal_calls[0].clean_static_call();
    assert_eq!(s.internal_calls[0].internal_calls.len(), 1);
    let mut h = t.clone();
    h.hide_unnecessary_info();
    assert!(!h.internal_calls[0].internal_calls[0].info.contains_key("structLogsEnd"));
    let sa = t.simple_analyze(&["0xaaaa00000000000000000000000000000000000a".into(), "0xbbbb00000000000000000000000000000000000b".into()]);
    assert_eq!(sa[0].1, vec!["0xbbbb00000000000000000000000000000000000b".to_string()]);
    let rt = TraceTree::from_dict(&serde_json::from_str::<Value>(&t.to_json()).unwrap()).unwrap();
    assert_eq!(rt, t);
}

#[test]
fn ext_parses_and_decodes_every_fixture() {
    // Python crashes on gasless, eof (parse) and create, precompile, transient_logs (decode).
    for name in ALL {
        let fx = load(name);
        let c = ctx(name, &fx, true);
        let mut t = parse(&fx.meta, &fx.trace, &c).unwrap();
        decode_abi_storage(&mut t, &fx.trace, &c);
        let n = nodes(&t);
        assert!(n.len() >= 2, "{name}");
        assert!(n[1..].iter().all(|(_, m)| m.contains_key("sload/sstore_decoded") && m.contains_key("name")), "{name}");
        assert!(!t.visualize_ase_decoded().is_empty());
    }
}

#[test]
#[cfg(feature = "tracking")]
fn track_smoke() {
    use ot_parser::locator::Locator;
    let fx = load("nested");
    let mut p = VmtraceParser::with_ctx(ctx("nested", &fx, false));
    let t = p.parse_logs_meta("0xaaaa00000000000000000000000000000000000a", &fx.meta, &fx.trace).unwrap();
    let mut parts = t.split_trace_tree("0xaaaa00000000000000000000000000000000000a", None);
    assert_eq!(parts.len(), 1);
    let loc = Locator::function("transfer", "transfer", 1, vec![], None);
    let ds = p.track("0xaaaa00000000000000000000000000000000000a", &mut parts[0], &loc, Some(&fx.trace)).unwrap();
    assert_eq!(ds.len(), 1, "the CALL B.transfer(to, 7) amount argument");
    assert_eq!(ds[0].meta_data["value"], 7);
}

// ---------------- regressions from ot-difftest A2 fuzzing ----------------

fn step(op: &str, depth: u64, stack: &[&str], mem_words: usize, err: Option<&str>) -> Value {
    let mut m = json!({"pc": 0, "op": op, "gas": 1000, "gasCost": 3, "depth": depth,
        "stack": stack, "memory": vec!["11".repeat(32); mem_words]});
    if let Some(e) = err { m["error"] = json!(e) }
    m
}
fn synth(steps: Vec<Value>) -> (TxMeta, Trace) {
    let trace: Trace = serde_json::from_value(json!({"gas": 1, "failed": false, "returnValue": "", "structLogs": steps})).unwrap();
    let meta: TxMeta = serde_json::from_value(json!({"hash": "0x01", "from": "0x5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e",
        "to": "0x00000000000000000000000000000000c0de0000", "input": "0x", "value": "0x0", "gas": 1, "blockNumber": 1, "status": 1})).unwrap();
    (meta, trace)
}
const C2: &str = "0xc0de0002";

#[test]
fn reg_frame_closed_on_exceptional_halt_of_any_op() {
    // STATICCALL -> CREATE2 fails with "write protection"; depth drops 2 -> 1
    let (m, t) = synth(vec![
        step("STATICCALL", 1, &["0x0", "0x0", "0x0", "0x0", C2, "0x100"], 0, None),
        step("PUSH1", 2, &[], 0, None),
        step("CREATE2", 2, &["0x0", "0x0", "0x0", "0x0"], 0, Some("write protection")),
        step("SLOAD", 1, &["0x0", "0x7"], 0, None),
        step("STOP", 1, &["0x0", "0x5"], 0, None),
    ]);
    let n = nodes(&parse(&m, &t, &ParseCtx::default()).unwrap());
    assert_eq!(n.len(), 3, "no leaf for a CREATE2 that never executed");
    let sc = &n[2].1;
    assert_eq!((sc["structLogsEnd"].as_i64(), sc["exit"].as_str(), sc["error"].as_str()), (Some(2), Some("gasless"), Some("write protection")));
    assert_eq!(sc["reverted"], true);
    assert!(sc.get("sload/sstore").is_none());
    assert_eq!(n[1].1["sload/sstore"][0][1], "0x7", "the SLOAD belongs to the root frame");
}

#[test]
fn reg_calldata_past_msize_zero_padded_in_ext_only() {
    // DELEGATECALL argOff 0x1f argLen 0x44 with 0x40 bytes of memory
    let (m, t) = synth(vec![
        step("DELEGATECALL", 1, &["0x0", "0x0", "0x44", "0x1f", C2, "0x100"], 2, None),
        step("STOP", 2, &[], 0, None),
        step("STOP", 1, &["0x1"], 2, None),
    ]);
    let e = nodes(&parse(&m, &t, &ParseCtx::default()).unwrap());
    let cd = e[2].1["Raw calldata"].as_str().unwrap();
    assert_eq!(cd.len(), 0x44 * 2);
    assert_eq!(&cd[..66], "11".repeat(33));
    assert!(cd[66..].bytes().all(|b| b == b'0'));
    let c = nodes(&parse(&m, &t, &ParseCtx::python_compat()).unwrap());
    assert_eq!(c[2].1["Raw calldata"].as_str().unwrap().len(), 33 * 2, "Python extractMemory truncates");
}

#[test]
fn reg_failed_call_without_frame_is_reverted() {
    let (m, t) = synth(vec![
        step("CALL", 1, &["0x0", "0x0", "0x0", "0x0", "0x2ae", C2, "0x100"], 0, None),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    let n = nodes(&parse(&m, &t, &ParseCtx::default()).unwrap());
    assert_eq!(n[2].1["reverted"], true);
    assert_eq!(n[2].1["Raw returnvalue"], "");
}

#[test]
fn reg_huge_calldataload_offset_no_panic() {
    let (m, t) = synth(vec![
        step("CALLDATALOAD", 1, &["0xad56001500000000"], 0, None),
        step("CALLDATALOAD", 1, &["0x0"], 0, None),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    for c in [ParseCtx::default(), ParseCtx::python_compat()] { parse(&m, &t, &c).unwrap(); }
}

#[test]
fn reg_failed_create_addresses() {
    // CREATE2 that runs and fails (frame opened, parent gets 0) and CREATE with known nonce
    let (m, t) = synth(vec![
        step("CREATE2", 1, &["0x0", "0x0", "0x0", "0x0"], 0, None),
        step("REVERT", 2, &["0x0", "0x0"], 0, None),
        step("CREATE", 1, &["0x0", "0x0", "0x0", "0x0"], 0, None),
        step("REVERT", 2, &["0x0", "0x0"], 0, None),
        step("STOP", 1, &["0x0", "0x0"], 0, None),
    ]);
    let mut c = ParseCtx::default();
    c.nonces.insert("0x00000000000000000000000000000000c0de0000".into(), 1);
    let n = nodes(&parse(&m, &t, &c).unwrap());
    assert_eq!(n[2].1["addr"], ot_parser::create2_address("0xc0de0000", "0x0", "").unwrap());
    assert_eq!(n[3].1["addr"], ot_parser::create_address("0xc0de0000", 2), "nonce bumped by the CREATE2");
    assert_eq!((n[2].1["reverted"].as_bool(), n[3].1["reverted"].as_bool()), (Some(true), Some(true)));
}

#[test]
#[cfg(feature = "tracking")]
fn analyze_one_tx_smoke() {
    use ot_parser::Locator;
    let fx = load("nested");
    let loc = Locator::from_json(&json!({"targetFunc": "transfer", "type": "FUNCTION", "name": "transfer", "position": 1})).unwrap();
    assert!(Locator::from_json(&Value::Null).unwrap().is_none());
    let (exec, acc, split) = ot_parser::analyze_one_tx("0xAAAA00000000000000000000000000000000000A", &fx.meta, &fx.trace,
        &[loc], &[], &[], &ctx("nested", &fx, false)).unwrap();
    assert_eq!((exec.len(), acc.len(), split.len()), (1, 1, 1));
    assert_eq!(acc[0]["name"], "transfer");
    let d = &exec[0][0];
    assert_eq!(d.meta_data["targetFuncType"], "deposit");
    assert_eq!(d.meta_data["value"], 7);
    assert_eq!(d.meta_data["tx.origin"], "0x710295b5f326c2e47e6dd2e7f6b5b0f7c5ac2f24");
}

// ---------------- EVM version (fork) adaptation ----------------

fn at(fork: ot_core::Fork) -> ParseCtx {
    let mut c = ParseCtx::default();
    c.evm = ot_core::EvmEnv { fork, source: ot_core::ForkSource::Override, ..Default::default() };
    c
}
use ot_core::Fork;

#[test]
fn fork_point_evaluation_precompile_0x0a() {
    let (m, t) = synth(vec![
        step("STATICCALL", 1, &["0x20", "0x0", "0xc0", "0x0", "0xa", "0x100"], 7, None),
        step("STOP", 1, &["0x1"], 7, None),
    ]);
    let pre = nodes(&parse(&m, &t, &at(Fork::Shanghai)).unwrap());
    let post = nodes(&parse(&m, &t, &at(Fork::Cancun)).unwrap());
    assert!(pre[2].1.get("precompile").is_none(), "0x0a is an empty account before Cancun");
    assert_eq!(pre[2].1["Raw returnvalue"], "");
    assert_eq!(post[2].1["precompile"], true);
    assert_eq!(post[2].1["precompileName"], "pointEvaluation");
    assert_eq!(post[2].1["Raw returnvalue"], "11".repeat(32));
    assert_eq!((pre[0].1["evmVersion"].as_str(), post[0].1["evmVersion"].as_str()), (Some("shanghai"), Some("cancun")));
    // compat output is fork-agnostic and has no meta keys
    let c = nodes(&parse(&m, &t, &ParseCtx::python_compat()).unwrap());
    assert!(c[0].1.get("evmVersion").is_none() && c[0].1.get("client").is_none());
}

#[test]
fn fork_selfdestruct_eip6780() {
    // root SELFDESTRUCTs (not created in this tx); child created in tx SELFDESTRUCTs
    let (m, t) = synth(vec![
        step("CREATE", 1, &["0x0", "0x0", "0x0"], 0, None),
        step("PUSH1", 2, &[], 0, None),
        step("SELFDESTRUCT", 2, &["0xbe"], 0, None),
        step("PUSH20", 1, &["0xc0de0009"], 0, None),
        step("SELFDESTRUCT", 1, &["0xc0de0009", "0xbe"], 0, None),
    ]);
    let d = |f| {
        let n = nodes(&parse(&m, &t, &at(f)).unwrap());
        (n[1].1["selfdestruct"]["destroyed"].as_bool().unwrap(), n[2].1["selfdestruct"]["destroyed"].as_bool().unwrap())
    };
    assert_eq!(d(Fork::Shanghai), (true, true));
    assert_eq!(d(Fork::Cancun), (false, true), "EIP-6780: only same-tx contracts are deleted");
    let n = nodes(&parse(&m, &t, &at(Fork::Cancun)).unwrap());
    assert_eq!(n[2].1["selfdestruct"]["address"], "0x00000000000000000000000000000000c0de0009");
    assert_eq!(n[1].1["selfdestruct"]["beneficiary"], "0x00000000000000000000000000000000000000be");
}

#[test]
fn fork_undefined_opcode_is_invalid_exit() {
    // PUSH0 before Shanghai ends the frame like INVALID
    let (m, t) = synth(vec![
        step("CALL", 1, &["0x0", "0x0", "0x0", "0x0", "0x0", C2, "0x100"], 0, None),
        step("PUSH0", 2, &[], 0, Some("invalid opcode: PUSH0")),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    let london = nodes(&parse(&m, &t, &at(Fork::London)).unwrap());
    assert_eq!(london[2].1["exit"], "invalid");
    assert_eq!(london[2].1["reverted"], true);
    // default ctx (detected fork): the "invalid opcode" error alone marks the step as not executed
    let auto = nodes(&parse(&m, &t, &ParseCtx::default()).unwrap());
    assert_eq!(auto[2].1["exit"], "invalid", "\"invalid opcode\" error: the op did not execute");
    assert!(auto[0].1["evmVersion"].as_str().unwrap().parse::<Fork>().unwrap() >= Fork::Shanghai);
}

#[test]
fn fork_hex_opcode_name_is_invalid_exit() {
    let (m, t) = synth(vec![
        step("CALL", 1, &["0x0", "0x0", "0x0", "0x0", "0x0", C2, "0x100"], 0, None),
        step("opcode 0x5f not defined", 2, &[], 0, Some("invalid opcode: opcode 0x5f not defined")),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    let n = nodes(&parse(&m, &t, &ParseCtx::default()).unwrap());
    assert_eq!(n[2].1["exit"], "invalid");
    assert_ne!(n[0].1["evmVersion"], "eof");
}

/// `DUMP=<fixture> OUT=<file> cargo test -p ot-parser dump_decoded -- --ignored`
#[test]
#[ignore]
fn dump_decoded() {
    let name = std::env::var("DUMP").unwrap();
    let fx = load(&name);
    let c = ctx(&name, &fx, std::env::var("EXT").is_ok());
    let mut t = parse(&fx.meta, &fx.trace, &c).unwrap();
    decode_abi_storage(&mut t, &fx.trace, &c);
    std::fs::write(std::env::var("OUT").unwrap(), py_json_dumps(&t.to_dict())).unwrap();
}

#[test]
#[cfg(feature = "tracking")]
fn readme_tx_ext_decodes_leading_zero_slot() {
    let fx = load("readme_tx");
    let c = ctx("readme_tx", &fx, true);
    let mut t = parse(&fx.meta, &fx.trace, &c).unwrap();
    decode_abi_storage(&mut t, &fx.trace, &c);
    let d = &t.internal_calls[0].internal_calls[0].info["sload/sstore_decoded"];
    assert_eq!(d[2][1], json!([format!("{:064x}", 0xe), "CALLER-000000000000000000000000710295b5f326c2e47e6dd2e7f6b5b0f7c5ac2f24"]));
}

#[test]
fn reg_nonce_bump_rolled_back_with_reverted_frame() {
    // delegatecall frame (address(this) = root) CREATEs X, then reverts; root CREATE reuses the nonce
    let me = "0x00000000000000000000000000000000c0de0000";
    let x = ot_parser::create_address(me, 5);
    let (m, t) = synth(vec![
        step("DELEGATECALL", 1, &["0x0", "0x0", "0x0", "0x0", C2, "0x100"], 0, None),
        step("CREATE", 2, &["0x0", "0x0", "0x0"], 0, None),
        step("RETURN", 3, &["0x0", "0x0"], 0, None),
        step("REVERT", 2, &["0x0", "0x0", &x], 0, None),
        step("CREATE", 1, &["0x0", "0x0", "0x0", "0x0"], 0, None),
        step("REVERT", 2, &["0x0", "0x0"], 0, None),
        step("STOP", 1, &["0x0", "0x0"], 0, None),
    ]);
    let mut c = ParseCtx::default();
    c.nonces.insert(me.into(), 5);
    let n = nodes(&parse(&m, &t, &c).unwrap());
    let creates: Vec<_> = n.iter().filter(|(_, m)| ty(m) == "create").map(|(d, m)| (*d, m["addr"].as_str().unwrap().to_string())).collect();
    assert_eq!(creates, vec![(3, x.clone()), (2, x)], "the reverted frame's nonce bump is dropped");
    // pre-EIP-161 a new contract starts at nonce 0 (not observable here; smoke-test the fork path)
    parse(&m, &t, &at(Fork::Homestead)).unwrap();
}

#[test]
fn fork_inactive_delegatecall_is_invalid_exit_without_frame() {
    // Frontier: geth names the op but fails it with "invalid opcode: DELEGATECALL"
    let (m, t) = synth(vec![
        step("CALL", 1, &["0x0", "0x0", "0x0", "0x0", "0x0", C2, "0x100"], 0, None),
        step("DELEGATECALL", 2, &["0x0", "0x0", "0x0", "0x0", "0xc0de0003", "0x100"], 0, Some("invalid opcode: DELEGATECALL")),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    for c in [at(Fork::Frontier), ParseCtx::default()] {
        let n = nodes(&parse(&m, &t, &c).unwrap());
        assert_eq!(n.len(), 3, "no frame for the DELEGATECALL");
        assert_eq!((n[2].1["exit"].as_str(), n[2].1["reverted"].as_bool()), (Some("invalid"), Some(true)));
        assert_eq!(n[2].1["structLogsEnd"], 1);
    }
}

#[test]
fn reg_stack_underflow_create_is_error_exit() {
    // callee code starts with CREATE: empty stack, "stack underflow"; Python raises IndexError
    let (m, t) = synth(vec![
        step("CALL", 1, &["0x0", "0x0", "0x0", "0x0", "0x0", C2, "0x100"], 0, None),
        step("CREATE", 2, &[], 0, Some("stack underflow (0 <=> 3)")),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    let n = nodes(&parse(&m, &t, &ParseCtx::default()).unwrap());
    let shape: Vec<(usize, &str)> = n.iter().map(|(d, m)| (*d, ty(m))).collect();
    assert_eq!(shape, vec![(0, ""), (1, "firstCall"), (2, "call")]);
    assert_eq!(n[2].1["structLogsEnd"], 1);
    assert_eq!(n[2].1["reverted"], true);
    assert!(parse(&m, &t, &ParseCtx::python_compat()).is_err());
}

#[test]
fn reg_creation_tx_contract_nonce_is_one() {
    // the created address is in the pre-state with nonce 0; its inner CREATE uses nonce 1
    let a = "0x6295ee1b4f6dd65047762f924ecd367c17eabf8f";
    let (mut m, t) = synth(vec![
        step("CREATE", 1, &["0xd", "0x0", "0x0"], 0, None),
        step("REVERT", 2, &["0x20", "0x0"], 0, None),
        step("STOP", 1, &["0x0"], 0, None),
    ]);
    m.to = None;
    let mut c = ParseCtx::default();
    c.created_address = Some(a.into());
    c.nonces.insert(a.into(), 0);
    let n = nodes(&parse(&m, &t, &c).unwrap());
    assert_eq!(n[1].1["addr"], a);
    assert_eq!(n[2].1["addr"], ot_parser::create_address(a, 1));
    assert_eq!(n[2].1["addr"], "0x64e2ebd6405af8cb348aec519084d3fff42ebba6");
}
