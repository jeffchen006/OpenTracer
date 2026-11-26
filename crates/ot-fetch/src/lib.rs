//! ot-fetch: data acquisition for OpenTracer. Ports of
//! `fetchPackage/fetchTrace.py`, `crawlPackage/*` and `utilsPackage/{compressor,tomlHandler}.py`.
//!
//! Python and Rust share the same `settings.toml`, cache files
//! (`cache/<tx>.json.gz`, `Benchmarks_Traces/...`, gzip+pickle) and
//! `crawlPackage/database/etherScan.db`.

pub mod compressor;
pub mod crawl;
pub mod db;
pub mod env;
pub mod etherscan;
pub mod fetcher;
pub mod normalize;
pub mod paths;
pub mod pyclass;
pub mod rpc;
pub mod settings;

pub use compressor::{read_compressed_json, write_compressed_json};
pub use crawl::{CrawlQuickNode, CrawlTrueBlocks, Crawler, HistorySource};
pub use db::CacheDb;
pub use env::EnvInputs;
pub use etherscan::Etherscan;
pub use fetcher::{cook_result, read_a_trace, Fetcher, NodeKind};
pub use normalize::{read_trace_file, read_tx_meta_file, trace_from_value, trace_from_value_client, trace_to_value, Dialect, StackFormat};
pub use rpc::{ProviderInfo, RpcClient};
pub use settings::Settings;

/// Python class-name alias.
pub type CrawlEtherscan = Etherscan;
/// Python class-name alias (`class fetcher`).
pub type FetcherPy = Fetcher;
