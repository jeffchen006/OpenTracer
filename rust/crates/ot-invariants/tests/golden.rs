//! Golden tests: compare against stdout saved from the Python originals by
//! `tests/golden/gen.py` (Python is not run here).

use num_bigint::BigInt;
use ot_invariants::pprint::PrettyPrinter;
use ot_invariants::pyobj::{int_truediv, repr, Py, PyDict};
use ot_invariants::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn golden_dir() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden") }

fn strs(v: &Value) -> Vec<&str> { v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default() }

fn run(case: &Value, out: &mut Vec<u8>) -> Result<()> {
    let svc = JsonServices(case["services"].clone());
    let a = &case["args"];
    match case["func"].as_str().unwrap() {
        "inferGasControl" => infer_gas_control(out, &svc, &a[0]),
        "inferAccessControl" => infer_access_control(out, &svc, &a[0]),
        "inferSpecialStorage" => infer_special_storage(out, &svc, &a[0]),
        "inferTimeLocks" => infer_time_locks(out, &svc, &a[0], &strs(&a[1]), &strs(&a[2])),
        "inferReentrancy" => infer_reentrancy(out, &svc, &a[0], &strs(&a[1]), &strs(&a[2])),
        "inferDataFlows" => infer_data_flows(out, &svc, &a[0], &strs(&a[1]), &strs(&a[2])),
        "inferMoneyFlows" => infer_money_flows(out, &svc, &a[0], a[1].as_str().unwrap(), a[2].as_str().unwrap()),
        "inferOracleRange" => infer_oracle_range(out, &svc, &strs(&a[0])),
        "precheck" => data_flow_infer::precheck(out, &a[0]),
        f => panic!("unknown func {f}"),
    }
}

fn check_status(status: &str, res: &Result<()>) -> std::result::Result<(), String> {
    let mut l = status.splitn(2, '\n');
    let (kind, detail) = (l.next().unwrap_or(""), l.next().unwrap_or(""));
    match (kind, res) {
        ("ok", Ok(())) => Ok(()),
        ("exit", Err(InvError::Exit(e))) if e.to_string() == detail => Ok(()),
        ("exception", Err(e)) if e.kind() == detail => Ok(()),
        _ => Err(format!("status: want {status:?}, got {res:?}")),
    }
}

#[test]
fn golden_cases() {
    let dir = golden_dir().join("cases");
    let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    names.sort();
    assert!(names.len() >= 30, "missing fixtures in {}", dir.display());
    let mut fails = vec![];
    let mut modules = std::collections::BTreeSet::new();
    for p in &names {
        let case: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        modules.insert(case["module"].as_str().unwrap().to_string());
        let want = std::fs::read_to_string(p.with_extension("txt")).unwrap();
        let status = std::fs::read_to_string(p.with_extension("status")).unwrap();
        let mut out = vec![];
        let res = run(&case, &mut out);
        let got = String::from_utf8(out).unwrap();
        let name = p.file_stem().unwrap().to_string_lossy().to_string();
        if got != want {
            let line = got.lines().zip(want.lines()).position(|(a, b)| a != b);
            fails.push(format!("{name}: stdout differs (first differing line {line:?})\n--- got\n{got}\n--- want\n{want}"));
        }
        if let Err(e) = check_status(&status, &res) {
            fails.push(format!("{name}: {e}"));
        }
    }
    assert_eq!(modules.len(), 8, "every module covered: {modules:?}");
    assert!(fails.is_empty(), "{} of {} cases failed:\n{}", fails.len(), names.len(), fails.join("\n"));
}

fn f64_hex(s: &str) -> f64 { f64::from_bits(u64::from_str_radix(s, 16).unwrap()) }

fn dec(v: &Value) -> Py {
    let a = v.as_array().unwrap();
    match a[0].as_str().unwrap() {
        "n" => Py::None,
        "b" => Py::Bool(a[1].as_bool().unwrap()),
        "i" => Py::Int(a[1].as_str().unwrap().parse::<BigInt>().unwrap()),
        "f" => Py::Float(f64_hex(a[1].as_str().unwrap())),
        "s" => Py::s(a[1].as_str().unwrap()),
        "l" => Py::List(a[1].as_array().unwrap().iter().map(dec).collect()),
        "t" => Py::Tuple(a[1].as_array().unwrap().iter().map(dec).collect()),
        "d" => Py::Dict(PyDict(
            a[1].as_array().unwrap().iter().map(|kv| (dec(&kv[0]), dec(&kv[1]))).collect(),
        )),
        t => panic!("bad tag {t}"),
    }
}

fn pyops() -> Value {
    serde_json::from_str(&std::fs::read_to_string(golden_dir().join("pyops.json")).unwrap()).unwrap()
}

#[test]
fn golden_pprint_and_repr() {
    let ops = pyops();
    let mut fails = vec![];
    let mut n = 0;
    for c in ops["values"].as_array().unwrap() {
        let v = dec(&c["value"]);
        if repr(&v) != c["repr"].as_str().unwrap() {
            fails.push(format!("repr: got {} want {}", repr(&v), c["repr"]));
        }
        for p in c["pformat"].as_array().unwrap() {
            n += 1;
            let pp = PrettyPrinter { indent: p[0].as_u64().unwrap() as usize, width: p[1].as_u64().unwrap() as usize, sort_dicts: true };
            let got = pp.pformat(&v);
            if got != p[2].as_str().unwrap() {
                fails.push(format!("pformat(indent={}, width={}):\n--- got\n{got}\n--- want\n{}", p[0], p[1], p[2].as_str().unwrap()));
            }
        }
    }
    assert!(n > 1000);
    assert!(fails.is_empty(), "{} failures:\n{}", fails.len(), fails.iter().take(5).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn golden_int_truediv_and_float_repr() {
    let ops = pyops();
    for d in ops["truediv"].as_array().unwrap() {
        let a: BigInt = d[0].as_str().unwrap().parse().unwrap();
        let b: BigInt = d[1].as_str().unwrap().parse().unwrap();
        let got = int_truediv(&a, &b).unwrap();
        assert_eq!(got.to_bits(), f64_hex(d[2].as_str().unwrap()).to_bits(), "{a} / {b}");
    }
    for f in ops["float_repr"].as_array().unwrap() {
        let x = f64_hex(f[0].as_str().unwrap());
        assert_eq!(ot_invariants::pyobj::float_repr(x), f[1].as_str().unwrap(), "{x:e}");
    }
}

#[test]
fn golden_numpy_mean_std() {
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(golden_dir().join("numpy.json")).unwrap()).unwrap();
    let cases = cases.as_array().unwrap();
    assert!(cases.len() >= 20);
    for c in cases {
        let data: Vec<f64> = c["data"].as_array().unwrap().iter().map(|h| f64_hex(h.as_str().unwrap())).collect();
        let (m, s) = (numpy::mean(&data), numpy::std(&data));
        let (wm, ws) = (f64_hex(c["mean"].as_str().unwrap()), f64_hex(c["std"].as_str().unwrap()));
        assert_eq!(m.to_bits(), wm.to_bits(), "mean n={} got {m:e} want {wm:e}", data.len());
        assert!(s.to_bits() == ws.to_bits() || (s.is_nan() && ws.is_nan()), "std n={} got {s:e} want {ws:e}", data.len());
    }
}

#[test]
fn gas_control_fork_note() {
    // Same table as gas_basic, blocks on both sides of Berlin (12_244_000).
    let p = golden_dir().join("cases").join("gas_basic.json");
    let case: Value = serde_json::from_str(&std::fs::read_to_string(p.clone()).unwrap()).unwrap();
    let want = std::fs::read_to_string(p.with_extension("txt")).unwrap();
    let mut services = case["services"].clone();
    let mut blocks = serde_json::Map::new();
    for (i, e) in case["args"][0][0][1].as_array().unwrap().iter().enumerate() {
        let b = if i < 2 { 12_000_000u64 } else { 13_000_000 };
        blocks.insert(e[0].as_str().unwrap().to_string(), Value::from(b));
    }
    services["tx_block"] = Value::Object(blocks);
    let svc = JsonServices(services);

    let mut out = vec![];
    infer_gas_control_at(&mut out, &svc, &case["args"][0], None).unwrap();
    let got = String::from_utf8(out).unwrap();
    assert!(got.starts_with(&want));
    let extra = &got[want.len()..];
    assert!(extra.starts_with("Note: training transactions span the Berlin fork"), "{extra}");
    assert_eq!(extra.lines().count(), 1);

    let mut out = vec![];
    infer_gas_control_at(&mut out, &svc, &case["args"][0], Some(ot_core::Fork::London)).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), want);
}
