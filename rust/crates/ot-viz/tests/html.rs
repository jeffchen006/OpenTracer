//! HTML viewer: well-formedness, embedded data consistency, JS data layer
//! (run under node when available).
#[path = "synth/mod.rs"]
mod synth;
use serde_json::Value;

const VOID: &[&str] = &["meta", "input", "br", "hr", "img", "link", "col", "wbr", "source"];

/// Minimal HTML5 tag-balance checker (raw text in script/style skipped).
fn well_formed(h: &str) -> Result<(), String> {
    let mut st: Vec<String> = vec![];
    let mut i = 0;
    let b = h.as_bytes();
    while let Some(p) = h[i..].find('<') {
        let s = i + p;
        if h[s..].starts_with("<!--") {
            i = s + h[s..].find("-->").ok_or("unclosed comment")? + 3;
            continue;
        }
        if h[s..].starts_with("<!") {
            i = s + h[s..].find('>').unwrap() + 1;
            continue;
        }
        let e = s + h[s..].find('>').ok_or("unclosed tag")?;
        let inner = &h[s + 1..e];
        let close = inner.starts_with('/');
        let name: String = inner.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        if name.is_empty() {
            return Err(format!("bad tag at {s}: {}", &h[s..(s + 20).min(h.len())]));
        }
        i = e + 1;
        if close {
            match st.pop() {
                Some(t) if t == name => {}
                t => return Err(format!("</{name}> closes {t:?} at {s}")),
            }
        } else if !VOID.contains(&name.as_str()) && !inner.ends_with('/') {
            if name == "script" || name == "style" {
                let end = format!("</{name}>");
                let j = h[i..].find(&end).ok_or(format!("unclosed {name}"))?;
                if name == "script" && h[i..i + j].contains("<script") {
                    return Err("nested <script".into());
                }
                i += j + end.len();
            } else {
                st.push(name);
            }
        }
        let _ = b;
    }
    if st.is_empty() { Ok(()) } else { Err(format!("unclosed {st:?}")) }
}

fn data(h: &str) -> Value {
    let a = h.find("id=\"ot-data\">").unwrap() + 13;
    let e = a + h[a..].find("</script>").unwrap();
    serde_json::from_str(&h[a..e]).unwrap()
}

#[test]
fn html_well_formed_and_consistent() {
    let (tree, trace) = synth::sample(5);
    let h = ot_viz::render_html(&tree, Some(&trace));
    well_formed(&h).unwrap();
    assert!(!h.contains("http://") && !h.contains("https://"), "must be offline");
    let d = data(&h);
    let fr = d["frames"].as_array().unwrap();
    assert_eq!(fr.len(), 11); // meta + 10 frames
    let by = |a: &str, t: &str| fr.iter().find(|f| f["a"] == a && f["t"] == t).unwrap();
    // reverted hook frame detected from REVERT op
    assert_eq!(by(synth::HOOK, "CALL")["r"], true);
    assert_eq!(by(synth::TOKEN_A, "CALL")["r"], false);
    // EOA value call: no steps, value kept
    let eoa = by(synth::EOA, "CALL");
    assert!(eoa["s"].is_null());
    assert_eq!(eoa["v"], "10000000000000000");
    // events derived from trace incl. transient storage + logs
    let root = by(synth::ROUTER, "CALL");
    let ops: Vec<&str> = root["ev"].as_array().unwrap().iter().map(|e| e[0].as_str().unwrap()).collect();
    assert_eq!(ops, ["tload", "tstore", "tstore"]);
    let tok = by(synth::TOKEN_A, "CALL");
    let lg = &tok["lg"][0];
    assert_eq!(lg["topics"].as_array().unwrap().len(), 3);
    assert_eq!(lg["data"], format!("0x{:0>64}", "f4240"));
    assert_eq!(by(synth::NEW, "CREATE2")["ev"][0][0], "sstore");
    // gas used of a frame = inclusive, below the parent
    let pair = by(synth::PAIR, "CALL").clone();
    let dele = by(synth::IMPL, "DELEGATECALL");
    assert!(dele["gu"].as_u64().unwrap() < pair["gu"].as_u64().unwrap());
    assert_eq!(d["trace"]["n"].as_u64().unwrap() as usize, trace.struct_logs.len());
}

#[test]
fn html_without_trace_and_escaping() {
    let (mut tree, _) = synth::sample(1);
    tree.internal_calls[0].info.insert("name".into(), Value::String("</script><b>x".into()));
    let h = ot_viz::render_html(&tree, None);
    well_formed(&h).unwrap();
    assert!(!h.contains("</script><b>"));
    assert!(data(&h)["trace"].is_null());
}

#[test]
fn js_data_layer_matches_trace() {
    if std::process::Command::new("node").arg("--version").output().is_err() {
        eprintln!("node not found; skipped");
        return;
    }
    let (tree, trace) = synth::sample(30);
    let dir = std::env::temp_dir().join(format!("ot-viz-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (hp, tp) = (dir.join("t.html"), dir.join("t.json"));
    std::fs::write(&hp, ot_viz::render_html(&tree, Some(&trace))).unwrap();
    std::fs::write(&tp, serde_json::to_string(&trace).unwrap()).unwrap();
    let js = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/js_check.cjs");
    let o = std::process::Command::new("node").arg(js).arg(&hp).arg(&tp).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

#[test]
fn extended_parser_keys() {
    use serde_json::json;
    let (mut tree, _) = synth::sample(1);
    let hook = tree.internal_calls[0].internal_calls.iter_mut().find(|c| c.info["addr"] == synth::HOOK).unwrap();
    hook.info.insert("exit".into(), json!("revert"));
    hook.info.insert("reverted".into(), json!(true));
    hook.info.insert("error".into(), json!("execution reverted"));
    hook.info.insert("tload/tstore".into(), json!([["tstore", "0x1", "0x2", 7, 9]]));
    hook.info.insert("logs".into(), json!([{"op": "LOG1", "topics": ["0xaa"], "data": "beef", "pc": 1, "ii": 2}]));
    // child that returned normally inside a reverted parent: propagated flag only
    let mut child = ot_core::TraceTree::new(serde_json::from_value(json!({"type": "call", "addr": "0x9", "exit": "return", "reverted": true})).unwrap());
    child.info.insert("precompile".into(), json!(true));
    hook.internal_calls.push(child);
    let a = ot_viz::render_ansi(&tree, false);
    assert!(a.contains("\x1b[31m0x00000000000000000000000000000000deadbeef"), "own revert red");
    assert!(a.contains("[\x1b[35mtstore\x1b[0m] 0x1: 0x2"));
    assert!(a.contains("0xbeef"));
    assert!(!a.contains("\x1b[31m0x9"), "propagated revert not red");
    let h = ot_viz::render_html(&tree, None);
    let d = data(&h);
    let fr = d["frames"].as_array().unwrap();
    let c = fr.iter().find(|f| f["a"] == "0x9").unwrap();
    assert_eq!(c["r"], false);
    assert_eq!(c["pre"], true);
    let hk = fr.iter().find(|f| f["a"] == synth::HOOK).unwrap();
    assert_eq!(hk["r"], true);
    assert_eq!(hk["err"], "execution reverted");
    assert!(hk["ev"].as_array().unwrap().iter().any(|e| e[0] == "tstore"));
}

#[test]
fn evm_env_adaptation() {
    use ot_core::{DetectInput, EvmEnv, Fork};
    let (tree, mut trace) = synth::sample(1);
    trace.struct_logs[1].op = "DIFFICULTY".into(); // pre-Merge name accepted
    let env = EvmEnv::detect(DetectInput {
        override_fork: Some(Fork::London),
        chain_id: Some(1),
        client_version: Some("Geth/v1.10.8-stable/linux-amd64/go1.16"),
        ..Default::default()
    });
    let h = ot_viz::render_html_env(&tree, Some(&trace), Some(&env));
    well_formed(&h).unwrap();
    let d = data(&h);
    assert_eq!(d["env"]["badge"], "london · chain 1 · geth · override");
    assert_eq!(d["opn"][0x44], "DIFFICULTY");
    assert_eq!(d["opu"][0x5c], 1, "TLOAD undefined at london");
    assert_eq!(d["opu"][0x54], 0);
    assert_eq!(d["opu"][0x0c], 2);
    let pre = d["frames"].as_array().unwrap().iter().find(|f| f["a"] == "0x0000000000000000000000000000000000000001").unwrap();
    assert_eq!(pre["pk"], "ecrecover");
    // default: latest fork names, nothing flagged except non-opcodes
    let d0 = data(&ot_viz::render_html(&tree, Some(&trace)));
    assert_eq!(d0["opn"][0x44], "PREVRANDAO");
    assert_eq!(d0["opu"][0x5c], 0);
    assert!(d0["env"].is_null());
    // ANSI: badge + precompile name; Python text unchanged
    let a = ot_viz::render_ansi_env(&tree, false, Some(&env));
    assert!(a.contains("[london · chain 1 · geth · override]"));
    assert!(a.contains("ecrecover"));
    assert!(!ot_viz::render_text(&tree, false).contains("ecrecover"));
}

#[test]
fn decoded_slots_and_local_parser_keys() {
    use serde_json::json;
    let (mut tree, trace) = synth::sample(1);
    let tok = tree.internal_calls[0].internal_calls.iter_mut().find(|c| c.info["addr"] == synth::TOKEN_A).unwrap();
    let ii = tok.info["sload/sstore"][0][4].clone();
    tok.info.insert("sload/sstore_decoded".into(), json!([["sload", ["00000000000000000000000000000000000000000000000000000000000000a0", "balanceOf[0xbeef1]"], "0x2dc6c0", 0, ii]]));
    let d = data(&ot_viz::render_html(&tree, Some(&trace)));
    let f = d["frames"].as_array().unwrap().iter().find(|f| f["a"] == synth::TOKEN_A).unwrap();
    assert_eq!(f["ev"][0][1][1], "balanceOf[0xbeef1]");
    // local parser: root "create(2)", only "sstore": [[key, value, pc]]
    let mut t = ot_core::TraceTree::new(serde_json::from_value(json!({"type": "create(2)", "addr": "0x5", "sstore": [["0x1", "0x2", 9]]})).unwrap());
    t.internal_calls.clear();
    let d = data(&ot_viz::render_html(&t, None));
    assert_eq!(d["frames"][0]["ev"][0], json!(["sstore", "0x1", "0x2", 9]));
}

#[test]
fn invalid_opcode_step_flagged() {
    let (tree, mut trace) = synth::sample(1);
    trace.struct_logs[3].error = Some(serde_json::json!("invalid opcode: PUSH0"));
    let d = data(&ot_viz::render_html(&tree, Some(&trace)));
    assert_eq!(d["trace"]["inv"]["3"], 1);
    assert!(d["trace"]["inv"].get("2").is_none());
}
