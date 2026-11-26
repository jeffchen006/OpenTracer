//! EVM version (hard fork) auto-detection and fork-dependent rules.
//!
//! Detection order (first hit wins, later sources only cross-check):
//! 1. explicit override (`--evm-version cancun`, solc names and meta-names accepted),
//! 2. chain schedule: chain id + block number + block timestamp,
//! 3. trace heuristic: newest opcode seen in the structLogs is a lower bound.
//! If the schedule gives an older fork than the trace proves, the trace wins
//! (unknown chain, L2, or wrong chain id) and `EvmEnv::warnings` says so.

use crate::opcode::{by_byte, Fork, OpInfo};
use crate::trace::Trace;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// All real forks in order (excludes the `Eof` pseudo-fork).
pub const ALL_FORKS: [Fork; 19] = [
    Fork::Frontier, Fork::Homestead, Fork::TangerineWhistle, Fork::SpuriousDragon, Fork::Byzantium,
    Fork::Constantinople, Fork::Petersburg, Fork::Istanbul, Fork::MuirGlacier, Fork::Berlin, Fork::London,
    Fork::ArrowGlacier, Fork::GrayGlacier, Fork::Paris, Fork::Shanghai, Fork::Cancun, Fork::Prague,
    Fork::Osaka, Fork::Amsterdam,
];

/// Newest fork this build knows to be live on mainnet. Default when nothing else is known.
pub const LATEST_LIVE: Fork = Fork::Osaka;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Block(u64),
    Timestamp(u64),
}

#[derive(Debug, Clone, Copy)]
pub struct ChainSpec {
    pub chain_id: u64,
    pub name: &'static str,
    /// Ascending; forks absent here are not scheduled on this chain.
    pub schedule: &'static [(Fork, Activation)],
    /// First block of each timestamp-activated fork (known once it has activated).
    /// Used when the block timestamp is unknown.
    pub first_blocks: &'static [(Fork, u64)],
}

use Activation::{Block as B, Timestamp as T};

pub static MAINNET: ChainSpec = ChainSpec {
    chain_id: 1,
    name: "mainnet",
    schedule: &[
        (Fork::Frontier, B(0)),
        (Fork::Homestead, B(1_150_000)),
        (Fork::TangerineWhistle, B(2_463_000)),
        (Fork::SpuriousDragon, B(2_675_000)),
        (Fork::Byzantium, B(4_370_000)),
        (Fork::Constantinople, B(7_280_000)),
        (Fork::Petersburg, B(7_280_000)),
        (Fork::Istanbul, B(9_069_000)),
        (Fork::MuirGlacier, B(9_200_000)),
        (Fork::Berlin, B(12_244_000)),
        (Fork::London, B(12_965_000)),
        (Fork::ArrowGlacier, B(13_773_000)),
        (Fork::GrayGlacier, B(15_050_000)),
        (Fork::Paris, B(15_537_394)),
        (Fork::Shanghai, T(1_681_338_455)),
        (Fork::Cancun, T(1_710_338_135)),
        (Fork::Prague, T(1_746_612_311)),
        (Fork::Osaka, T(1_764_798_551)),
    ],
    // verified against real blocks: corpus/forks/mainnet_boundaries.json
    first_blocks: &[
        (Fork::Shanghai, 17_034_870),
        (Fork::Cancun, 19_426_587),
        (Fork::Prague, 22_431_084),
        (Fork::Osaka, 23_935_694),
    ],
};

pub static SEPOLIA: ChainSpec = ChainSpec {
    chain_id: 11_155_111,
    name: "sepolia",
    schedule: &[
        (Fork::London, B(0)),
        (Fork::Paris, B(1_450_409)),
        (Fork::Shanghai, T(1_677_557_088)),
        (Fork::Cancun, T(1_706_655_072)),
        (Fork::Prague, T(1_741_159_776)),
        (Fork::Osaka, T(1_760_427_360)),
    ],
    first_blocks: &[],
};

pub static KNOWN_CHAINS: &[&ChainSpec] = &[&MAINNET, &SEPOLIA];

pub fn chain_spec(chain_id: u64) -> Option<&'static ChainSpec> {
    KNOWN_CHAINS.iter().copied().find(|c| c.chain_id == chain_id)
}

impl ChainSpec {
    /// Fork active at (block, timestamp). Without `timestamp`, timestamp-activated
    /// forks are decided by `first_blocks`; forks missing there are not reached.
    pub fn fork_at(&self, block: u64, timestamp: Option<u64>) -> Fork {
        let mut cur = self.schedule[0].0;
        for &(f, a) in self.schedule {
            let on = match (a, timestamp) {
                (Activation::Block(b), _) => block >= b,
                (Activation::Timestamp(t), Some(ts)) => ts >= t,
                (Activation::Timestamp(_), None) => self.first_block(f).is_some_and(|b| block >= b),
            };
            if on { cur = f } else if matches!(a, Activation::Block(_)) { break }
        }
        cur
    }

    pub fn first_block(&self, fork: Fork) -> Option<u64> {
        self.first_blocks.iter().find(|x| x.0 == fork).map(|x| x.1)
    }

    /// Can `fork_at(block, None)` be exact? False when the block is past the last
    /// known first-block and a later timestamp fork may already be active.
    pub fn exact_without_timestamp(&self, block: u64) -> bool {
        let last_ts_fork = self.schedule.iter().rev().find(|x| matches!(x.1, Activation::Timestamp(_)));
        match last_ts_fork {
            None => true,
            Some(&(f, _)) => self.first_block(f).is_some_and(|b| block >= b)
                || self.schedule.iter().filter(|x| matches!(x.1, Activation::Timestamp(_)))
                    .any(|&(g, _)| self.first_block(g).is_some_and(|b| block < b)),
        }
    }
}

// ---------- names ----------

impl Fork {
    /// Lower-case name as used by solc `evmVersion` / revm / geth configs.
    pub fn as_str(self) -> &'static str {
        match self {
            Fork::Frontier => "frontier",
            Fork::Homestead => "homestead",
            Fork::TangerineWhistle => "tangerineWhistle",
            Fork::SpuriousDragon => "spuriousDragon",
            Fork::Byzantium => "byzantium",
            Fork::Constantinople => "constantinople",
            Fork::Petersburg => "petersburg",
            Fork::Istanbul => "istanbul",
            Fork::MuirGlacier => "muirGlacier",
            Fork::Berlin => "berlin",
            Fork::London => "london",
            Fork::ArrowGlacier => "arrowGlacier",
            Fork::GrayGlacier => "grayGlacier",
            Fork::Paris => "paris",
            Fork::Shanghai => "shanghai",
            Fork::Cancun => "cancun",
            Fork::Prague => "prague",
            Fork::Osaka => "osaka",
            Fork::Amsterdam => "amsterdam",
            Fork::Eof => "eof",
        }
    }
}

impl fmt::Display for Fork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownFork(pub String);
impl fmt::Display for UnknownFork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "unknown EVM version '{}'", self.0) }
}
impl std::error::Error for UnknownFork {}

impl FromStr for Fork {
    type Err = UnknownFork;
    /// Accepts fork names (any case, `-`/`_` ignored), solc names, and
    /// combined upgrade names: merge, shapella, dencun, pectra, fusaka, glamsterdam.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let k: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let f = match k.as_str() {
            "latest" => LATEST_LIVE,
            "merge" | "bellatrix" => Fork::Paris,
            "shapella" | "capella" => Fork::Shanghai,
            "dencun" | "deneb" => Fork::Cancun,
            "pectra" | "electra" => Fork::Prague,
            "fusaka" | "fulu" => Fork::Osaka,
            "glamsterdam" | "gloas" => Fork::Amsterdam,
            "tangerine" | "eip150" => Fork::TangerineWhistle,
            "spurious" | "eip158" => Fork::SpuriousDragon,
            _ => return std::iter::once(Fork::Eof)
                .chain(ALL_FORKS)
                .find(|f| f.as_str().to_ascii_lowercase() == k)
                .ok_or_else(|| UnknownFork(s.to_string())),
        };
        Ok(f)
    }
}

// ---------- fork-dependent rules ----------

/// Is `op` defined at `fork`? (`Fork::Eof` = every opcode, incl. EOF-only ones.)
pub fn is_active(op: &OpInfo, fork: Fork) -> bool { op.fork <= fork }

/// Opcode for `byte` at `fork`; None = undefined there (executes as INVALID).
pub fn op_at(byte: u8, fork: Fork) -> Option<&'static OpInfo> {
    by_byte(byte).filter(|o| is_active(o, fork))
}

/// Spec mnemonic at `fork`, for human-facing UI (0x44 is DIFFICULTY before the
/// Merge, PREVRANDAO after). NOT what nodes print: see `geth_name`.
pub fn display_name(op: &OpInfo, fork: Fork) -> &'static str {
    if op.byte == 0x44 && fork < Fork::Paris { "DIFFICULTY" } else { op.name }
}

/// Mnemonic geth's `OpCode.String()` prints in structLogs (any fork):
/// 0x44 is always "DIFFICULTY" (go-ethereum core/vm/opcodes.go). Python
/// OpenTracer uses these names too, so data-source strings must use this.
pub fn geth_name(op: &OpInfo) -> &'static str {
    if op.byte == 0x44 { "DIFFICULTY" } else { op.name }
}

/// Precompiles: (address as u16, name, fork introduced).
pub const PRECOMPILES: &[(u16, &str, Fork)] = &[
    (0x01, "ecrecover", Fork::Frontier),
    (0x02, "sha256", Fork::Frontier),
    (0x03, "ripemd160", Fork::Frontier),
    (0x04, "identity", Fork::Frontier),
    (0x05, "modexp", Fork::Byzantium),
    (0x06, "ecAdd", Fork::Byzantium),
    (0x07, "ecMul", Fork::Byzantium),
    (0x08, "ecPairing", Fork::Byzantium),
    (0x09, "blake2f", Fork::Istanbul),
    (0x0a, "pointEvaluation", Fork::Cancun),
    (0x0b, "bls12G1Add", Fork::Prague),
    (0x0c, "bls12G1Msm", Fork::Prague),
    (0x0d, "bls12G2Add", Fork::Prague),
    (0x0e, "bls12G2Msm", Fork::Prague),
    (0x0f, "bls12PairingCheck", Fork::Prague),
    (0x10, "bls12MapFpToG1", Fork::Prague),
    (0x11, "bls12MapFp2ToG2", Fork::Prague),
    (0x100, "p256Verify", Fork::Osaka),
];

/// Name of the precompile at `addr` (any hex form) if active at `fork`.
pub fn precompile(addr: &str, fork: Fork) -> Option<&'static str> {
    let n = u128::from_str_radix(addr.trim_start_matches("0x").trim_start_matches('0'), 16)
        .ok()
        .or_else(|| addr.trim_start_matches("0x").chars().all(|c| c == '0').then_some(0))?;
    PRECOMPILES.iter().find(|p| p.0 as u128 == n && p.2 <= fork).map(|p| p.1)
}

/// EIP-6780 (Cancun): SELFDESTRUCT only deletes the account if it was created in the same tx.
pub fn selfdestruct_deletes(fork: Fork, created_in_same_tx: bool) -> bool {
    fork < Fork::Cancun || created_in_same_tx
}

/// EIP-2929 (Berlin): warm/cold access gas. Affects `gasCost` of SLOAD/CALL/BALANCE/EXT*.
pub fn has_access_lists(fork: Fork) -> bool { fork >= Fork::Berlin }

/// EIP-150 (TangerineWhistle): child call gets at most all-but-1/64 of remaining gas.
pub fn has_63_64_rule(fork: Fork) -> bool { fork >= Fork::TangerineWhistle }

// ---------- trace heuristics ----------

/// Opcode that the client recognised by mnemonic (aliases OK). Hex forms such as
/// "opcode 0x5f not defined" mean the client did NOT know the byte, so they are
/// evidence of an OLDER fork and must not count as the opcode itself.
pub fn executed_op(name: &str) -> Option<&'static OpInfo> {
    let n = name.trim();
    if n.starts_with("opcode ") || n.starts_with("0x") || n.starts_with("0X") {
        return None;
    }
    crate::opcode::by_name(n)
}

/// Did this step fail because the op is not defined at the chain's fork?
/// Modern geth names a known-but-inactive op by mnemonic and sets
/// `error: "invalid opcode: DELEGATECALL"` (ErrInvalidOpCode).
pub fn is_invalid_opcode_step(l: &crate::trace::StructLog) -> bool {
    let e = match &l.error {
        Some(serde_json::Value::String(s)) => s.as_str(),
        Some(serde_json::Value::Object(m)) => m.get("message").or_else(|| m.get("error")).and_then(|v| v.as_str()).unwrap_or(""),
        _ => return false,
    };
    let e = e.to_ascii_lowercase();
    e.starts_with("invalid opcode") || e.contains("not defined") || e.contains("notactivated") || e.contains("not activated")
}

/// The op this step actually executed (None for unknown bytes or invalid-opcode failures).
pub fn step_executed_op(l: &crate::trace::StructLog) -> Option<&'static OpInfo> {
    if is_invalid_opcode_step(l) { None } else { executed_op(&l.op) }
}

/// Newest fork whose opcodes the trace executed by mnemonic (a lower bound on
/// the real fork). EOF-only mnemonics give `Fork::Eof` (EOF devnets/tests).
/// Steps that failed with "invalid opcode" are ignored: the op did not execute.
pub fn min_fork_from_trace(trace: &Trace) -> Fork {
    trace
        .struct_logs
        .iter()
        .filter_map(step_executed_op)
        .map(|o| o.fork)
        .max()
        .unwrap_or(Fork::Frontier)
}

/// Opcodes in the trace that are not defined at `fork` (byte, name, step index).
pub fn inconsistent_ops(trace: &Trace, fork: Fork) -> Vec<(u8, &'static str, usize)> {
    trace
        .struct_logs
        .iter()
        .enumerate()
        .filter_map(|(i, l)| step_executed_op(l).map(|o| (i, o)))
        .filter(|(_, o)| !is_active(o, fork))
        .map(|(i, o)| (o.byte, o.name, i))
        .collect()
}

// ---------- node client ----------

/// Node implementation behind the RPC. Trace dialects differ per client
/// (stack as decimal vs hex, memory words with/without 0x, op naming, error fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Client {
    Geth,
    Erigon,
    Reth,
    Nethermind,
    Besu,
    Anvil,
    Hardhat,
    #[default]
    Unknown,
}

/// Parse `web3_clientVersion`, e.g. "Geth/v1.14.11-stable/linux-amd64/go1.23".
pub fn detect_client(client_version: &str) -> Client {
    let v = client_version.to_ascii_lowercase();
    let head = v.split('/').next().unwrap_or("");
    match head {
        // geth and its forks: op-geth, bsc-geth, bor (Polygon), coreth (Avalanche), l2geth
        h if h.contains("geth") || h == "bor" || h.contains("coreth") => Client::Geth,
        h if h.contains("erigon") => Client::Erigon,
        h if h.contains("reth") => Client::Reth,
        h if h.contains("nethermind") => Client::Nethermind,
        h if h.contains("besu") => Client::Besu,
        h if h.contains("anvil") => Client::Anvil,
        h if h.contains("hardhat") => Client::Hardhat,
        _ => Client::Unknown,
    }
}

// ---------- combined environment ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForkSource {
    Override,
    ChainSchedule,
    TraceHeuristic,
    Default,
}

/// Everything the parser/tracker/viz need to adapt to the EVM version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvmEnv {
    pub fork: Fork,
    pub source: ForkSource,
    pub chain_id: Option<u64>,
    pub block_number: Option<u64>,
    pub timestamp: Option<u64>,
    pub client: Client,
    pub warnings: Vec<String>,
}

impl Default for EvmEnv {
    fn default() -> Self {
        Self { fork: LATEST_LIVE, source: ForkSource::Default, chain_id: None, block_number: None, timestamp: None, client: Client::Unknown, warnings: vec![] }
    }
}

/// Inputs for detection; all optional.
#[derive(Debug, Clone, Default)]
pub struct DetectInput<'a> {
    pub override_fork: Option<Fork>,
    pub chain_id: Option<u64>,
    pub block_number: Option<u64>,
    pub timestamp: Option<u64>,
    pub client_version: Option<&'a str>,
    pub trace: Option<&'a Trace>,
}

impl EvmEnv {
    pub fn detect(inp: DetectInput<'_>) -> Self {
        let mut env = EvmEnv {
            chain_id: inp.chain_id,
            block_number: inp.block_number,
            timestamp: inp.timestamp,
            client: inp.client_version.map(detect_client).unwrap_or_default(),
            ..Default::default()
        };
        let trace_min = inp.trace.map(min_fork_from_trace);

        if let Some(f) = inp.override_fork {
            env.fork = f;
            env.source = ForkSource::Override;
        } else if let (Some(spec), Some(b)) = (inp.chain_id.and_then(chain_spec), inp.block_number) {
            env.fork = spec.fork_at(b, inp.timestamp);
            env.source = ForkSource::ChainSchedule;
            if inp.timestamp.is_none() && !spec.exact_without_timestamp(b) {
                env.warnings.push(format!("no block timestamp: fork may be newer than {}", env.fork));
            }
        } else if let Some(m) = trace_min {
            // Unknown chain: the newest opcode seen is only a lower bound; assume latest live
            // unless the trace proves something newer.
            env.fork = m.max(LATEST_LIVE);
            env.source = ForkSource::TraceHeuristic;
            env.warnings.push(format!("unknown chain {:?}: assuming {} (trace needs >= {m})", inp.chain_id, env.fork));
        }

        if let (Some(m), Some(t)) = (trace_min, inp.trace) {
            if m > env.fork {
                let bad = inconsistent_ops(t, env.fork);
                env.warnings.push(format!(
                    "trace uses {} op(s) not defined at {} (first: {} at step {}); using {m}",
                    bad.len(), env.fork, bad[0].1, bad[0].2
                ));
                env.fork = m;
                env.source = ForkSource::TraceHeuristic;
            }
        }
        env
    }

    pub fn op_at(&self, byte: u8) -> Option<&'static OpInfo> { op_at(byte, self.fork) }
    pub fn precompile(&self, addr: &str) -> Option<&'static str> { precompile(addr, self.fork) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::StructLog;

    #[test]
    fn mainnet_schedule() {
        let m = &MAINNET;
        assert_eq!(m.fork_at(0, None), Fork::Frontier);
        assert_eq!(m.fork_at(4_370_000, None), Fork::Byzantium);
        assert_eq!(m.fork_at(7_280_000, None), Fork::Petersburg);
        assert_eq!(m.fork_at(12_965_000, None), Fork::London);
        assert_eq!(m.fork_at(15_537_394, Some(1_663_224_179)), Fork::Paris);
        assert_eq!(m.fork_at(17_034_870, Some(1_681_338_455)), Fork::Shanghai);
        assert_eq!(m.fork_at(19_426_587, Some(1_710_338_135)), Fork::Cancun);
        assert_eq!(m.fork_at(22_431_084, Some(1_746_612_311)), Fork::Prague);
        assert_eq!(m.fork_at(23_935_694, Some(1_764_798_551)), Fork::Osaka);
        // timestamp missing → first-block table
        assert_eq!(m.fork_at(17_034_869, None), Fork::Paris);
        assert_eq!(m.fork_at(17_034_870, None), Fork::Shanghai);
        assert_eq!(m.fork_at(20_099_133, None), Fork::Cancun);
        assert_eq!(m.fork_at(22_431_084, None), Fork::Prague);
        assert_eq!(m.fork_at(24_000_000, None), Fork::Osaka);
        assert!(m.exact_without_timestamp(20_099_133));
        assert!(m.exact_without_timestamp(24_000_000));
        // Sepolia has no first-block table → stop at Paris, warn
        assert_eq!(SEPOLIA.fork_at(9_000_000, None), Fork::Paris);
        assert!(!SEPOLIA.exact_without_timestamp(9_000_000));
        // pre-merge block with a huge timestamp must not jump ahead
        assert_eq!(m.fork_at(10_000_000, Some(u64::MAX)), Fork::Istanbul.max(Fork::MuirGlacier));
    }

    #[test]
    fn names() {
        assert_eq!("Cancun".parse::<Fork>().unwrap(), Fork::Cancun);
        assert_eq!("dencun".parse::<Fork>().unwrap(), Fork::Cancun);
        assert_eq!("tangerine-whistle".parse::<Fork>().unwrap(), Fork::TangerineWhistle);
        assert_eq!("FUSAKA".parse::<Fork>().unwrap(), Fork::Osaka);
        assert!("nope".parse::<Fork>().is_err());
        for f in ALL_FORKS { assert_eq!(f.as_str().parse::<Fork>().unwrap(), f) }
    }

    #[test]
    fn rules() {
        assert!(op_at(0x5f, Fork::London).is_none());
        assert!(op_at(0x5f, Fork::Shanghai).is_some());
        assert!(op_at(0x5c, Fork::Shanghai).is_none());
        assert!(op_at(0x1e, Fork::Prague).is_none());
        assert!(op_at(0x1e, Fork::Osaka).is_some());
        assert!(op_at(0xf8, Fork::Amsterdam).is_none());
        assert_eq!(display_name(by_byte(0x44).unwrap(), Fork::London), "DIFFICULTY");
        assert_eq!(display_name(by_byte(0x44).unwrap(), Fork::Paris), "PREVRANDAO");
        assert_eq!(precompile("0x0000000000000000000000000000000000000009", Fork::Byzantium), None);
        assert_eq!(precompile("0x0000000000000000000000000000000000000009", Fork::Istanbul), Some("blake2f"));
        assert_eq!(precompile("0x0b", Fork::Cancun), None);
        assert_eq!(precompile("0x100", Fork::Osaka), Some("p256Verify"));
        assert_eq!(precompile("0x0", Fork::Osaka), None);
        assert!(selfdestruct_deletes(Fork::Shanghai, false));
        assert!(!selfdestruct_deletes(Fork::Cancun, false));
        assert_eq!(detect_client("Geth/v1.14.11-stable/linux-amd64/go1.23.2"), Client::Geth);
        assert_eq!(detect_client("bor/v1.3.7/linux-amd64/go1.22.1"), Client::Geth);
        assert_eq!(detect_client("Coreth/v0.13.8"), Client::Geth);
        assert_eq!(detect_client("op-geth/v1.101411.0"), Client::Geth);
        assert_eq!(detect_client("reth/v1.1.0"), Client::Reth);
        assert_eq!(detect_client("erigon/2.60.0/linux-amd64/go1.21"), Client::Erigon);
        assert_eq!(detect_client("anvil/v0.2.0"), Client::Anvil);
    }

    fn tr(ops: &[&str]) -> Trace {
        Trace { struct_logs: ops.iter().map(|o| StructLog { op: o.to_string(), depth: 1, ..Default::default() }).collect(), ..Default::default() }
    }

    #[test]
    fn detect() {
        // schedule wins
        let e = EvmEnv::detect(DetectInput { chain_id: Some(1), block_number: Some(12_000_000), trace: Some(&tr(&["PUSH1", "SLOAD"])), ..Default::default() });
        assert_eq!((e.fork, e.source), (Fork::Istanbul.max(Fork::MuirGlacier), ForkSource::ChainSchedule));
        // trace proves newer than schedule → bump with warning
        let e = EvmEnv::detect(DetectInput { chain_id: Some(1), block_number: Some(12_000_000), trace: Some(&tr(&["PUSH0", "TLOAD"])), ..Default::default() });
        assert_eq!(e.fork, Fork::Cancun);
        assert_eq!(e.source, ForkSource::TraceHeuristic);
        assert!(!e.warnings.is_empty());
        // unknown chain → latest live
        let e = EvmEnv::detect(DetectInput { chain_id: Some(42161), block_number: Some(1), trace: Some(&tr(&["PUSH1"])), ..Default::default() });
        assert_eq!(e.fork, LATEST_LIVE);
        // override
        let e = EvmEnv::detect(DetectInput { override_fork: Some(Fork::London), ..Default::default() });
        assert_eq!((e.fork, e.source), (Fork::London, ForkSource::Override));
        // SHA3 alias maps to Frontier, no false bump
        assert_eq!(min_fork_from_trace(&tr(&["SHA3", "DIFFICULTY"])), Fork::Frontier);
        // undefined byte printed in hex by an old client is NOT evidence of PUSH0
        assert_eq!(min_fork_from_trace(&tr(&["PUSH1", "opcode 0x5f not defined"])), Fork::Frontier);
        assert_eq!(min_fork_from_trace(&tr(&["0x5c"])), Fork::Frontier);
        // modern geth: known op not active yet → named + "invalid opcode" error → no bump
        let mut t = tr(&["PUSH1", "DELEGATECALL"]);
        t.struct_logs[1].error = Some(serde_json::json!("invalid opcode: DELEGATECALL"));
        assert_eq!(min_fork_from_trace(&t), Fork::Frontier);
        let e = EvmEnv::detect(DetectInput { chain_id: Some(1), block_number: Some(1), timestamp: Some(1_438_269_988), trace: Some(&t), ..Default::default() });
        assert_eq!(e.fork, Fork::Frontier);
        assert!(e.warnings.is_empty(), "{:?}", e.warnings);
        assert_eq!(geth_name(by_byte(0x44).unwrap()), "DIFFICULTY");
        // EOF mnemonics executed → Eof pseudo-fork, RETURNCONTRACT stays defined
        let t = tr(&["PUSH1", "EOFCREATE", "RETURNCONTRACT"]);
        assert_eq!(min_fork_from_trace(&t), Fork::Eof);
        let e = EvmEnv::detect(DetectInput { chain_id: Some(1), block_number: Some(23_935_694), timestamp: Some(1_764_798_551), trace: Some(&t), ..Default::default() });
        assert_eq!(e.fork, Fork::Eof);
        assert!(e.op_at(0xee).is_some());
    }
}
