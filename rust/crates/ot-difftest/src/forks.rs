//! Fork oracles (EVM-version auto-detection, `ot_core::fork`):
//! * `spec_of` / `fork_of`: revm `SpecId` <-> `ot_core::Fork` mapping.
//! * A1-per-fork: `op_at(byte, fork).is_some()` == revm executes the byte under that SpecId.
//! * precompile set per fork == revm `Precompiles::new(spec)`.
//! * schedule: `MAINNET.fork_at(number, timestamp)` on the real blocks around every fork
//!   boundary (corpus/forks/mainnet_boundaries.json, made by scripts/fetch_fork_boundaries.py).

use ot_core::Fork;
use revm::primitives::hardfork::SpecId;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Every revm SpecId with the ot_core fork it is.
pub const SPECS: [(SpecId, Fork); 15] = [
    (SpecId::FRONTIER, Fork::Frontier), (SpecId::HOMESTEAD, Fork::Homestead), (SpecId::TANGERINE, Fork::TangerineWhistle),
    (SpecId::SPURIOUS_DRAGON, Fork::SpuriousDragon), (SpecId::BYZANTIUM, Fork::Byzantium), (SpecId::PETERSBURG, Fork::Petersburg),
    (SpecId::ISTANBUL, Fork::Istanbul), (SpecId::BERLIN, Fork::Berlin), (SpecId::LONDON, Fork::London), (SpecId::MERGE, Fork::Paris),
    (SpecId::SHANGHAI, Fork::Shanghai), (SpecId::CANCUN, Fork::Cancun), (SpecId::PRAGUE, Fork::Prague), (SpecId::OSAKA, Fork::Osaka),
    (SpecId::AMSTERDAM, Fork::Amsterdam),
];

/// revm has no SpecId for forks that changed no EVM rule revm models
/// (Constantinople = Petersburg + EIP-1283, the difficulty-bomb glaciers).
pub fn spec_of(f: Fork) -> SpecId {
    match f {
        Fork::Constantinople => SpecId::PETERSBURG,
        Fork::MuirGlacier => SpecId::ISTANBUL,
        Fork::ArrowGlacier | Fork::GrayGlacier => SpecId::LONDON,
        Fork::Eof => SpecId::AMSTERDAM,
        f => SPECS.iter().find(|(_, g)| *g == f).map(|(s, _)| *s).unwrap_or(SpecId::OSAKA),
    }
}
pub fn fork_of(s: SpecId) -> Fork { SPECS.iter().find(|(t, _)| *t == s).map(|(_, f)| *f).expect("SpecId mapped") }

#[derive(Debug, Clone, Serialize)]
pub struct ForkOpMismatch { pub fork: String, pub byte: u8, pub ot_core: Option<&'static str>, pub revm_executes: bool, pub halt: Option<String> }

/// A1-per-fork for every SpecId (INVALID 0xfe is designated-invalid in both and skipped).
pub fn a1_per_fork() -> (usize, Vec<ForkOpMismatch>) {
    let mut n = 0;
    let mut bad = vec![];
    for (spec, fork) in SPECS {
        for b in 0..=255u8 {
            if b == 0xfe { continue }
            n += 1;
            let o = crate::a1::observe_pub(b, if (0xe6..=0xe8).contains(&b) { 300 } else { 40 }, spec);
            let ours = ot_core::fork::op_at(b, fork);
            if ours.is_some() != o.0 {
                bad.push(ForkOpMismatch { fork: fork.as_str().into(), byte: b, ot_core: ours.map(|x| x.name), revm_executes: o.0, halt: o.1 });
            }
        }
    }
    (n, bad)
}

/// Precompile addresses 0x01..=0x200 per SpecId: ot_core vs revm.
pub fn precompiles_per_fork() -> Vec<String> {
    let mut bad = vec![];
    for (spec, fork) in SPECS {
        let p = revm::precompile::Precompiles::new(spec.into());
        for a in 1u16..=0x200 {
            let addr = revm::primitives::Address::with_last_byte(0).into_word();
            let mut w = addr.0; w[30] = (a >> 8) as u8; w[31] = a as u8;
            let address = revm::primitives::Address::from_word(w.into());
            let r = p.contains(&address);
            let o = ot_core::fork::precompile(&format!("{a:#x}"), fork);
            if r != o.is_some() { bad.push(format!("{} {a:#x}: revm {r}, ot_core {o:?}", fork.as_str())) }
        }
    }
    bad
}

pub fn boundaries_file() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/forks/mainnet_boundaries.json") }

/// Check `MAINNET.fork_at` on the saved real blocks. Each entry:
/// {"fork", "before": {"number","timestamp"}, "after": {..}, "want_before", "want_after"}.
pub fn check_schedule(path: &Path) -> Option<(usize, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let mut bad = vec![];
    let mut n = 0;
    for e in v.as_array()? {
        for side in ["before", "after"] {
            let want: Fork = e[format!("want_{side}")].as_str()?.parse().ok()?;
            let b = &e[side];
            let (num, ts) = (b["number"].as_u64()?, b["timestamp"].as_u64()?);
            let got = ot_core::fork::MAINNET.fork_at(num, Some(ts));
            n += 1;
            if got != want { bad.push(format!("{side} {}: block {num} ts {ts}: fork_at = {got}, want {want}", e["fork"])) }
        }
    }
    Some((n, bad))
}

/// Real mainnet block params for `fork` (first block of the fork, from the boundary
/// corpus; fallback: default params).
pub fn block_for(fork: Fork) -> crate::oracle::BlockParams {
    let mut bp = crate::oracle::BlockParams::default();
    let v: Option<serde_json::Value> = std::fs::read_to_string(boundaries_file()).ok().and_then(|s| serde_json::from_str(&s).ok());
    let found = v.as_ref().and_then(|v| v.as_array()).and_then(|a| a.iter().rev().find(|e| e["want_after"].as_str().and_then(|s| s.parse::<Fork>().ok()) == Some(fork)).cloned());
    match found {
        Some(e) => { bp.number = e["after"]["number"].as_u64().unwrap_or(bp.number); bp.timestamp = e["after"]["timestamp"].as_u64().unwrap_or(bp.timestamp) }
        None if fork == Fork::Frontier => { bp.number = 1; bp.timestamp = 1438269988 }
        None => {}
    }
    if fork < Fork::Paris { bp.prevrandao = None }
    bp
}
