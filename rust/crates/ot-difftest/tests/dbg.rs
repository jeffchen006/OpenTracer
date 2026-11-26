#[test]
#[ignore]
fn dbg_parse() {
    use ot_difftest::*;
    let seed: u64 = std::env::var("SEED").unwrap().parse().unwrap();
    let c = fuzz::gen_case(seed);
    let r = oracle::run(&c.world, &c.tx, revm::primitives::hardfork::SpecId::CANCUN);
    for (i, l) in r.trace.struct_logs.iter().enumerate() { eprintln!("{i} d{} pc{} {} {:?} {:?}", l.depth, l.pc, l.op, l.stack.as_ref().map(|s| s.iter().rev().take(3).cloned().collect::<Vec<_>>()), l.error) }
    eprintln!("GT {}", serde_json::to_string_pretty(&r.root).unwrap());
    let ctx = if std::env::var("COMPAT").is_ok() { ot_parser::ParseCtx::python_compat() } else { ot_parser::ParseCtx::default() };
    match ot_parser::parse(&r.meta, &r.trace, &ctx) {
        Ok(t) => eprintln!("PARSED {}", serde_json::to_string_pretty(&t).unwrap()),
        Err(e) => eprintln!("ERR {e:?}"),
    }
}

#[test]
#[ignore]
fn dbg_decoded() {
    use ot_difftest::mainnet::*;
    let tx = std::env::var("TX").unwrap();
    let dir = corpus_dir();
    let l = load(&dir, &tx).unwrap();
    let ctx = compat_ctx(&l);
    let mut t = ot_parser::parse(&l.meta, &l.trace, &ctx).unwrap();
    ot_parser::decode_abi_storage(&mut t, &l.trace, &ctx);
    print!("{}", ot_viz::render_text(&t, true));
}

#[test]
#[ignore]
fn dbg_fork_case() {
    use ot_difftest::*;
    let seed: u64 = std::env::var("SEED").unwrap().parse().unwrap();
    let fork: ot_core::Fork = std::env::var("FORK").unwrap().parse().unwrap();
    let strict = std::env::var("STRICT").is_ok();
    let c = fuzz::gen_case_for(seed, strict.then_some(fork));
    let r = oracle::run_with(&c.world, &c.tx, forks::spec_of(fork), &forks::block_for(fork));
    for (i, l) in r.trace.struct_logs.iter().enumerate() { eprintln!("{i} d{} pc{} {} {:?} {:?}", l.depth, l.pc, l.op, l.stack.as_ref().map(|s| s.iter().rev().take(4).cloned().collect::<Vec<_>>()), l.error) }
    eprintln!("GT {}", serde_json::to_string_pretty(&r.root).unwrap());
    eprintln!("NONCES {:?}", r.nonces);
    let mut ctx = ot_parser::ParseCtx::default();
    ctx.nonces = r.nonces.clone();
    ctx.evm = ot_core::EvmEnv { fork, source: ot_core::ForkSource::Override, ..Default::default() };
    eprintln!("PARSED {}", serde_json::to_string_pretty(&ot_parser::parse(&r.meta, &r.trace, &ctx).unwrap()).unwrap());
}
