//! Port of `constraintPackage/oracleControl.py`.
//!
//! `FilterTx`, `categoryContract2Paths` and `printFPMap` are not defined
//! anywhere in the Python code base; they come from [`Services`] (whose
//! defaults raise the Python `NameError`).

use crate::common::pl;
use crate::error::{exit, key_error, Result};
use crate::pprint::pprint2;
use crate::pyobj::{
    add, append, contains, geti, gets, lower, py_eq, py_gt, py_iter, py_len, py_lt, py_max, py_min, py_str, repr,
    str_repr, sub, truediv, unpack2, Py, PyDict,
};
use crate::services::Services;
use std::io::Write;

/// Oracle call argument (Python literal in `benchmark2Oracle`).
#[derive(Clone, Copy, Debug)]
pub enum A {
    S(&'static str),
    I(i64),
    B(bool),
}

impl A {
    fn py(self) -> Py {
        match self {
            A::S(s) => Py::s(s),
            A::I(i) => Py::i(i),
            A::B(b) => Py::Bool(b),
        }
    }
}

/// `Benchmark2Contract`.
pub const BENCHMARK2_CONTRACT: &[(&str, &str)] = &[
    ("RoninNetwork", "0x8407dc57739bcda7aa53ca6f12f82f9d51c2f21e"),
    ("HarmonyBridge", "0xf9fb1c508ff49f78b60d3a96dea99fa5d7f3a8a6"),
    ("HarmonyBridge_interface", "0x715cdda5e9ad30a0ced14940f9997ee611496de6"),
    ("Nomad", "0x88a69b4e698a4b090df6cf5bd7b2d47325ad30a3"),
    ("PolyNetwork", "0x250e76987d838a75310c34bf422ea9f1ac4cc906"),
    ("bZx2", "0x85ca13d8496b2d22d6518faeb524911e096dd7e0"),
    ("Warp", "0x6046c3Ab74e6cE761d218B9117d5c63200f4b406"),
    ("Warp_interface", "0xba539b9a5c2d412cb10e5770435f362094f9541c"),
    ("CheeseBank_1", "0x5E181bDde2fA8af7265CB3124735E9a13779c021"),
    ("CheeseBank_2", "0x4c2a8A820940003cfE4a16294B239C8C55F29695"),
    ("CheeseBank_3", "0xA80e737Ded94E8D2483ec8d2E52892D9Eb94cF1f"),
    ("InverseFi", "0x7Fcb7DAC61eE35b3D4a51117A7c58D53f0a8a670"),
    ("CreamFi1_1", "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754"),
    ("CreamFi1_2", "0xd06527d5e56a3495252a528c4987003b712860ee"),
    ("CreamFi2_1", "0x44fbebd2f576670a6c33f6fc0b00aa8c5753b322"),
    ("CreamFi2_2", "0x797aab1ce7c01eb727ab980762ba88e7133d2157"),
    ("CreamFi2_3", "0xe89a6d0509faf730bd707bf868d9a2a744a363c7"),
    ("CreamFi2_4", "0x8c3b7a4320ba70f8239f83770c4015b5bc4e6f91"),
    ("RariCapital1", "0xec260f5a7a729bb3d0c42d292de159b4cb1844a3"),
    ("RariCapital2_1", "0x26267e41ceca7c8e0f143554af707336f27fa051"),
    ("RariCapital2_2", "0xebe0d1cb6a0b8569929e062d67bfbc07608f0a47"),
    ("RariCapital2_3", "0xe097783483d1b7527152ef8b150b99b9b2700c8d"),
    ("RariCapital2_4", "0x8922c1147e141c055fddfc0ed5a119f3378c8ef8"),
    ("XCarnival", "0x5417da20ac8157dd5c07230cfc2b226fdcfc5663"),
    ("Harvest1_fUSDT", "0x053c80ea73dc6941f518a68e2fc52ac45bde7c9c"),
    ("Harvest2_fUSDC", "0xf0358e8c3cd5fa238a29301d0bea3d63a17bedbe"),
    ("ValueDeFi", "0xddd7df28b1fb668b77860b473af819b03db61101"),
    ("Yearn1", "0x9c211bfa6dc329c5e757a223fb72f5481d676dc1"),
    ("VisorFi", "0xc9f27a50f82571c1c8423a42970613b8dbda14ef"),
    ("UmbrellaNetwork", "0xb3fb1d01b07a706736ca175f827e4f56021b85de"),
    ("PickleFi", "0x6847259b2B3A4c17e7c43C54409810aF48bA5210"),
    ("Eminence", "0x5ade7aE8660293F2ebfcEfaba91d141d72d221e8"),
    ("Opyn", "0x951d51baefb72319d9fbe941e1615938d89abfe2"),
    ("IndexFi", "0x5bd628141c62a901e0a83e630ce5fafa95bbdee4"),
    ("RevestFi", "0xa81bd16aa6f6b25e66965a2f842e9c806c0aa11f"),
    ("RevestFi_interface", "0x2320a28f52334d62622cc2eafa15de55f9987ed9"),
    ("DODO", "0x2bbd66fc4898242bdbd2583bbe1d76e8b8f71445"),
    ("Punk_1", "0x3BC6aA2D25313ad794b2D67f83f21D341cc3f5fb"),
    ("Punk_2", "0x1F3b04c8c96A31C7920372FFa95371C80A4bfb0D"),
    ("Punk_3", "0x929cb86046E421abF7e1e02dE7836742654D49d6"),
    ("BeanstalkFarms", "0x3a70dfa7d2262988064a2d051dd47521e43c9bdd"),
];

/// `benchmark2suspiciousFuncs`.
pub const BENCHMARK2_SUSPICIOUS_FUNCS: &[(&str, &[&str])] = &[
    ("bZx2", &["borrowTokenFromDeposit"]),
    ("CheeseBank_1", &["borrow"]),
    ("CheeseBank_2", &["borrow"]),
    ("CheeseBank_3", &["borrow"]),
    ("Warp_interface", &["borrowSC", "getBorrowLimit"]),
    ("InverseFi", &["borrow"]),
    ("CreamFi2_1", &["borrow"]),
    ("CreamFi2_2", &["borrow"]),
    ("CreamFi2_3", &["borrow"]),
    ("CreamFi2_4", &["borrow"]),
    ("Harvest1_fUSDT", &["deposit", "withdraw"]),
    ("Harvest2_fUSDC", &["deposit", "withdraw"]),
    ("ValueDeFi", &["depositFor", "withdrawFor"]),
];

/// `benchmark2Oracle`: `(benchmark, [(oracleAddr, funcName, args)])`.
pub const BENCHMARK2_ORACLE: &[(&str, &[(&str, &str, &[A])])] = &[
    ("bZx2", &[
        ("0x38a5cf926a0b9b5fe3a265c57d184ad8c0af05b6", "getExpectedRate", &[A::S("0x57ab1ec28d129707052df4df418d58a2d46d5f51"), A::S("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"), A::I(10000000000000000), A::B(false)]),
        ("0x38a5cf926a0b9b5fe3a265c57d184ad8c0af05b6", "getExpectedRate", &[A::S("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"), A::S("0x57ab1ec28d129707052df4df418d58a2d46d5f51"), A::I(10000000000000000), A::B(false)]),
    ]),
    ("Warp_interface", &[
        ("0x4a224cd0517f08b26608a2f73bf390b01a6618c8", "getUnderlyingPrice", &[A::S("0xa478c2975ab1ea89e8196811f51a7b7ade33eb11")]),
        ("0x4a224cd0517f08b26608a2f73bf390b01a6618c8", "getUnderlyingPrice", &[A::S("0xbb2b8038a1640196fbe3e38816f3e67cba72d940")]),
        ("0x4a224cd0517f08b26608a2f73bf390b01a6618c8", "getUnderlyingPrice", &[A::S("0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852")]),
        ("0x4a224cd0517f08b26608a2f73bf390b01a6618c8", "getUnderlyingPrice", &[A::S("0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc")]),
    ]),
    ("CheeseBank_1", &[
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x7e4956688367fb28de3c0a62193f59b1526a00e7")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x5e181bdde2fa8af7265cb3124735e9a13779c021")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x4c2a8a820940003cfe4a16294b239c8c55f29695")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0x5e181bdde2fa8af7265cb3124735e9a13779c021")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0x7e4956688367fb28de3c0a62193f59b1526a00e7")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f")]),
    ]),
    ("CheeseBank_2", &[
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x7e4956688367fb28de3c0a62193f59b1526a00e7")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x5e181bdde2fa8af7265cb3124735e9a13779c021")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x4c2a8a820940003cfe4a16294b239c8c55f29695")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0x5e181bdde2fa8af7265cb3124735e9a13779c021")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0x7e4956688367fb28de3c0a62193f59b1526a00e7")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f")]),
    ]),
    ("CheeseBank_3", &[
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x7e4956688367fb28de3c0a62193f59b1526a00e7")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x5e181bdde2fa8af7265cb3124735e9a13779c021")]),
        ("0x833e440332caa07597a5116fbb6163f0e15f743d", "getUnderlyingPrice", &[A::S("0x4c2a8a820940003cfe4a16294b239c8c55f29695")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0x5e181bdde2fa8af7265cb3124735e9a13779c021")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0x7e4956688367fb28de3c0a62193f59b1526a00e7")]),
        ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35", "getUnderlyingPrice", &[A::S("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f")]),
    ]),
    ("InverseFi", &[
        ("0xe8929afd47064efd36a7fb51da3f8c5eb40c4cb4", "getUnderlyingPrice", &[A::S("0x7fcb7dac61ee35b3d4a51117a7c58d53f0a8a670")]),
        ("0xe8929afd47064efd36a7fb51da3f8c5eb40c4cb4", "getUnderlyingPrice", &[A::S("0x1429a930ec3bcf5aa32ef298ccc5ab09836ef587")]),
        ("0xe8929afd47064efd36a7fb51da3f8c5eb40c4cb4", "getUnderlyingPrice", &[A::S("0x7fcb7dac61ee35b3d4a51117a7c58d53f0a8a670")]),
    ]),
    ("CreamFi2_1", &[
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0x4baa77013ccd6705ab0522853cb0e9d453579dd4")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
    ]),
    ("CreamFi2_2", &[
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0x4baa77013ccd6705ab0522853cb0e9d453579dd4")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
    ]),
    ("CreamFi2_3", &[
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0x4baa77013ccd6705ab0522853cb0e9d453579dd4")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
    ]),
    ("CreamFi2_4", &[
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0x4baa77013ccd6705ab0522853cb0e9d453579dd4")]),
        ("0x338eee1f7b89ce6272f302bdc4b952c13b221f1d", "getUnderlyingPrice", &[A::S("0xd06527d5e56a3495252a528c4987003b712860ee")]),
    ]),
    ("Harvest1_fUSDT", &[
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(0)]),
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(1)]),
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(2)]),
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(3)]),
    ]),
    ("Harvest2_fUSDC", &[
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(0)]),
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(1)]),
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(2)]),
        ("0x45f783cce6b7ff23b2ab2d70e416cdb7d6055f51", "balances", &[A::I(3)]),
    ]),
    ("ValueDeFi", &[
        ("0xba5d28f4ecee5586d616024c74e4d791e01adee7", "balanceOf", &[A::S("0x6c3f90f043a72fa612cbac8115ee7e52bde6e490"), A::B(true)]),
        ("0xba5d28f4ecee5586d616024c74e4d791e01adee7", "balanceOf", &[A::S("0x6c3f90f043a72fa612cbac8115ee7e52bde6e490"), A::B(false)]),
    ]),
];

/// `replaceMap`.
pub const REPLACE_MAP: &[(&str, &str)] = &[
    ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35+getUnderlyingPrice+['0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f']",
     "0x833e440332caa07597a5116fbb6163f0e15f743d+getUnderlyingPrice+['0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f']"),
    ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35+getUnderlyingPrice+['0x7e4956688367fb28de3c0a62193f59b1526a00e7']",
     "0x833e440332caa07597a5116fbb6163f0e15f743d+getUnderlyingPrice+['0x7e4956688367fb28de3c0a62193f59b1526a00e7']"),
    ("0x9e30a82e98c17650b4e4ce6c45a9779349073b35+getUnderlyingPrice+['0x5e181bdde2fa8af7265cb3124735e9a13779c021']",
     "0x833e440332caa07597a5116fbb6163f0e15f743d+getUnderlyingPrice+['0x5e181bdde2fa8af7265cb3124735e9a13779c021']"),
];

/// `replaceBackMap`.
pub const REPLACE_BACK_MAP: &[(&str, &str)] = &[
    ("0x833e440332caa07597a5116fbb6163f0e15f743d+getUnderlyingPrice+['0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f']",
     "0x9e30a82e98c17650b4e4ce6c45a9779349073b35+getUnderlyingPrice+['0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f']"),
    ("0x833e440332caa07597a5116fbb6163f0e15f743d+getUnderlyingPrice+['0x7e4956688367fb28de3c0a62193f59b1526a00e7']",
     "0x9e30a82e98c17650b4e4ce6c45a9779349073b35+getUnderlyingPrice+['0x7e4956688367fb28de3c0a62193f59b1526a00e7']"),
    ("0x833e440332caa07597a5116fbb6163f0e15f743d+getUnderlyingPrice+['0x5e181bdde2fa8af7265cb3124735e9a13779c021']",
     "0x9e30a82e98c17650b4e4ce6c45a9779349073b35+getUnderlyingPrice+['0x5e181bdde2fa8af7265cb3124735e9a13779c021']"),
];

fn table<T: Copy>(t: &[(&str, T)], k: &str) -> Result<T> {
    t.iter().find(|(n, _)| *n == k).map(|(_, v)| *v).ok_or_else(|| key_error(str_repr(k)))
}

fn replace_key(k: &str) -> Option<&'static str> { REPLACE_MAP.iter().find(|(a, _)| *a == k).map(|(_, b)| *b) }

/// Port of `constraintPackage/oracleControl.py::searcher` (`oracleValues`
/// is a dict `oracleName -> [(types, values), ...]`).
#[derive(Default, Debug, Clone)]
pub struct Searcher {
    pub oracle_values: PyDict,
}

impl Searcher {
    /// Port of `searcher.reset`.
    pub fn reset(&mut self) { self.oracle_values = PyDict::new() }

    /// Port of `searcher.searchForOracle`. `trace_tree`:
    /// `{"info": {...}, "internalCalls": [...]}`.
    pub fn search_for_oracle(&mut self, trace_tree: &Py, oracles: &[(&str, &str, &[A])]) -> Result<()> {
        let info = gets(trace_tree, "info")?;
        for (addr, fname, args) in oracles {
            let args: Vec<Py> = args.iter().map(|a| a.py()).collect();
            if contains(&info, &Py::s("addr"))? && lower(&gets(&info, "addr")?)? == addr.to_lowercase() {
                if contains(&info, &Py::s("name"))? && py_eq(&gets(&info, "name")?, &Py::s(*fname)) {
                    if contains(&info, &Py::s("Decoded calldata"))? {
                        let dc = gets(&info, "Decoded calldata")?;
                        let mut is_match = py_len(&dc)? == args.len();
                        if is_match {
                            for (ii, a) in args.iter().enumerate() {
                                if !py_eq(&geti(&dc, ii as i64)?, a) {
                                    is_match = false;
                                    break;
                                }
                            }
                        }
                        if is_match {
                            let rv = Py::Tuple(vec![
                                gets(&info, "Decoded returnvalue types")?,
                                gets(&info, "Decoded returnvalue")?,
                            ]);
                            let name = Py::s(format!("{addr}+{fname}+{}", repr(&Py::List(args.clone()))));
                            match self.oracle_values.get_mut(&name) {
                                Some(v) => append(v, rv)?,
                                None => self.oracle_values.insert(name, Py::List(vec![rv])),
                            }
                        }
                    }
                }
            }
        }
        for child in py_iter(&gets(trace_tree, "internalCalls")?)? {
            self.search_for_oracle(&child, oracles)?;
        }
        Ok(())
    }
}

/// Port of `constraintPackage/oracleControl.py::parseTraceTree`.
pub fn parse_trace_tree(out: &mut dyn Write, svc: &dyn Services, benchmark: &str, tx: &str) -> Result<PyDict> {
    let contract = table(BENCHMARK2_CONTRACT, benchmark)?;
    let oracles = table(BENCHMARK2_ORACLE, benchmark)?;
    let _suspicious = table(BENCHMARK2_SUSPICIOUS_FUNCS, benchmark)?;
    let sp = Py::from_json(&svc.read_splited_trace_tree(contract, tx)?);
    let trees = geti(&sp, 0)?;
    let mut total = PyDict::new();
    let mut s = Searcher::default();
    for tree in py_iter(&trees)? {
        let info = gets(&tree, "info")?;
        if !contains(&info, &Py::s("name"))? {
            pl(out, tx)?;
        }
        let _func_name = gets(&info, "name")?;
        s.reset();
        s.search_for_oracle(&tree, oracles)?;
        for (key, vals) in s.oracle_values.iter() {
            let k = py_str(key);
            let target = Py::s(replace_key(&k).unwrap_or(&k));
            if !total.contains(key) {
                total.insert(target, vals.clone());
            } else {
                let cur = total.item(&target)?.clone();
                total.insert(target, add(&cur, vals)?);
            }
        }
    }
    Ok(total)
}

fn is_empty_tree(sp: &Py) -> Result<bool> {
    Ok(match sp {
        Py::List(v) => v.is_empty() || (v.len() == 1 && matches!(&v[0], Py::List(w) if w.is_empty())),
        _ => false,
    })
}

/// Checks of the `(types, values)` pair; returns `values[0]`.
fn checked_value(tvp: &Py) -> Result<Py> {
    let types = geti(tvp, 0)?;
    if py_len(&types)? != 1 {
        return Err(exit("Warning: oracle type is not uint256"));
    }
    if !py_eq(&geti(&types, 0)?, &Py::s("uint256")) {
        return Err(exit("Warning: oracle type is not uint256"));
    }
    let values = geti(tvp, 1)?;
    if py_len(&values)? != 1 {
        return Err(exit("Warning: oracle value is not 1"));
    }
    geti(&values, 0)
}

fn list_mut<'a>(d: &'a mut PyDict, k: &Py, idx: usize) -> Option<&'a mut Vec<Py>> {
    match d.get_mut(k) {
        Some(Py::Tuple(t)) => match t.get_mut(idx) {
            Some(Py::List(v)) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

fn list_get(d: &PyDict, k: &Py, idx: usize) -> Vec<Py> {
    match d.get(k) {
        Some(Py::Tuple(t)) => match t.get(idx) {
            Some(Py::List(v)) => v.clone(),
            _ => vec![],
        },
        _ => vec![],
    }
}

/// Port of `constraintPackage/oracleControl.py::inferOracleRange`.
pub fn infer_oracle_range(out: &mut dyn Write, svc: &dyn Services, benchmarks: &[&str]) -> Result<()> {
    svc.filter_tx_new()?;
    for &benchmark in benchmarks {
        let contract = table(BENCHMARK2_CONTRACT, benchmark)?;
        let category = svc.contract2_category(contract)?;
        let (tx_list, _) = unpack2(&Py::from_json(&svc.category_contract2_paths(&category, contract)?))?;
        let exploit_tx = Py::from_json(&svc.contract2_exploit_tx(contract)?);

        if !svc.splited_trace_tree_exists(contract) {
            pl(out, &format!("does not exist: {benchmark} {contract}"))?;
            continue;
        }
        pl(out, &format!("====== benchmark {benchmark}: "))?;

        let mut oracle_map = PyDict::new();
        let mut oracle_dev = PyDict::new();
        let train = geti(&Py::from_json(&svc.read_data_source(&format!("cache/trainingSet/{benchmark}.pickle"))?), 0)?;
        let _testing = geti(&Py::from_json(&svc.read_data_source(&format!("cache/testingSet/{benchmark}.pickle"))?), 0)?;

        let txs = py_iter(&tx_list)?;
        let mut counter: i64 = -1;
        for tx in &txs {
            counter += 1;
            let tx = lower(tx)?;
            let sp = Py::from_json(&svc.read_splited_trace_tree(contract, &tx)?);
            if is_empty_tree(&sp)? {
                continue;
            }
            if !contains(&train, &Py::s(tx.clone()))? {
                break;
            }
            if py_len(&sp)? != 1 {
                return Err(exit("oracleControl: len(splitedTraceTree) != 1"));
            }
            let tov = parse_trace_tree(out, svc, benchmark, &tx)?;
            for (key, pairs) in tov.iter() {
                if !oracle_map.contains(key) {
                    oracle_map.insert(key.clone(), Py::Tuple(vec![Py::List(vec![]), Py::List(vec![])]));
                    oracle_dev.insert(key.clone(), Py::Tuple(vec![Py::List(vec![]), Py::List(vec![])]));
                }
                for tvp in py_iter(pairs)? {
                    let value = checked_value(&tvp)?;
                    if let Some(v) = list_mut(&mut oracle_map, key, 0) { v.push(value) }
                    if let Some(v) = list_mut(&mut oracle_map, key, 1) { v.push(Py::s(tx.clone())) }
                    if list_get(&oracle_dev, key, 0).is_empty() {
                        if let Some(v) = list_mut(&mut oracle_dev, key, 0) { v.push(Py::i(0)) }
                    } else {
                        let vals = list_get(&oracle_map, key, 0);
                        let old = &vals[vals.len() - 2];
                        let new = &vals[vals.len() - 1];
                        let ratio = truediv(&sub(new, old)?, new)?;
                        if let Some(v) = list_mut(&mut oracle_dev, key, 0) { v.push(ratio) }
                    }
                    if let Some(v) = list_mut(&mut oracle_dev, key, 1) { v.push(Py::s(tx.clone())) }
                }
            }
        }

        // stage 2: infer
        let mut inv = PyDict::new();
        for (oracle, _) in oracle_map.iter() {
            let vals = list_get(&oracle_map, oracle, 0);
            let devs = list_get(&oracle_dev, oracle, 0);
            let max_v = py_max(&vals)?;
            let min_v = py_min(&vals)?;
            let max_r = py_max(&devs)?;
            let min_r = py_min(&devs)?;
            let mut seen: Vec<String> = vec![];
            for t in list_get(&oracle_map, oracle, 1) {
                let t = py_str(&t);
                if !seen.contains(&t) {
                    seen.push(t);
                }
            }
            if seen.len() >= 2 {
                inv.insert(oracle.clone(), Py::Tuple(vec![min_v, max_v]));
                inv.insert(add(oracle, &Py::s("-ratio"))?, Py::Tuple(vec![min_r, max_r]));
            }
        }

        pl(out, "==data map:")?;
        for (oracle, _) in oracle_map.iter() {
            pl(out, &py_str(oracle))?;
            pl(out, &repr(&Py::List(list_get(&oracle_map, oracle, 0))))?;
        }
        pl(out, "==invariant map: ")?;
        pprint2(out, &Py::Dict(inv.clone()))?;

        // stage 3: validation
        let mut fp_oracle: Vec<String> = vec![];
        let mut fp_ratio: Vec<String> = vec![];
        let fp_map = |a: &[String], b: &[String]| {
            let mut d = PyDict::new();
            d.insert_s("oracle", Py::List(a.iter().map(|s| Py::s(s.clone())).collect()));
            d.insert_s("oracle-ratio", Py::List(b.iter().map(|s| Py::s(s.clone())).collect()));
            Py::Dict(d)
        };
        let mut old_vals = PyDict::new();
        for (oracle, _) in inv.iter() {
            if !contains(oracle, &Py::s("-ratio"))? {
                let v = list_get(&oracle_map, oracle, 0);
                let last = v.last().cloned().ok_or_else(|| crate::error::index_error("list index out of range"))?;
                old_vals.insert(oracle.clone(), last);
            }
        }
        // txList[counter:]
        let n = txs.len() as i64;
        let mut start = if counter < 0 { counter + n } else { counter };
        start = start.clamp(0, n);
        let ratio_bounds = |inv: &PyDict, key: &Py| -> Result<(Py, Py)> {
            let r = inv.item(&add(key, &Py::s("-ratio"))?)?.clone();
            Ok((geti(&r, 0)?, geti(&r, 1)?))
        };
        for tx in &txs[start as usize..] {
            let tx = lower(tx)?;
            let sp = Py::from_json(&svc.read_splited_trace_tree(contract, &tx)?);
            if is_empty_tree(&sp)? {
                continue;
            }
            if py_len(&sp)? != 1 {
                return Err(exit("oracleControl: len(splitedTraceTree) != 1"));
            }
            if tx == lower(&exploit_tx)? {
                let tov = parse_trace_tree(out, svc, benchmark, &tx)?;
                for (key_original, pairs) in tov.iter() {
                    let ko = py_str(key_original);
                    let key = Py::s(replace_key(&ko).unwrap_or(&ko));
                    if inv.contains(&key) {
                        let (min_v, max_v) = unpack2(inv.item(&key)?)?;
                        for tvp in py_iter(pairs)? {
                            let value = checked_value(&tvp)?;
                            if py_lt(&value, &min_v)? || py_gt(&value, &max_v)? {
                                pl(out, "Successfully stops the exploit using oracle range")?;
                                if py_lt(&value, &min_v)? {
                                    pl(out, &format!("{} < {}", py_str(&value), py_str(&min_v)))?;
                                } else if py_gt(&value, &max_v)? {
                                    pl(out, &format!("{} > {}", py_str(&value), py_str(&max_v)))?;
                                }
                            } else {
                                pl(out, &format!("The oracle is under tolerance: {} <= {} <= {}", py_str(&min_v), py_str(&value), py_str(&max_v)))?;
                            }
                            let ratio = truediv(&sub(&value, old_vals.item(&key)?)?, &value)?;
                            old_vals.insert(key.clone(), value.clone());
                            let (r0, r1) = ratio_bounds(&inv, &key)?;
                            if py_lt(&ratio, &r0)? || py_gt(&ratio, &r1)? {
                                pl(out, "Successfully stops the exploit using oracle deviation")?;
                                if py_lt(&ratio, &r0)? {
                                    pl(out, &format!("{} < {}", py_str(&ratio), py_str(&r0)))?;
                                } else if py_gt(&ratio, &r1)? {
                                    pl(out, &format!("{} > {}", py_str(&ratio), py_str(&r1)))?;
                                }
                            }
                        }
                    } else {
                        pl(out, &format!("Warning: oracle {ko} is not in invariantMap"))?;
                        for tvp in py_iter(pairs)? {
                            let value = geti(&geti(&tvp, 1)?, 0)?;
                            pl(out, &format!("oracle value: {}", py_str(&value)))?;
                        }
                    }
                }
                pl(out, &format!("exploitTx:  {}", py_str(&exploit_tx)))?;
                out.write_all(b"FPMap: ")?;
                svc.print_fp_map(out, &Py::Dict(inv.clone()), &fp_map(&fp_oracle, &fp_ratio), benchmark)?;
                break;
            }

            let tov = parse_trace_tree(out, svc, benchmark, &tx)?;
            for (key_original, pairs) in tov.iter() {
                let ko = py_str(key_original);
                let key = Py::s(replace_key(&ko).unwrap_or(&ko));
                if !inv.contains(&key) {
                    continue;
                }
                let (min_v, max_v) = unpack2(inv.item(&key)?)?;
                for tvp in py_iter(pairs)? {
                    let value = checked_value(&tvp)?;
                    if (py_lt(&value, &min_v)? || py_gt(&value, &max_v)?) && !fp_oracle.contains(&tx) {
                        if py_lt(&value, &min_v)? {
                            pl(out, &format!("{} < {}", py_str(&value), py_str(&min_v)))?;
                        } else if py_gt(&value, &max_v)? {
                            pl(out, &format!("{} > {}", py_str(&value), py_str(&max_v)))?;
                        }
                        fp_oracle.push(tx.clone());
                    }
                    let ratio = truediv(&sub(&value, old_vals.item(&key)?)?, &value)?;
                    old_vals.insert(key.clone(), value.clone());
                    let (r0, r1) = ratio_bounds(&inv, &key)?;
                    if (py_lt(&ratio, &r0)? || py_gt(&ratio, &r1)?) && !fp_ratio.contains(&tx) {
                        if py_lt(&ratio, &r0)? {
                            pl(out, &format!("{} < {}", py_str(&ratio), py_str(&r0)))?;
                        } else if py_gt(&ratio, &r1)? {
                            pl(out, &format!("{} > {}", py_str(&ratio), py_str(&r1)))?;
                        }
                        fp_ratio.push(tx.clone());
                    }
                }
            }
        }
    }
    Ok(())
}
