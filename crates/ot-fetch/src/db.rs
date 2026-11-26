//! Port of `crawlPackage/cacheDatabase.py`. Same sqlite file
//! (`crawlPackage/database/etherScan.db`) and schema as Python.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS transactions (
        transactionHash TEXT PRIMARY KEY,
        blockNumber INTEGER,
        transactionIndex INTEGER,
        contractAddress TEXT,
        fromAddress TEXT,
        toAddress TEXT,
        status TEXT,
        type TEXT,
        gasUsed INTEGER,
        cumulativeGasUsed INTEGER,
        effectiveGasPrice INTEGER
    , input TEXT, value TEXT);
CREATE TABLE IF NOT EXISTS contracts (
        contractAddress TEXT PRIMARY KEY,
        SourceCode TEXT,
        ABI TEXT,
        ContractName TEXT,
        CompilerVersion TEXT,
        OptimizationUsed TEXT,
        Runs TEXT,
        ConstructorArguments TEXT,
        EVMVersion TEXT,
        Library TEXT,
        LicenseType TEXT,
        Proxy TEXT,
        Implementation TEXT,
        SwarmSource TEXT
    );";

/// Contract fields in table order (after `contractAddress`).
pub const CONTRACT_FIELDS: [&str; 13] = [
    "SourceCode", "ABI", "ContractName", "CompilerVersion", "OptimizationUsed", "Runs", "ConstructorArguments",
    "EVMVersion", "Library", "LicenseType", "Proxy", "Implementation", "SwarmSource",
];

/// Handle to `etherScan.db`.
pub struct CacheDb {
    pub conn: Connection,
}

/// int or hex string → i64 (Python `int(x, 16)` when not an int).
fn int_field(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)),
        Value::String(s) => {
            let h = s.trim_start_matches("0x");
            i64::from_str_radix(h, 16).ok().or_else(|| s.parse().ok())
        }
        _ => None,
    }
}

fn text_field(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn sql_to_json(v: rusqlite::types::ValueRef<'_>) -> Value {
    use rusqlite::types::ValueRef::*;
    match v {
        Null => Value::Null,
        Integer(i) => json!(i),
        Real(f) => json!(f),
        Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        Blob(b) => Value::String(format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())),
    }
}

impl CacheDb {
    /// Open (and create when missing) the database with the Python schema.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).ok();
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.execute_batch(SCHEMA)?;
        Ok(CacheDb { conn })
    }

    /// In-memory database (tests).
    pub fn memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        Ok(CacheDb { conn })
    }

    /// Python `_save_transaction_receipt(receipt, cur, txHash, conn)`.
    pub fn save_transaction_receipt(&self, receipt: &Value, _tx_hash: &str) -> Result<()> {
        let g = |k: &str| receipt.get(k);
        // Python stores int status as hex(status) string.
        let status = match g("status") {
            Some(Value::Number(n)) => Some(format!("{:#x}", n.as_u64().unwrap_or(0))),
            v => text_field(v),
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO transactions (
        transactionHash, blockNumber, contractAddress, cumulativeGasUsed,
        effectiveGasPrice, fromAddress, gasUsed, status, toAddress, transactionIndex, type, input, value
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                text_field(g("transactionHash")),
                int_field(g("blockNumber")),
                text_field(g("contractAddress")),
                int_field(g("cumulativeGasUsed")),
                int_field(g("effectiveGasPrice")),
                text_field(g("from")),
                int_field(g("gasUsed")),
                status,
                text_field(g("to")),
                int_field(g("transactionIndex")),
                text_field(g("type")),
                text_field(g("input")),
                text_field(g("value")),
            ],
        )?;
        Ok(())
    }

    /// Python `_load_transaction_receipt(transaction_hash, cur)`: same dict keys.
    pub fn load_transaction_receipt(&self, tx_hash: &str) -> Result<Option<Value>> {
        const KEYS: [&str; 13] = [
            "transactionHash", "blockNumber", "transactionIndex", "contractAddress", "from", "to", "status", "type",
            "gasUsed", "cumulativeGasUsed", "effectiveGasPrice", "input", "value",
        ];
        let mut st = self.conn.prepare(
            "SELECT transactionHash, blockNumber, transactionIndex, contractAddress, fromAddress, toAddress, status, type,
                    gasUsed, cumulativeGasUsed, effectiveGasPrice, input, value FROM transactions WHERE transactionHash = ?",
        )?;
        Ok(st
            .query_row([tx_hash], |r| {
                let mut m = Map::new();
                for (i, k) in KEYS.iter().enumerate() {
                    m.insert(k.to_string(), sql_to_json(r.get_ref(i)?));
                }
                Ok(Value::Object(m))
            })
            .optional()?)
    }

    /// Python `_save_contract(receipt, cur, contractAddress, conn)`.
    pub fn save_contract(&self, receipt: &Value, contract_address: &str) -> Result<()> {
        let o = receipt.as_object().context("Error: receipt is not a dictionary")?;
        if let Some(k) = CONTRACT_FIELDS.iter().find(|k| !o.contains_key(**k)) {
            anyhow::bail!("Error: receipt is missing a key ({k})");
        }
        let vals: Vec<Option<String>> = CONTRACT_FIELDS.iter().map(|k| text_field(o.get(*k))).collect();
        let mut p: Vec<&dyn rusqlite::ToSql> = vec![&contract_address];
        for v in &vals {
            p.push(v);
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO contracts (
        contractAddress, SourceCode, ABI, ContractName, CompilerVersion, OptimizationUsed, Runs,
        ConstructorArguments, EVMVersion, Library, LicenseType, Proxy, Implementation, SwarmSource
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            p.as_slice(),
        )?;
        Ok(())
    }

    /// Python `_load_contract(contractAddress, cur)`.
    pub fn load_contract(&self, contract_address: &str) -> Result<Option<Value>> {
        let mut st = self.conn.prepare(
            "SELECT contractAddress, SourceCode, ABI, ContractName, CompilerVersion, OptimizationUsed, Runs,
                    ConstructorArguments, EVMVersion, Library, LicenseType, Proxy, Implementation, SwarmSource
             FROM contracts WHERE contractAddress = ?",
        )?;
        Ok(st
            .query_row([contract_address], |r| {
                let mut m = Map::new();
                m.insert("contractAddress".into(), sql_to_json(r.get_ref(0)?));
                for (i, k) in CONTRACT_FIELDS.iter().enumerate() {
                    m.insert(k.to_string(), sql_to_json(r.get_ref(i + 1)?));
                }
                Ok(Value::Object(m))
            })
            .optional()?)
    }
}
