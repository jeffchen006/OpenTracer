use ot_core::{StructLog, OPCODES};
use ot_tracker::*;
use serde_json::Value;

fn sl(op: &str, stack: &[&str]) -> StructLog {
    StructLog { op: op.into(), depth: 1, stack: Some(stack.iter().map(|s| s.to_string()).collect()), ..Default::default() }
}

#[test]
fn step_effect_every_table_entry() {
    let mut n = 0;
    for o in OPCODES.iter().flatten() {
        let e = step_effect(&sl(o.name, &[]), None);
        match o.name {
            "DUPN" => assert_eq!(e, StepEffect { pops: 0, pushes: 1 }),
            "SWAPN" | "EXCHANGE" | "CALLF" | "RETF" | "JUMPF" => assert_eq!(e, StepEffect::default()),
            _ => assert_eq!((e.pops, e.pushes), (o.inputs as usize, o.outputs as usize), "{}", o.name),
        }
        n += 1;
    }
    assert!(n >= 165);
    // aliases and unknown names never panic
    assert_eq!(step_effect(&sl("SHA3", &[]), None), StepEffect { pops: 2, pushes: 1 });
    assert_eq!(step_effect(&sl("DIFFICULTY", &[]), None), StepEffect { pops: 0, pushes: 1 });
    assert_eq!(step_effect(&sl("opcode 0x0c not defined", &[]), None), StepEffect::default());
}

#[test]
fn step_effect_inferred_eof() {
    let cur = sl("DUPN", &["0xa", "0xb", "0xc", "0xd"]);
    let nxt = sl("STOP", &["0xa", "0xb", "0xc", "0xd", "0xb"]);
    assert_eq!(step_effect(&cur, Some(&nxt)), StepEffect { pops: 3, pushes: 4 });
    let cur = sl("SWAPN", &["0xa", "0xb", "0xc", "0xd"]);
    let nxt = sl("STOP", &["0xd", "0xb", "0xc", "0xa"]);
    assert_eq!(step_effect(&cur, Some(&nxt)), StepEffect { pops: 4, pushes: 4 });
    let cur = sl("CALLF", &["0x1", "0x2"]);
    let nxt = sl("STOP", &["0x1", "0x2", "0x3", "0x4"]);
    assert_eq!(step_effect(&cur, Some(&nxt)), StepEffect { pops: 0, pushes: 2 });
    let nxt = sl("STOP", &[]);
    assert_eq!(step_effect(&cur, Some(&nxt)), StepEffect { pops: 2, pushes: 0 });
}

#[test]
fn carpenter_matches_python_where_defined() {
    let py: Value = serde_json::from_str(include_str!("stack_carpenter_py.json")).unwrap();
    let c = StackCarpenter::new();
    for (k, v) in py["in"].as_object().unwrap() {
        assert_eq!(c.opcode2_input_stack_length(k), v.as_u64().unwrap() as usize, "{k}");
    }
    for (k, v) in py["out"].as_object().unwrap() {
        assert_eq!(c.opcode2_output_stack_length(k), v.as_u64().unwrap() as usize, "{k}");
    }
    // ops Python lacks
    for (op, i, o) in [("TLOAD", 1, 1), ("TSTORE", 2, 0), ("MCOPY", 3, 0), ("BLOBHASH", 1, 1), ("BLOBBASEFEE", 0, 1), ("PREVRANDAO", 0, 1), ("CLZ", 1, 1)] {
        assert_eq!((c.opcode2_input_stack_length(op), c.opcode2_output_stack_length(op)), (i, o), "{op}");
    }
}

/// Every opcode in the table runs through the tracker without panic and
/// leaves the tracker stack at the height the table predicts.
#[test]
fn tracker_handles_every_opcode() {
    for o in OPCODES.iter().flatten() {
        let stack: Vec<String> = (0..20).map(|i| format!("0x{:x}", i + 1)).collect();
        let stack_ref: Vec<&str> = stack.iter().map(|s| s.as_str()).collect();
        let cur = sl(o.name, &stack_ref);
        let mut t = Tracker::new("0xc0ffee");
        for _ in 0..20 { t.stack_tracker.push(StackEntry::new(32)) }
        t.step(&cur, None);
        let e = step_effect(&cur, None);
        if matches!(o.name, "STOP" | "REVERT") { assert_eq!(t.stack_entries().len(), 20); continue }
        assert_eq!(t.stack_entries().len(), 20 - e.pops + e.pushes, "{}", o.name);
    }
}

#[test]
fn new_opcodes_track_sources() {
    let mut t = Tracker::new("0xc0ffee");
    // CALLDATALOAD 4 -> MSTORE 0 -> MCOPY 0x20 <- 0 (32) -> MLOAD 0x20
    t.step(&sl("PUSH1", &[]), Some(&sl("CALLDATALOAD", &["0x4"])));
    t.step(&sl("CALLDATALOAD", &["0x4"]), Some(&sl("PUSH0", &["0x99"])));
    t.step(&sl("PUSH0", &["0x99"]), None);
    t.step(&sl("MSTORE", &["0x99", "0x0"]), None);
    for _ in 0..3 { t.step(&sl("PUSH1", &[]), None) }
    t.step(&sl("MCOPY", &["0x20", "0x0", "0x20"]), None);
    t.step(&sl("PUSH1", &[]), None);
    t.step(&sl("MLOAD", &["0x20"]), Some(&sl("TSTORE", &["0x5"])));
    assert_eq!(t.stack()[0].to_string(), "[msg.data+4-36]");
    t.step(&sl("PUSH1", &[]), None);
    t.step(&sl("TSTORE", &["0x5", "0x7"]), None);
    assert_eq!(t.transient_changes.len(), 1);
    assert_eq!(t.transient_changes[0].value_src.as_ref().unwrap().get_interval_all().to_string(), "[msg.data+4-36]");
    t.step(&sl("PUSH1", &[]), None);
    t.step(&sl("TLOAD", &["0x7"]), Some(&sl("STOP", &["0x5"])));
    assert_eq!(t.stack().last().unwrap().to_string(), "[TLOAD+00000007]");
    t.step(&sl("BLOBBASEFEE", &[]), Some(&sl("STOP", &["0x1"])));
    t.step(&sl("PREVRANDAO", &[]), Some(&sl("STOP", &["0x1"])));
    t.step(&sl("CLZ", &["0x1"]), None);
    t.step(&sl("ADD", &["0x1", "0x1"]), None);
    assert_eq!(t.stack().last().unwrap().to_string(), "[BLOBBASEFEE, PREVRANDAO]");
    assert!(t.warnings.is_empty(), "{:?}", t.warnings);
}

#[test]
fn prune_like_python() {
    let mut s = sl("ADD", &["0x1", "0x2", "0x3", "0x4"]);
    s.gas_cost = Some(3);
    s.memory = Some(vec!["00".repeat(32)]);
    let p = prune_struct_log(&s, Some("PUSH1"), false);
    assert_eq!(p.stack.as_ref().unwrap(), &vec!["0x3".to_string(), "0x4".to_string()]);
    assert_eq!(p.gas_cost, None);
    assert_eq!(p.memory, None);
    // needed length 0 keeps the full stack (Python `del s[:-0]`)
    let p = prune_struct_log(&sl("JUMPDEST", &["0x1", "0x2"]), Some("POP"), false);
    assert_eq!(p.stack.unwrap().len(), 2);
    // decimal words become hex; memory kept after CALLDATACOPY
    let mut s = sl("POP", &["255"]);
    s.memory = Some(vec![]);
    let p = prune_struct_log(&s, Some("CALLDATACOPY"), false);
    assert_eq!(p.stack.unwrap(), vec!["0xff".to_string()]);
    assert!(p.memory.is_some());
    // full trace keeps stack and gasCost
    let mut s = sl("ADD", &["0x1", "0x2", "0x3"]);
    s.gas_cost = Some(3);
    let p = prune_struct_log(&s, None, true);
    assert_eq!((p.stack.unwrap().len(), p.gas_cost), (3, Some(3)));
}

#[test]
fn datasource_display() {
    use ot_tracker::datasource::{Atom, DataSource, Source};
    let mut d = DataSource::with(Source::Tuple(vec![Atom::s("msg.data"), Atom::i(4), Atom::i(36), Atom::i(5), Atom::i(1)]));
    d.add_opcode(Source::Tuple(vec![Atom::s("CALLER"), Atom::s("0xabc"), Atom::i(2)]), None);
    d.add_opcode(Source::Tuple(vec![Atom::s("0xc"), Atom::s("Mapping"), Atom::s("00000003"), Atom::s("CALLER-0x1"), Atom::i(-1), Atom::s("0x0"), Atom::i(3)]), None);
    d.add_opcode(Source::Tuple(vec![Atom::s("SHA3-64"), Atom::s("ab12cd34"), Atom::i(3)]), None);
    let f: serde_json::Map<String, Value> = serde_json::from_str(r#"{"name":"transfer","inputs":["0xab",5,true]}"#).unwrap();
    d.add_func(f, None);
    assert_eq!(d.to_string(), "[msg.data+4-36, CALLER, SLOAD+(Mapping0003[CALLER-0x1]-1), SHA3-64-cd34, transfer(['0xab', 5, True])]");
    assert!(d.find("CALLER") && d.find("transfer") && !d.find("SHA3"));
}

#[test]
fn fork_gate_london_vs_shanghai() {
    use ot_core::fork::EvmEnv;
    use ot_core::Fork;
    let logs = [sl("PUSH0", &[]), sl("DIFFICULTY", &["0x0"]), sl("STOP", &["0x0", "0x5"])];
    let run = |fork: Fork| {
        let env = EvmEnv { fork, ..Default::default() };
        let mut t = Tracker::with_env("0xc0ffee", &env);
        for i in 0..2 {
            if t.halted { break }
            t.step(&logs[i], logs.get(i + 1));
        }
        t
    };
    let sh = run(Fork::Shanghai);
    assert_eq!(sh.stack_entries().len(), 2);
    assert_eq!(sh.stack()[1].to_string(), "[DIFFICULTY]"); // geth name, even after the Merge
    assert!(!sh.halted);
    let lo = run(Fork::London);
    assert_eq!(lo.stack_entries().len(), 0);
    assert!(lo.halted && lo.warnings[0].contains("undefined at london"), "{:?}", lo.warnings);
    assert_eq!(step_effect_at(&logs[0], None, Fork::London), StepEffect::default());
    assert_eq!(step_effect_at(&logs[0], None, Fork::Shanghai), StepEffect { pops: 0, pushes: 1 });
    // default tracker keeps the Python string
    let mut t = Tracker::new("0xc0ffee");
    t.step(&logs[1], Some(&logs[2]));
    assert_eq!(t.stack()[0].to_string(), "[DIFFICULTY]");
    // with an env the geth name is used whatever the trace printed
    let env = EvmEnv { fork: Fork::Shanghai, ..Default::default() };
    let mut t = Tracker::with_env("0xc0ffee", &env);
    t.step(&sl("PREVRANDAO", &[]), Some(&logs[2]));
    assert_eq!(t.stack()[0].to_string(), "[DIFFICULTY]");
    // modern geth: inactive op printed by mnemonic + "invalid opcode" error
    let mut bad = sl("PUSH0", &["0x1"]);
    bad.error = Some(Value::String("invalid opcode: PUSH0".into()));
    assert_eq!(step_effect(&bad, None), StepEffect::default());
    let mut t = Tracker::new("0xc0ffee");
    t.stack_tracker.push(StackEntry::new(32));
    t.step(&bad, None);
    assert!(t.halted && t.stack_entries().len() == 1);
}
