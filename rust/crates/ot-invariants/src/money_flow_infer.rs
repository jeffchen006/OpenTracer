//! Port of `constraintPackage/moneyFlowInfer.py`.
//!
//! The module-level tables `benchmark2token`, `benchmark2vault`,
//! `vaultContractBenchmarks` and `etherBenchmarks` are not used by
//! `inferMoneyFlows` and are not ported.

use crate::common::{abi_lists, has, pl};
use crate::error::{exit, exit_code, Result};
use crate::numpy;
use crate::pyobj::{
    add, contains, execution_table_from_json, geti, gets, int16, mul, py_abs, py_cmp, py_eq, py_iter, py_len, py_lt,
    py_max, py_min, py_str, repr, sub, truediv, unpack2, CmpOp, Py, PyDict,
};
use crate::services::Services;
use serde_json::Value;
use std::io::Write;

const BUGGY_TXS: [&str; 2] = [
    "0x30fd944ddd5a68a9ab05048a243b852daf5f707e0448696b172cea89e757f4e5",
    "0x7ae864faf81979eba3bffa7a2a72f4ded858694ced79c63d613020d064bc06f4",
];

fn is_msg_value_only(sources: &Py) -> Result<bool> {
    Ok(py_len(sources)? == 1 && matches!(geti(sources, 0)?, Py::Str(ref s) if s == "msg.value"))
}

fn list_of(d: &Py, k: &str) -> Vec<Py> {
    match d {
        Py::Dict(m) => match m.get_s(k) {
            Some(Py::List(v)) => v.clone(),
            _ => vec![],
        },
        _ => vec![],
    }
}

fn push_to(d: &mut PyDict, name: &Py, k: &str, v: Py) {
    if let Some(Py::Dict(m)) = d.get_mut(name) {
        if let Some(Py::List(l)) = m.get_mut(&Py::s(k)) {
            l.push(v);
        }
    }
}

/// Port of `constraintPackage/moneyFlowInfer.py::inferMoneyFlows`.
///
/// `execution_table`: `[[contract, [[tx, dataS], ...]], ...]` where `dataS`
/// is a `dataSource.to_dict()` value (arrays in `sources` are tuples).
pub fn infer_money_flows(
    out: &mut dyn Write,
    svc: &dyn Services,
    execution_table: &Value,
    original_contract: &str,
    transfer_token: &str,
) -> Result<()> {
    let table = execution_table_from_json(execution_table);
    for row in py_iter(&table)? {
        let (contract, execution_list) = unpack2(&row)?;
        abi_lists(svc, &contract, true)?;

        // stage 1: training
        let mut mfm = PyDict::new();
        let mut last_block_balance = vec![Py::i(0), Py::i(0)];
        let mut blocks: Vec<Py> = vec![];

        for entry in py_iter(&execution_list)? {
            let (tx, data_s) = unpack2(&entry)?;
            if BUGGY_TXS.iter().any(|b| py_eq(&tx, &Py::s(*b))) {
                continue;
            }
            let sources = gets(&data_s, "sources")?;
            let _children = gets(&data_s, "children")?;
            let md = gets(&data_s, "metaData")?;
            let target_func = gets(&md, "targetFunc")?;
            let target_func_type = gets(&md, "targetFuncType")?;
            let name = add(&add(&target_func, &Py::s("+"))?, &target_func_type)?;
            if !mfm.contains(&name) {
                let mut m = PyDict::new();
                m.insert_s("transferAmount", Py::List(vec![]));
                m.insert_s("transferPC", Py::List(vec![]));
                mfm.insert(name.clone(), Py::Dict(m));
            }

            let pc = if has(&md, "pc")? {
                gets(&md, "pc")?
            } else if is_msg_value_only(&sources)? {
                Py::i(-1)
            } else {
                return Err(exit("dataFlowInfer: pc is not in metaData"));
            };
            if pc.is_none() {
                return Err(exit("dataFlowInfer: pc is None"));
            }

            let mut amount = if has(&md, "value")? {
                gets(&md, "value")?
            } else if is_msg_value_only(&sources)? {
                let a = gets(&md, "msg.value")?;
                if let Py::Str(_) = a { Py::Int(int16(&a)?) } else { a }
            } else {
                pl(out, &py_str(&sources))?;
                return Err(exit("dataFlowInfer: transferAmount is not in metaData"));
            };
            if let Py::Str(_) = amount {
                amount = Py::Int(int16(&amount)?);
            }
            if amount.is_none() {
                pl(out, &py_str(&sources))?;
                return Err(exit("dataFlowInfer: transferAmount is None"));
            }

            push_to(&mut mfm, &name, "transferAmount", amount.clone());
            push_to(&mut mfm, &name, "transferPC", pc.clone());

            let ttb: Py;
            let block = Py::from_json(&svc.tx2_block(&py_str(&tx))?);
            let sstore_ok = has(&md, "sstore")? && {
                let ss = gets(&md, "sstore")?;
                py_len(&ss)? == 3 && {
                    let s0 = geti(&ss, 0)?;
                    matches!(s0, Py::Str(_)) && (py_eq(&s0, &Py::s("transferFrom")) || py_eq(&s0, &Py::s("transfer")))
                }
            };
            if sstore_ok {
                let ss = gets(&md, "sstore")?;
                let s0 = geti(&ss, 0)?;
                if py_eq(&s0, &Py::s("transferFrom")) {
                    let post = Py::Int(int16(&geti(&geti(&ss, 2)?, 1)?)?);
                    ttb = sub(&post, &amount)?;
                } else {
                    let post = Py::Int(int16(&geti(&geti(&ss, 1)?, 1)?)?);
                    ttb = add(&post, &amount)?;
                }
                last_block_balance = vec![block.clone(), ttb.clone()];
            } else {
                if !contains(&Py::List(blocks.clone()), &block)? {
                    blocks.push(block.clone());
                    blocks.push(sub(&block, &Py::i(1))?);
                }
                if py_eq(&last_block_balance[0], &sub(&block, &Py::i(1))?) {
                    ttb = last_block_balance[1].clone();
                } else {
                    if !py_eq(&last_block_balance[0], &Py::i(0)) {
                        let b = add(&last_block_balance[0], &Py::i(1))?;
                        let temp = Py::from_json(&svc.token_balance_of(out, transfer_token, original_contract, &b.to_json())?);
                        if !py_eq(&temp, &last_block_balance[1]) {
                            pl(
                                out,
                                &format!(
                                    "dataFlowInfer: error: temp={} != lastBlockBalance[1]={}",
                                    py_str(&temp),
                                    py_str(&last_block_balance[1])
                                ),
                            )?;
                            return Err(exit_code(0));
                        }
                    }
                    let b = sub(&block, &Py::i(1))?;
                    ttb = Py::from_json(&svc.token_balance_of(out, transfer_token, original_contract, &b.to_json())?);
                    last_block_balance = vec![b, ttb.clone()];
                }
            }

            let tft = &target_func_type;
            if py_eq(tft, &Py::s("withdraw")) || py_eq(tft, &Py::s("invest")) {
                last_block_balance[1] = sub(&last_block_balance[1], &amount)?;
                if py_lt(&last_block_balance[1], &Py::i(0))? {
                    return Err(exit("dataFlowInfer: lastBlockBalance[1] < 0"));
                }
            } else if py_eq(tft, &Py::s("deposit")) {
                last_block_balance[1] = add(&last_block_balance[1], &amount)?;
            } else {
                return Err(exit("dataFlowInfer: targetFuncType is not withdraw or invest or deposit"));
            }

            let has_ttb = matches!(mfm.get(&name), Some(Py::Dict(m)) if m.contains_s("transferTokenBalance"));
            if has_ttb {
                push_to(&mut mfm, &name, "transferTokenBalance", ttb);
            }
        }

        const EXCLUDED: [&str; 4] = ["unlock+withdraw", "borrowTokenFromDeposit+deposit", "deposit+deposit", "redeemUnderlying+withdraw"];
        for (name, m) in mfm.iter() {
            if contains_key(m, "transferPC") && list_of(m, "transferPC").len() >= 2 {
                let pcs = list_of(m, "transferPC");
                let max_pc = py_max(&pcs)?;
                let min_pc = py_min(&pcs)?;
                if !py_eq(&max_pc, &min_pc) && !EXCLUDED.iter().any(|e| py_eq(name, &Py::s(*e))) {
                    pl(out, &format!("name = {}, maxPC = {}, minPC = {}", py_str(name), py_str(&max_pc), py_str(&min_pc)))?;
                }
            }
        }

        // stage 2: infer
        let mut inv = PyDict::new();
        for (func, m) in mfm.iter() {
            let amounts = list_of(m, "transferAmount");
            let max_v = py_max(&amounts)?;
            let min_v = py_min(&amounts)?;
            if amounts.len() >= 2 && !py_eq(&max_v, &min_v) {
                let mut d = PyDict::new();
                d.insert_s("transferAmount", Py::Tuple(vec![min_v, max_v]));
                inv.insert(func.clone(), Py::Dict(d));
            }
        }

        for (func, m) in mfm.iter() {
            // never true in Python either: "transferTokenBalance" is never created
            if contains_key(m, "transferAmount") && contains_key(m, "transferTokenBalance") {
                let mut ratios: Vec<Py> = vec![];
                for (x, y) in list_of(m, "transferAmount").iter().zip(list_of(m, "transferTokenBalance").iter()) {
                    if py_eq(y, &Py::i(0)) || py_eq(x, &Py::i(0)) {
                        continue;
                    }
                    ratios.push(truediv(x, y)?);
                }
                // np.array(ratios) of Python floats
                let data: Vec<f64> = ratios.iter().map(|r| if let Py::Float(f) = r { *f } else { f64::NAN }).collect();
                let mean = Py::Float(numpy::mean(&data));
                let std = Py::Float(numpy::std(&data));
                let three_std = mul(&Py::i(3), &std)?;
                let mut kept = vec![];
                for x in ratios {
                    if py_cmp(&py_abs(&sub(&x, &mean)?)?, &three_std, CmpOp::Le)? {
                        kept.push(x);
                    }
                }
                let max_v = py_max(&kept)?;
                let min_v = py_min(&kept)?;
                if kept.len() >= 2 && !py_eq(&max_v, &min_v) {
                    match inv.get_mut(func) {
                        Some(Py::Dict(d)) => d.insert_s("transferRatio", Py::Tuple(vec![min_v, max_v])),
                        _ => return Err(crate::error::key_error(repr(func))),
                    }
                }
            }
        }

        pl(out, "==invariant map: ")?;
        pl(out, &repr(&Py::Dict(inv.clone())))?;
        pl(out, "Interpretation of the above invariant map: ")?;
        pl(out, "For the invariant moneyFlow:")?;
        for (func, v) in inv.iter() {
            let ta = gets(v, "transferAmount")?;
            pl(out, &format!("\tIt can be applied to function {}:", py_str(func)))?;
            pl(out, &format!("\t with lowerbound of transferAmount = {}", py_str(&geti(&ta, 0)?)))?;
            pl(out, &format!("\t with upperbound of transferAmount = {}", py_str(&geti(&ta, 1)?)))?;
        }
    }
    Ok(())
}

fn contains_key(d: &Py, k: &str) -> bool { matches!(d, Py::Dict(m) if m.contains_s(k)) }
