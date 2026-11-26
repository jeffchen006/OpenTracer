//! Write `<workspace>/examples/sample.html` (and `sample.tree.json`,
//! `sample.trace.json`) from the synthetic DeFi fixture.
//! `cargo run -p ot-viz --example sample [-- LOOPS [OUT.html]]`
#[path = "../tests/synth/mod.rs"]
mod synth;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let loops: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(40);
    let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = args.get(2).map(PathBuf::from).unwrap_or_else(|| ws.join("examples/sample.html"));
    let (tree, trace) = synth::sample(loops);
    let t = std::time::Instant::now();
    // mainnet block in the Cancun era (the sample uses TLOAD/TSTORE)
    let mut env = ot_core::EvmEnv::detect(ot_core::DetectInput {
        chain_id: Some(1),
        block_number: Some(19_500_000),
        timestamp: Some(1_711_000_000),
        client_version: Some("Geth/v1.13.14-stable/linux-amd64/go1.21"),
        trace: Some(&trace),
        ..Default::default()
    });
    // OT_FORCE_FORK=london: force a too-old fork to demo undefined-op flags
    if let Some(f) = std::env::var("OT_FORCE_FORK").ok().and_then(|f| f.parse().ok()) {
        env.fork = f;
    }
    let html = ot_viz::render_html_env(&tree, Some(&trace), Some(&env));
    eprintln!("{} steps -> {} bytes in {:?}", trace.struct_logs.len(), html.len(), t.elapsed());
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, html).unwrap();
    if args.get(2).is_none() {
        std::fs::write(ws.join("examples/sample.tree.json"), serde_json::to_string_pretty(&tree).unwrap()).unwrap();
        print!("{}", ot_viz::render_ansi_env(&tree, false, Some(&env)));
    }
    eprintln!("wrote {}", out.display());
}
