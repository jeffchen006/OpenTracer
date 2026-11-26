//! EVM version detection inputs (chain id, block, timestamp, node client) and
//! the call into `ot_core::EvmEnv::detect`.

use ot_core::Fork;
use ot_core::{DetectInput, EvmEnv, Trace};
use serde::{Deserialize, Serialize};

/// Facts needed to pick the fork of one transaction. Stored next to the trace
/// cache (`cache/<tx>.env.json`) so offline runs detect the same fork.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvInputs {
    #[serde(default)]
    pub chain_id: Option<u64>,
    #[serde(default)]
    pub block_number: Option<u64>,
    #[serde(default)]
    pub timestamp: Option<u64>,
    #[serde(default)]
    pub client_version: Option<String>,
}

impl EnvInputs {
    /// `EvmEnv::detect` with these inputs, an optional override and the trace (opcode sanity check).
    pub fn detect(&self, override_fork: Option<Fork>, trace: Option<&Trace>) -> EvmEnv {
        EvmEnv::detect(DetectInput {
            override_fork,
            chain_id: self.chain_id,
            block_number: self.block_number,
            timestamp: self.timestamp,
            client_version: self.client_version.as_deref(),
            trace,
        })
    }
}

/// One line for stderr / `--show-evm`, e.g.
/// `evm: cancun (chain schedule; chain 1, block 20099133, ts 1718..., client Geth)`.
pub fn describe(env: &EvmEnv) -> String {
    let src = match env.source {
        ot_core::ForkSource::Override => "override",
        ot_core::ForkSource::ChainSchedule => "chain schedule",
        ot_core::ForkSource::TraceHeuristic => "trace heuristic",
        ot_core::ForkSource::Default => "default",
    };
    let mut parts = vec![];
    if let Some(c) = env.chain_id { parts.push(format!("chain {c}")) }
    if let Some(b) = env.block_number { parts.push(format!("block {b}")) }
    if let Some(t) = env.timestamp { parts.push(format!("ts {t}")) }
    parts.push(format!("client {:?}", env.client));
    format!("evm: {} ({src}; {})", env.fork, parts.join(", "))
}
