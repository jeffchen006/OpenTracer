//! External services used by `constraintPackage` (Etherscan, QuickNode,
//! static analyzer, pickle caches, decoder helpers). The caller passes an
//! implementation; this crate does no network or file I/O.

use crate::error::{attribute_error, key_error, name_error, InvError, Result};
use crate::pyobj::{repr, Py};
use serde_json::Value;
use std::io::Write;

/// Port of `parserPackage/parser.py::proxyMap` (proxy -> implementation).
pub const PROXY_MAP: &[(&str, &str)] = &[
    ("0xf0358e8c3cd5fa238a29301d0bea3d63a17bedbe", "0x9b3be0cc5dd26fd0254088d03d8206792715588b"), // USDC vault: Harvest Finance
    ("0x053c80ea73dc6941f518a68e2fc52ac45bde7c9c", "0x9b3be0cc5dd26fd0254088d03d8206792715588b"), // USDT valut: Harvest Finance
    ("0x2db6c82ce72c8d7d770ba1b5f5ed0b6e075066d6", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"), // Cream.Finance1: crAMP Token
    ("0x44fbebd2f576670a6c33f6fc0b00aa8c5753b322", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"), // Cream.Finance2: crYUSD Token
    ("0x797aab1ce7c01eb727ab980762ba88e7133d2157", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"), // Cream.Finance2: crUSDT Token
    ("0xe89a6d0509faf730bd707bf868d9a2a744a363c7", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"), // Cream.Finance2: crUNI Token
    ("0x8c3b7a4320ba70f8239f83770c4015b5bc4e6f91", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"), // Cream.Finance2: crFEI Token
    ("0x3a70dfa7d2262988064a2d051dd47521e43c9bdd", "0x5f890841f657d90e081babdb532a05996af79fe6"), // BeanstalkFarms: BEAN3CRV-f
    ("0xd652c40fbb3f06d6b58cb9aa9cff063ee63d465d", "0x6523ac15ec152cb70a334230f6c5d62c5bd963f1"), // BeanstalkFarms: BEANLUSD-f
    ("0x26267e41ceca7c8e0f143554af707336f27fa051", "0xd77e28a1b9a9cfe1fc2eee70e391c05d25853cbf"), // RariCapital2_1: fETH
    ("0xebe0d1cb6a0b8569929e062d67bfbc07608f0a47", "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9"), // RariCapital2_1: fUSDC
    ("0xe097783483d1b7527152ef8b150b99b9b2700c8d", "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9"), // RariCapital2_1: fUSDT
    ("0x8922c1147e141c055fddfc0ed5a119f3378c8ef8", "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9"), // RariCapital2_1: fFrax
    ("0x88a69b4e698a4b090df6cf5bd7b2d47325ad30a3", "0x15fda9f60310d09fea54e3c99d1197dff5107248"), // Nomad bridge: WBTC
    ("0x051ebd717311350f1684f89335bed4abd083a2b6", "0x2bbd66fc4898242bdbd2583bbe1d76e8b8f71445"), // DODO
    ("0xc1e088fc1323b20bcbee9bd1b9fc9546db5624c5", "0xf480ee81a54e21be47aa02d0f9e29985bc7667c4"), // BeanstalkFarms interface
];

/// `proxyMap[contract]` if `contract in proxyMap`.
pub fn proxy_lookup(contract: &str) -> Option<&'static str> {
    PROXY_MAP.iter().find(|(p, _)| *p == contract).map(|(_, i)| *i)
}

/// External calls made by the `infer*` functions. Values have the shape of
/// the Python objects (JSON arrays stand for lists and tuples).
pub trait Services {
    /// `CrawlEtherscan().Contract2ABI(contract)`: list of ABI entries.
    fn contract2_abi(&self, contract: &str) -> Result<Value>;
    /// `CrawlQuickNode().Tx2Details(tx)`: dict with at least `"from"`.
    fn tx2_details(&self, tx: &str) -> Result<Value>;
    /// `CrawlQuickNode().Tx2Block(tx)`: block number (int).
    fn tx2_block(&self, tx: &str) -> Result<Value>;
    /// `CrawlQuickNode().TokenBalanceOf(token, account, block)`. The Python
    /// method prints cache messages to stdout; an implementation may write
    /// them to `out`.
    fn token_balance_of(&self, out: &mut dyn Write, token: &str, account: &str, block: &Value) -> Result<Value>;
    /// `Analyzer().contract2funcSigMap(contract)`:
    /// `{selector: [name, inputTypes, outputTypes, readOnly]}`.
    fn contract2_func_sig_map(&self, contract: &str) -> Result<Value>;
    /// `decoder().type2length(type)`. Python `decoder` has no such method,
    /// so the default is the Python `AttributeError`.
    fn type2_length(&self, _ty: &str) -> Result<Value> {
        Err(attribute_error("'decoder' object has no attribute 'type2length'"))
    }

    // ---- oracleControl.py: these names are not defined in the Python code
    // base (NameError there); the defaults reproduce that.

    /// `FilterTx()`.
    fn filter_tx_new(&self) -> Result<()> { Err(name_error("FilterTx")) }
    /// `FilterTx().contract2Category(contract)`.
    fn contract2_category(&self, _contract: &str) -> Result<Value> { Err(name_error("FilterTx")) }
    /// `FilterTx().contract2ExploitTx(contract)`.
    fn contract2_exploit_tx(&self, _contract: &str) -> Result<Value> { Err(name_error("FilterTx")) }
    /// `categoryContract2Paths(category, contract)`: `[txList, paths]`.
    fn category_contract2_paths(&self, _category: &Value, _contract: &str) -> Result<Value> {
        Err(name_error("categoryContract2Paths"))
    }
    /// `printFPMap(invariantMap, FPMap, benchmark)`.
    fn print_fp_map(&self, _out: &mut dyn Write, _invariant_map: &Py, _fp_map: &Py, _benchmark: &str) -> Result<()> {
        Err(name_error("printFPMap"))
    }
    /// `os.path.exists(SCRIPT_DIR + "/../cache/" + contract + "_SplitedTraceTree")`.
    fn splited_trace_tree_exists(&self, contract: &str) -> bool;
    /// `utilsPackage.compressor.readDataSource(path)`: list of unpickled
    /// objects. `path` is relative to `constraintPackage/`, e.g.
    /// `cache/trainingSet/bZx2.pickle`.
    fn read_data_source(&self, path: &str) -> Result<Value>;
    /// `readSplitedTraceTree(SCRIPT_DIR, contract, tx)`: list of unpickled
    /// objects, each a list of trace trees `{"info": {...}, "internalCalls": [...]}`.
    fn read_splited_trace_tree(&self, contract: &str, tx: &str) -> Result<Value>;
}

/// `Services` backed by one JSON document (used by the golden tests; also
/// handy for offline runs). Missing entries raise `KeyError`, like the stubs
/// of the Python test harness. Keys:
/// `abi`, `tx_details`, `tx_block`, `func_sig_map` (by contract/tx),
/// `token_balance` (`"token|account|block"`), `type_length` (by type, absent
/// = no `type2length`), `filter_tx` (bool), `category`, `exploit_tx`, `paths`
/// (by contract), `print_fp_map` (bool: prints `FPMap` repr),
/// `exists` (list of contracts), `data_source` (by path),
/// `trace_tree` (`"contract|tx"`, absent = `[]`).
#[derive(Clone, Debug, Default)]
pub struct JsonServices(pub Value);

impl JsonServices {
    fn lookup(&self, table: &str, key: &str) -> Result<Value> {
        self.0.get(table).and_then(|t| t.get(key)).cloned().ok_or_else(|| key_error(crate::pyobj::str_repr(key)))
    }
    fn flag(&self, k: &str) -> bool { self.0.get(k).and_then(Value::as_bool).unwrap_or(false) }
}

impl Services for JsonServices {
    fn contract2_abi(&self, c: &str) -> Result<Value> { self.lookup("abi", c) }
    fn tx2_details(&self, tx: &str) -> Result<Value> { self.lookup("tx_details", tx) }
    fn tx2_block(&self, tx: &str) -> Result<Value> { self.lookup("tx_block", tx) }
    fn token_balance_of(&self, _out: &mut dyn Write, token: &str, account: &str, block: &Value) -> Result<Value> {
        self.lookup("token_balance", &format!("{token}|{account}|{block}"))
    }
    fn contract2_func_sig_map(&self, c: &str) -> Result<Value> { self.lookup("func_sig_map", c) }
    fn type2_length(&self, ty: &str) -> Result<Value> {
        if self.0.get("type_length").is_none() {
            return Err(attribute_error("'decoder' object has no attribute 'type2length'"));
        }
        self.lookup("type_length", ty)
    }
    fn filter_tx_new(&self) -> Result<()> {
        if self.flag("filter_tx") { Ok(()) } else { Err(name_error("FilterTx")) }
    }
    fn contract2_category(&self, c: &str) -> Result<Value> { self.lookup("category", c) }
    fn contract2_exploit_tx(&self, c: &str) -> Result<Value> { self.lookup("exploit_tx", c) }
    fn category_contract2_paths(&self, _cat: &Value, c: &str) -> Result<Value> { self.lookup("paths", c) }
    fn print_fp_map(&self, out: &mut dyn Write, _inv: &Py, fp: &Py, _b: &str) -> Result<()> {
        if !self.flag("print_fp_map") {
            return Err(name_error("printFPMap"));
        }
        writeln!(out, "{}", repr(fp)).map_err(InvError::from)
    }
    fn splited_trace_tree_exists(&self, c: &str) -> bool {
        self.0.get("exists").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(c)))
    }
    fn read_data_source(&self, path: &str) -> Result<Value> {
        Ok(self.0.get("data_source").and_then(|t| t.get(path)).cloned().unwrap_or(Value::Array(vec![])))
    }
    fn read_splited_trace_tree(&self, c: &str, tx: &str) -> Result<Value> {
        let k = format!("{c}|{tx}");
        Ok(self.0.get("trace_tree").and_then(|t| t.get(&k)).cloned().unwrap_or(Value::Array(vec![])))
    }
}
