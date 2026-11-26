//! Port of `constraintPackage/gasControlInfer.py`.

use crate::common::{abi_lists, check_one_call, has, map_proxy, pl, resolve_fallback};
use crate::error::Result;
use crate::pprint::pprint2;
use crate::pyobj::{add, contains, gets, py_iter, py_max, py_min, py_eq, py_str, sub, unpack2, Py, PyDict};
use crate::services::Services;
use ot_core::fork::has_access_lists;
use ot_core::Fork;
use serde_json::Value;
use std::io::Write;

const K1: &str = "require(gasStart <= constant)";
const K2: &str = "require(gasStart - gasEnd <= constant)";

/// Port of `constraintPackage/gasControlInfer.py::inferGasControl`.
///
/// `accesslist_table`: `[[contract, [[tx, [[funcCall, ...]]], ...]], ...]`.
/// Output is byte-identical to Python.
pub fn infer_gas_control(out: &mut dyn Write, svc: &dyn Services, accesslist_table: &Value) -> Result<()> {
    run(out, svc, accesslist_table, None)
}

/// Fork-aware variant of [`infer_gas_control`] (not in Python).
///
/// EIP-2929 (Berlin) changed the gas cost of state access, so gas bounds
/// trained on pre- and post-Berlin transactions are not comparable.
/// `fork = Some(f)`: every transaction runs under `f` (no note is possible).
/// `fork = None`: the fork of each training transaction (one that adds a
/// gas sample) comes from `svc.tx2_block(tx)` and the mainnet schedule.
/// The output is the Python output; when the training transactions of a
/// contract span the Berlin boundary (`ot_core::fork::has_access_lists`
/// differs), one extra note line follows the Python output of that contract.
pub fn infer_gas_control_at(
    out: &mut dyn Write,
    svc: &dyn Services,
    accesslist_table: &Value,
    fork: Option<Fork>,
) -> Result<()> {
    run(out, svc, accesslist_table, Some(fork))
}

fn tx_fork(svc: &dyn Services, tx: &Py) -> Result<Fork> {
    let b = svc.tx2_block(&py_str(tx))?;
    let block = b
        .as_u64()
        .or_else(|| b.as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()))
        .ok_or_else(|| crate::error::InvError::Service(format!("tx2_block({}): not a block number: {b}", py_str(tx))))?;
    Ok(ot_core::fork::MAINNET.fork_at(block, None))
}

/// `fork_mode`: `None` = Python behaviour; `Some(f)` = see [`infer_gas_control_at`].
fn run(out: &mut dyn Write, svc: &dyn Services, accesslist_table: &Value, fork_mode: Option<Option<Fork>>) -> Result<()> {
    let table = Py::from_json(accesslist_table);
    for row in py_iter(&table)? {
        let (contract, access_list) = unpack2(&row)?;
        let contract = map_proxy(contract);
        let (_abi, _ro, nro) = abi_lists(svc, &contract, true)?;
        let nro = Py::List(nro);

        // stage 1: training
        let mut gas_map: Vec<(String, Vec<Py>, Vec<Py>)> = vec![];
        let (mut pre_berlin, mut post_berlin) = (0usize, 0usize);
        for entry in py_iter(&access_list)? {
            let (tx, func_call_list) = unpack2(&entry)?;
            let mut counted = false;
            check_one_call(out, &func_call_list, "gas control infer: not one function call in a transaction")?;
            for mut fc in py_iter(&crate::pyobj::geti(&func_call_list, 0)?)? {
                let mut name = Py::s("");
                if has(&fc, "name")? {
                    resolve_fallback(svc, &contract, &mut fc)?;
                    name = add(&name, &gets(&fc, "name")?)?;
                    if !contains(&nro, &gets(&fc, "name")?)? {
                        continue;
                    }
                }
                if has(&fc, "Selector")? {
                    name = add(&name, &gets(&fc, "Selector")?)?;
                }
                if !has(&fc, "gas")? {
                    pl(out, "no gas")?;
                    pl(out, &py_str(&tx))?;
                    continue;
                }
                let gas_start = gets(&fc, "gas")?;
                if !has(&fc, "gasEnd")? {
                    pl(out, "no gasEnd")?;
                    pl(out, &py_str(&tx))?;
                    continue;
                }
                let gas_end = gets(&fc, "gasEnd")?;
                let name = py_str(&name);
                if let (Some(mode), false) = (fork_mode, counted) {
                    counted = true;
                    let f = match mode {
                        Some(f) => f,
                        None => tx_fork(svc, &tx)?,
                    };
                    if has_access_lists(f) {
                        post_berlin += 1;
                    } else {
                        pre_berlin += 1;
                    }
                }
                match gas_map.iter_mut().find(|(n, _, _)| *n == name) {
                    Some((_, s, e)) => {
                        s.push(gas_start);
                        e.push(gas_end);
                    }
                    None => gas_map.push((name, vec![gas_start], vec![gas_end])),
                }
            }
        }

        // stage 2: infer
        let mut inv = PyDict::new();
        for (func, starts, ends) in &gas_map {
            let mut m = PyDict::new();
            let max_v = py_max(starts)?;
            let min_v = py_min(starts)?;
            if starts.len() >= 2 && !py_eq(&max_v, &min_v) {
                m.insert_s(K1, max_v);
            }
            let result: Vec<Py> = starts.iter().zip(ends).map(|(a, b)| sub(a, b)).collect::<Result<_>>()?;
            let max_g = py_max(&result)?;
            let min_g = py_min(&result)?;
            if ends.len() >= 2 && !py_eq(&max_g, &min_g) {
                m.insert_s(K2, max_g);
            }
            inv.insert_s(func, Py::Dict(m));
        }

        pl(out, "==invariant map: ")?;
        let inv = Py::Dict(inv);
        pprint2(out, &inv)?;
        pl(out, "Interpretation of the above invariant map: ")?;
        if let Py::Dict(d) = &inv {
            for (func, m) in d.iter() {
                let Py::Dict(m) = m else { continue };
                if let Some(v) = m.get_s(K1) {
                    pl(out, &format!("\tfunction {} requires gasStart <= {}", py_str(func), py_str(v)))?;
                }
                if let Some(v) = m.get_s(K2) {
                    pl(out, &format!("\tfunction {} requires gasStart - gasEnd <= {}", py_str(func), py_str(v)))?;
                }
            }
        }
        if pre_berlin > 0 && post_berlin > 0 {
            pl(
                out,
                &format!(
                    "Note: training transactions span the Berlin fork (EIP-2929 gas costs): \
                     {pre_berlin} pre-Berlin, {post_berlin} post-Berlin; gas bounds mix both cost schedules"
                ),
            )?;
        }
    }
    Ok(())
}
