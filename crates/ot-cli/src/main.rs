//! `opentracer`: port of OpenTracer `main.py`.
//!
//! Modern subcommands: `trace`, `parse`, `fetch`, `history`, `invariants`.
//! Python-compatible subcommands (same names, arguments, defaults and output
//! files as the `main.py` functions): `feature0`, `feature1`, `feature2`,
//! `storeATrace`, `readATrace`, `parseATrace`, `collectTransactionHistory`,
//! `collectTraceAndInvariants`.

mod app;
mod glue;
mod invariants;
mod txspector;

use anyhow::{Context, Result};
use app::App;
use clap::{Parser, Subcommand, ValueEnum};
use ot_fetch::{HistorySource, NodeKind};
use std::path::PathBuf;

/// Default transaction of Python `feature0()`.
pub const FEATURE0_TX: &str = "0xed2e82bb59e2ea39bfdc7d08ae2f7fcad7200e00163f6e3440b9a5d72fc3ef5d";
/// Default transaction of Python `feature2()` (TxSpector demo).
pub const FEATURE2_TX: &str = "0x37085f336b5d3e588e37674544678f8cb0fc092a6de5d83bd647e20e5232897b";
/// Python `feature1()` target (Punk_1).
pub const FEATURE1_CONTRACT: &str = "0x3BC6aA2D25313ad794b2D67f83f21D341cc3f5fb";
pub const FEATURE1_END_BLOCK: u64 = 12995895;

#[derive(Parser)]
#[command(name = "opentracer", version, about = "EVM transaction trace analyzer and visualizer (OpenTracer)")]
pub struct Cli {
    /// settings.toml path (default: $OPENTRACER_SETTINGS, else search the current dir and its parents).
    #[arg(long, global = true)]
    pub settings: Option<PathBuf>,
    /// RPC URL for debug_traceTransaction (repeatable; overrides rpcProviders), e.g. a local node.
    #[arg(long, global = true)]
    pub rpc: Vec<String>,
    /// Node client flavour.
    #[arg(long, global = true, default_value = "auto")]
    pub node: NodeKind,
    /// Never touch the network: use cache files, --trace-file and --meta only.
    #[arg(long, global = true)]
    pub offline: bool,
    /// EVM version (hard fork) to assume, e.g. shanghai, cancun, pectra, or "auto"
    /// (default; overrides `[settings] evmVersion`).
    #[arg(long, global = true, value_name = "FORK")]
    pub evm_version: Option<String>,
    /// Also print the detected EVM version on stdout (it always goes to stderr).
    #[arg(long, global = true)]
    pub show_evm: bool,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Source {
    Auto,
    Trueblocks,
    Etherscan,
}

#[derive(clap::Args, Clone, Default)]
pub struct OutArgs {
    /// Print the ABI/storage-decoded tree (Python visualizeASE_decoded).
    #[arg(long)]
    pub decoded: bool,
    /// Write an interactive HTML view to this file.
    #[arg(long, value_name = "F")]
    pub html: Option<PathBuf>,
    /// Write the trace tree as JSON to this file ("-" = stdout).
    #[arg(long, value_name = "F")]
    pub json: Option<PathBuf>,
    /// Colored terminal output.
    #[arg(long)]
    pub ansi: bool,
    /// Do not print the text tree.
    #[arg(long, short)]
    pub quiet: bool,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Fetch (or read from cache) a transaction trace, parse it and print the call tree.
    Trace {
        txhash: String,
        #[command(flatten)]
        out: OutArgs,
        /// Read the trace from this file (.json RPC result/response, or Python .json.gz cache).
        #[arg(long, value_name = "F")]
        trace_file: Option<PathBuf>,
        /// Transaction metadata file (TxMeta JSON, eth_getTransactionByHash object, or {tx, receipt}).
        #[arg(long, value_name = "F")]
        meta: Option<PathBuf>,
        /// Fetch the full (unpruned) trace; it is not written to the cache.
        #[arg(long)]
        full: bool,
    },
    /// Parse a saved trace file with a saved metadata file (offline).
    Parse {
        #[arg(long, value_name = "F")]
        trace: PathBuf,
        #[arg(long, value_name = "F")]
        meta: PathBuf,
        #[command(flatten)]
        out: OutArgs,
    },
    /// Fetch a trace into the Python cache (`cache/<tx>.json.gz`) or a file.
    Fetch {
        txhash: String,
        /// Output file (.json.gz = Python gzip+pickle, .json = JSON).
        #[arg(long, value_name = "F")]
        out: Option<PathBuf>,
        #[arg(long)]
        full: bool,
    },
    /// List the transactions of a contract (Python collectTransactionHistory).
    History {
        contract: String,
        #[arg(long)]
        end_block: Option<u64>,
        #[arg(long)]
        max_txs: Option<usize>,
        #[arg(long, value_enum, default_value = "auto")]
        source: Source,
        /// Also write the list to this file (one hash per line).
        #[arg(long, value_name = "F")]
        out: Option<PathBuf>,
    },
    /// Collect traces of a contract and infer invariants (Python collectTraceAndInvariants).
    Invariants {
        contract: String,
        #[arg(long)]
        end_block: u64,
        /// Locators JSON file: {"l1": [...], "l2": [...], "l3": [...]} (deposit / invest / withdraw).
        #[arg(long, value_name = "F")]
        locators: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "auto")]
        source: Source,
    },
    /// Python feature0(): fetch, parse and print one transaction (raw logs, tree, decoded tree).
    #[command(name = "feature0")]
    Feature0 {
        #[arg(default_value = FEATURE0_TX)]
        txhash: String,
    },
    /// Python feature1(): Punk_1 history, traces and the eight invariant categories.
    #[command(name = "feature1")]
    Feature1,
    /// Python feature2(): translate a trace to TxSpector format, compare with the ground truth.
    #[command(name = "feature2")]
    Feature2 {
        #[arg(default_value = FEATURE2_TX)]
        txhash: String,
    },
    /// Python storeATrace(txHash): fetch into cache/<tx>.json.gz unless present.
    #[command(name = "storeATrace")]
    StoreATrace { tx_hash: String },
    /// Python readATrace(txHash): print the cached trace as JSON.
    #[command(name = "readATrace")]
    ReadATrace { tx_hash: String },
    /// Python parseATrace(txHash): parse cache/<tx>.json.gz and print the tree.
    #[command(name = "parseATrace")]
    ParseATrace { tx_hash: String },
    /// Python collectTransactionHistory(contractAddress, endBlock=-1).
    #[command(name = "collectTransactionHistory")]
    CollectTransactionHistory {
        contract_address: String,
        #[arg(default_value_t = -1, allow_hyphen_values = true)]
        end_block: i64,
    },
    /// Python collectTraceAndInvariants(contract, endBlock, l1, l2, l3).
    #[command(name = "collectTraceAndInvariants")]
    CollectTraceAndInvariants {
        contract: String,
        end_block: u64,
        /// Locators JSON file {"l1": [...], "l2": [...], "l3": [...]}; default: all empty.
        #[arg(long, value_name = "F")]
        locators: Option<PathBuf>,
    },
}

fn history_source(s: Source) -> HistorySource {
    match s {
        Source::Auto => HistorySource::Auto,
        Source::Trueblocks => HistorySource::TrueBlocks,
        Source::Etherscan => HistorySource::Etherscan,
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let app = App::new(&cli)?;
    match cli.cmd {
        Cmd::Trace { txhash, out, trace_file, meta, full } => {
            let trace = app.load_trace(&txhash, trace_file.as_deref(), full).await?;
            let meta = app.load_meta(&txhash, meta.as_deref()).await?;
            glue::show(&app, &trace, &meta, &out).await
        }
        Cmd::Parse { trace, meta, out } => {
            let t = ot_fetch::read_trace_file(&trace)?;
            let m = ot_fetch::read_tx_meta_file(&meta)?;
            glue::show(&app, &t, &m, &out).await
        }
        Cmd::Fetch { txhash, out, full } => {
            let p = app.fetch(&txhash, out, full).await?;
            println!("{}", p.display());
            Ok(())
        }
        Cmd::History { contract, end_block, max_txs, source, out } => {
            let h = app.history(&contract, end_block, max_txs, history_source(source)).await?;
            for t in &h {
                println!("{t}");
            }
            if let Some(o) = out {
                ot_fetch::compressor::write_list_txt(o, &h)?;
            }
            Ok(())
        }
        Cmd::Invariants { contract, end_block, locators, source } => {
            glue::collect_trace_and_invariants(&app, &contract, end_block, locators.as_deref(), history_source(source)).await
        }
        Cmd::Feature0 { txhash } => feature0(&app, &txhash).await,
        Cmd::Feature1 => {
            let loc = glue::feature1_locators();
            glue::collect_trace_and_invariants_with(&app, FEATURE1_CONTRACT, FEATURE1_END_BLOCK, loc, HistorySource::Auto, true).await
        }
        Cmd::Feature2 { txhash } => txspector::feature2(&app, &txhash).await,
        Cmd::StoreATrace { tx_hash } => {
            app.store_a_trace(&tx_hash).await?;
            Ok(())
        }
        Cmd::ReadATrace { tx_hash } => {
            match ot_fetch::read_a_trace(&app.root, &tx_hash)? {
                Some(t) => println!("{}", serde_json::to_string(&ot_fetch::trace_to_value(&t))?),
                None => println!("None"),
            }
            Ok(())
        }
        Cmd::ParseATrace { tx_hash } => {
            let t = ot_fetch::read_a_trace(&app.root, &tx_hash)?
                .with_context(|| format!("{} not cached; run storeATrace first", tx_hash))?;
            let m = app.load_meta(&tx_hash, None).await?;
            glue::show(&app, &t, &m, &OutArgs::default()).await
        }
        Cmd::CollectTransactionHistory { contract_address, end_block } => {
            let eb = if end_block < 0 { None } else { Some(end_block as u64) };
            for t in app.history(&contract_address, eb, None, HistorySource::Auto).await? {
                println!("{t}");
            }
            Ok(())
        }
        Cmd::CollectTraceAndInvariants { contract, end_block, locators } => {
            glue::collect_trace_and_invariants(&app, &contract, end_block, locators.as_deref(), HistorySource::Auto).await
        }
    }
}

/// Python `feature0()`.
async fn feature0(app: &App, tx_hash: &str) -> Result<()> {
    app.change_logging_upper_bound(1000)?;
    // Step 1: Fetch a transaction trace
    app.store_a_trace(tx_hash).await?;
    let temp = ot_fetch::read_a_trace(&app.root, tx_hash)?.context("trace missing after storeATrace")?;
    let print_len = temp.struct_logs.len().min(10);
    let v = ot_fetch::trace_to_value(&temp);
    for l in v["structLogs"].as_array().into_iter().flatten().take(print_len) {
        println!("{}", ot_viz::pyrepr::repr(l));
    }
    // Step 2: Parse the transaction trace
    println!("=================== Trace Tree =====================");
    let meta = app.load_meta(tx_hash, None).await?;
    let mut tree = glue::parse(app, &temp, &meta).await?;
    println!("{}", ot_viz::render_text(&tree, false));
    // Step 3: Decode function ABI and Storage Accesses (dynamically track SHA3)
    if print_len < 10 {
        println!("=================== Trace is too short, likely a super simple transaction from EOA, skip Decoding Stage =====================");
        return Ok(());
    }
    println!("=================== Decoded Trace Tree =====================");
    glue::decode(app, &mut tree, &temp).await?;
    println!("{}", ot_viz::render_text(&tree, true));
    Ok(())
}
