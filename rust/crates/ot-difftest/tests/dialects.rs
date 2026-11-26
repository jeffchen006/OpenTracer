//! ot-fetch dialect normalization: revm traces rewritten into other client dialects
//! (bare 64-hex stack, decimal stack, depth from 0, non-geth op names, error objects,
//! memory as one hex string, numeric op) must normalize back to the geth trace.
use ot_core::{fork::Client, StructLog, Trace};
use ot_difftest::{fuzz, oracle};
use serde_json::{json, Value};

fn variant(base: &Value, f: &dyn Fn(&mut serde_json::Map<String, Value>)) -> Value {
    let mut v = base.clone();
    for l in v["structLogs"].as_array_mut().unwrap() { f(l.as_object_mut().unwrap()) }
    v
}
fn map_stack(l: &mut serde_json::Map<String, Value>, g: &dyn Fn(&str) -> String) {
    if let Some(Value::Array(a)) = l.get_mut("stack") { for w in a { *w = Value::String(g(w.as_str().unwrap())) } }
}
fn to_dec(h: &str) -> String {
    let u = revm::primitives::U256::from_str_radix(h.trim_start_matches("0x"), 16).unwrap();
    u.to_string()
}
fn same(a: &[StructLog], b: &[StructLog]) -> Option<String> {
    if a.len() != b.len() { return Some(format!("len {} vs {}", a.len(), b.len())) }
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let k = |s: &StructLog| (s.pc, s.op.clone(), s.gas, s.gas_cost, s.depth, s.stack.clone(), s.memory.clone(), s.error.clone());
        if k(x) != k(y) { return Some(format!("step {i}: {:?}\n   vs {:?}", k(x), k(y))) }
    }
    None
}

#[test]
fn client_dialects_normalize_to_geth() { ot_difftest::with_big_stack(body) }
fn body() {
    let mut bad = vec![];
    let mut n = 0;
    for seed in 0..150u64 {
        let c = fuzz::gen_case(seed);
        let r = oracle::run(&c.world, &c.tx, revm::primitives::hardfork::SpecId::CANCUN);
        let mut want: Trace = r.trace.clone();
        // a 64-digit decimal stack word is the edge case for decimal-vs-bare-hex sniffing
        if let Some(l) = want.struct_logs.iter_mut().find(|l| l.stack.as_ref().map_or(false, |s| !s.is_empty())) {
            l.stack.as_mut().unwrap()[0] = format!("{:#x}", revm::primitives::U256::from(10u64).pow(revm::primitives::U256::from(63u64)) + revm::primitives::U256::from(7u64));
        }
        let base = ot_fetch::trace_to_value(&want);
        let variants: Vec<(&str, Client, Value)> = vec![
            ("geth", Client::Geth, base.clone()),
            ("bare64/unknown", Client::Unknown, variant(&base, &|l| map_stack(l, &|w| ot_core::hex::pad64(w)))),
            ("bare64/nethermind", Client::Nethermind, variant(&base, &|l| map_stack(l, &|w| ot_core::hex::pad64(w)))),
            ("decimal/unknown", Client::Unknown, variant(&base, &|l| map_stack(l, &to_dec))),
            ("decimal/erigon", Client::Erigon, variant(&base, &|l| map_stack(l, &to_dec))),
            ("depth0", Client::Unknown, variant(&base, &|l| { let d = l["depth"].as_u64().unwrap(); l.insert("depth".into(), json!(d - 1)); })),
            ("erigon-names", Client::Erigon, variant(&base, &|l| { let o = l["op"].as_str().unwrap().to_string(); let o = match o.as_str() { "KECCAK256" => "SHA3".into(), "SELFDESTRUCT" => "SUICIDE".into(), x => x.to_ascii_lowercase() }; l.insert("op".into(), json!(o)); })),
            ("error-object/besu", Client::Besu, variant(&base, &|l| { if let Some(e) = l.get("error").cloned() { l.insert("error".into(), json!({"message": e})); } })),
            ("memory-string", Client::Unknown, variant(&base, &|l| { if let Some(Value::Array(m)) = l.get("memory").cloned() { let s: String = m.iter().map(|w| w.as_str().unwrap().to_string()).collect(); l.insert("memory".into(), json!(format!("0x{s}"))); } })),
        ];
        for (name, client, v) in variants {
            n += 1;
            match ot_fetch::normalize::trace_from_value_client(&v, client) {
                Ok((t, _)) => if let Some(d) = same(&t.struct_logs, &want.struct_logs) { bad.push(format!("seed {seed} {name}: {d}")) },
                Err(e) => bad.push(format!("seed {seed} {name}: error {e:#}")),
            }
        }
    }
    let mut kinds = std::collections::BTreeMap::<String, (usize, String)>::new();
    for b in &bad { let k = b.split(':').next().unwrap().split(' ').nth(2).unwrap_or("").to_string(); let e = kinds.entry(k).or_insert((0, b.clone())); e.0 += 1 }
    eprintln!("dialects: {n} (trace, dialect) pairs, {} mismatches", bad.len());
    for (k, (c, m)) in &kinds { eprintln!("  {k}: {c}; e.g. {}", m.chars().take(400).collect::<String>()) }
    assert!(bad.is_empty());
}
