//! Cache paths, identical to the Python layout so both implementations share
//! one cache. `root` is the folder that holds `settings.toml` (the Python repo
//! root, where `main.py` lives).

use std::path::{Path, PathBuf};

/// Python `parserPackage/functions.getPathFromCategoryTxHash(category, contract, txHash)`:
/// `<root>/Benchmarks_Traces/<category>/Txs/<contract>/<txHash>.json.gz`.
pub fn get_path_from_category_tx_hash(root: &Path, category: &str, contract: &str, tx_hash: &str) -> PathBuf {
    root.join("Benchmarks_Traces").join(category).join("Txs").join(contract).join(format!("{tx_hash}.json.gz"))
}

/// `main.py` `storeATrace` / `readATrace` path: `<root>/cache/<txHash>.json.gz`.
pub fn a_trace_path(root: &Path, tx_hash: &str) -> PathBuf {
    root.join("cache").join(format!("{tx_hash}.json.gz"))
}

/// `fetcher.storeTrace` path: `<root>/Benchmarks_Traces/Txs/<txHash>.json.gz`.
pub fn store_trace_path(root: &Path, tx_hash: &str) -> PathBuf {
    root.join("Benchmarks_Traces").join("Txs").join(format!("{tx_hash}.json.gz"))
}

/// `main.py` `writeDataSource` path: `<root>/cache/<contract>/<tx>.pickle`.
pub fn data_source_path(root: &Path, contract: &str, tx: &str) -> PathBuf {
    root.join("cache").join(contract).join(format!("{tx}.pickle"))
}

/// `main.py` `writeAccessList` path: `<root>/cache/<contract>_Access/<tx>.pickle`.
pub fn access_list_path(root: &Path, contract: &str, tx: &str) -> PathBuf {
    root.join("cache").join(format!("{contract}_Access")).join(format!("{tx}.pickle"))
}

/// `main.py` `writeSplitedTraceTree` path: `<root>/cache/<contract>_SplitedTraceTree/<tx>.pickle`.
pub fn splited_trace_tree_path(root: &Path, contract: &str, tx: &str) -> PathBuf {
    root.join("cache").join(format!("{contract}_SplitedTraceTree")).join(format!("{tx}.pickle"))
}

/// Python `compressor.setUpDirectories(script_dir, contract)`.
pub fn set_up_directories(root: &Path, contract: &str) -> std::io::Result<()> {
    for d in [contract.to_string(), format!("{contract}_Access"), format!("{contract}_SplitedTraceTree")] {
        std::fs::create_dir_all(root.join("cache").join(d))?;
    }
    Ok(())
}

/// `crawlPackage/database/etherScan.db`.
pub fn etherscan_db_path(root: &Path) -> PathBuf {
    root.join("crawlPackage").join("database").join("etherScan.db")
}

/// `crawlEtherscan.save_object/load_object` path: names that start with "0x" go to
/// `<root>/crawlPackage/cache/<name[0:3]>/<name>.pickle`, others to `<root>/crawlPackage/cache/<name>.pickle`.
pub fn crawl_object_path(root: &Path, filename: &str) -> PathBuf {
    let base = root.join("crawlPackage").join("cache");
    if filename.starts_with("0x") && filename.len() >= 3 {
        base.join(&filename[0..3]).join(format!("{filename}.pickle"))
    } else {
        base.join(format!("{filename}.pickle"))
    }
}
