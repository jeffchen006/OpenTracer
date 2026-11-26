//! Debug helper (ignored): run the tracker per frame like Python
//! `TraceTree.decodeABIStorage` and print the preimage map.
//! `OT_LOGS=x.logs.json OT_FRAMES=x.frames.json cargo test -p ot-tracker --test frames -- --ignored --nocapture`
use ot_core::StructLog;
use ot_tracker::Tracker;

#[test]
#[ignore]
fn dump_frames() {
    let logs: Vec<StructLog> = serde_json::from_str(&std::fs::read_to_string(std::env::var("OT_LOGS").unwrap()).unwrap()).unwrap();
    let frames: Vec<(String, usize, usize, Vec<(i64, i64)>)> =
        serde_json::from_str(&std::fs::read_to_string(std::env::var("OT_FRAMES").unwrap()).unwrap()).unwrap();
    for (addr, s, e, kids) in frames {
        let mut t = Tracker::new(&addr); t.python_quirks = std::env::var("OT_QUIRKS").is_ok();
        let depth = logs[s + 1].depth;
        for ii in s..e.saturating_sub(1) {
            if kids.iter().any(|&(a, b)| a <= ii as i64 && ii as i64 <= b) { continue }
            if logs[ii].depth == depth && logs[ii + 1].depth == depth {
                t.stack_track(&logs[ii], Some(&logs[ii + 1]), None);
            }
        }
        for (k, p) in &t.preimage {
            let tail = p.3.map(|x| format!(" {x}")).unwrap_or_default();
            println!("{addr} {s} {k} {} {}{tail}", p.1, p.2);
        }
    }
}

#[test]
#[ignore]
fn dump_mem_window() {
    let logs: Vec<StructLog> = serde_json::from_str(&std::fs::read_to_string(std::env::var("OT_LOGS").unwrap()).unwrap()).unwrap();
    let frames: Vec<(String, usize, usize, Vec<(i64, i64)>)> =
        serde_json::from_str(&std::fs::read_to_string(std::env::var("OT_FRAMES").unwrap()).unwrap()).unwrap();
    let want: usize = std::env::var("OT_FRAME").unwrap().parse().unwrap();
    let (lo, hi): (usize, usize) = (std::env::var("OT_LO").unwrap().parse().unwrap(), std::env::var("OT_HI").unwrap().parse().unwrap());
    for (addr, s, e, kids) in frames {
        if s != want { continue }
        let mut t = Tracker::new(&addr); t.python_quirks = std::env::var("OT_QUIRKS").is_ok();
        let depth = logs[s + 1].depth;
        for ii in s..e.saturating_sub(1) {
            if kids.iter().any(|&(a, b)| a <= ii as i64 && ii as i64 <= b) { continue }
            if logs[ii].depth == depth && logs[ii + 1].depth == depth {
                t.stack_track(&logs[ii], Some(&logs[ii + 1]), None);
                if (lo..=hi).contains(&ii) {
                    let m: Vec<String> = t.memory_tracker.memory_map.iter().filter(|(a, b, _)| b.v > 0.0 && a.v < 64.0)
                        .map(|(a, b, d)| format!("({}, {}, '{}')", a, b, d.borrow())).collect();
                    if std::env::var("OT_STACK").is_ok() {
                        let st = logs[ii].stack.clone().unwrap_or_default();
                        let top: Vec<String> = st[st.len().saturating_sub(3)..].iter().map(|w| format!("'{w}'")).collect();
                        let es = t.stack_entries();
                        let fe: Vec<String> = es[..].iter().map(|e| {
                            let v: Vec<String> = e.data_src_map.iter().map(|(a, b, d)| format!("[{}, {}, {}]", a, b, d.borrow())).collect();
                            format!("[{}]", v.join(", "))
                        }).collect();
                        let _ = top; println!("{ii} {} {} {}", logs[ii].op, es.len(), fe.join(" | "));
                    } else {
                        println!("{ii} {} [{}]", logs[ii].op, m.join(", "));
                    }
                }
            }
        }
    }
}
