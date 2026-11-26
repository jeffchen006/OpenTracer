//! Port of `constraintPackage/timeLockInfer.py`.

use crate::common::{abi_lists, check_one_call, has, pl, resolve_fallback};
use crate::error::{exit, Result};
use crate::pprint::pprint2;
use crate::pyobj::{add, contains, geti, gets, lower, py_eq, py_iter, py_lt, py_str, sub, unpack2, Py, PyDict};
use crate::services::Services;
use serde_json::Value;
use std::io::Write;

/// Port of `constraintPackage/timeLockInfer.py::inferTimeLocks`.
///
/// `accesslist_table`: `[[contract, [[tx, [[funcCall, ...]]], ...]], ...]`.
pub fn infer_time_locks(
    out: &mut dyn Write,
    svc: &dyn Services,
    accesslist_table: &Value,
    enter_funcs: &[&str],
    exit_funcs: &[&str],
) -> Result<()> {
    let table = Py::from_json(accesslist_table);
    let enter = Py::List(enter_funcs.iter().map(|s| Py::s(*s)).collect());
    let exitf = Py::List(exit_funcs.iter().map(|s| Py::s(*s)).collect());
    for row in py_iter(&table)? {
        let (contract, access_list) = unpack2(&row)?;
        if exit_funcs.iter().any(|i| enter_funcs.contains(i)) {
            return Err(exit("timeLockInfer: enterFuncs and exitFuncs overlap"));
        }
        let (_abi, ro, _) = abi_lists(svc, &contract, false)?;
        let ro = Py::List(ro);

        // stage 1: training
        let mut tlm: Vec<(Py, Vec<Py>)> = vec![];
        let mut sender_block = (Py::i(0), Py::i(0));
        let mut origin_block = (Py::i(0), Py::i(0));
        let both = !enter_funcs.is_empty() && !exit_funcs.is_empty();
        let mut inv = PyDict::new();
        inv.insert_s("checkSameSenderBlock", Py::Bool(both));
        inv.insert_s("checkSameOriginBlock", Py::Bool(both));

        for entry in py_iter(&access_list)? {
            let (tx, func_call_list) = unpack2(&entry)?;
            let txs = py_str(&tx);
            let origin = Py::s(lower(&gets(&Py::from_json(&svc.tx2_details(&txs)?), "from")?)?);
            let block = Py::from_json(&svc.tx2_block(&txs)?);
            check_one_call(out, &func_call_list, "access control infer: not one function call in a transaction")?;
            for mut fc in py_iter(&geti(&func_call_list, 0)?)? {
                let sender = Py::s(lower(&gets(&fc, "msg.sender")?)?);
                let mut name = Py::s("");
                if has(&fc, "name")? {
                    resolve_fallback(svc, &contract, &mut fc)?;
                    name = add(&name, &gets(&fc, "name")?)?;
                    if contains(&ro, &gets(&fc, "name")?)? {
                        continue;
                    }
                }
                match tlm.iter_mut().find(|(n, _)| py_eq(n, &name)) {
                    Some((_, v)) => v.push(block.clone()),
                    None => tlm.push((name.clone(), vec![block.clone()])),
                }
                if contains(&enter, &name)? {
                    origin_block = (origin.clone(), block.clone());
                    sender_block = (sender.clone(), block.clone());
                }
                if contains(&exitf, &name)? {
                    if py_eq(&origin, &origin_block.0) && py_eq(&block, &origin_block.1) {
                        inv.insert_s("checkSameOriginBlock", Py::Bool(false));
                    }
                    if py_eq(&sender, &sender_block.0) && py_eq(&block, &origin_block.1) {
                        inv.insert_s("checkSameSenderBlock", Py::Bool(false));
                    }
                }
            }
        }

        // stage 2: infer
        for (func, blocks) in &tlm {
            if blocks.len() >= 2 {
                let mut shortest = Py::i(99999999999i64);
                for w in blocks.windows(2) {
                    let gap = sub(&w[1], &w[0])?;
                    if py_lt(&gap, &shortest)? {
                        shortest = gap;
                    }
                }
                if !py_eq(&shortest, &Py::i(0)) {
                    if inv.contains(func) {
                        return Err(exit("invariantMap[func] already exists"));
                    }
                    inv.insert(func.clone(), Py::Tuple(vec![shortest, blocks[blocks.len() - 1].clone()]));
                }
            }
        }

        pl(out, "==invariant map: ")?;
        pprint2(out, &Py::Dict(inv.clone()))?;
        pl(out, "Interpretation of the above invariant map: ")?;
        for (func, v) in inv.iter() {
            let f = py_str(func);
            if f == "checkSameOriginBlock" || f == "checkSameSenderBlock" {
                pl(out, &format!("is the invariant {} satisfied? {}", f, py_str(v)))?;
            } else {
                pl(
                    out,
                    &format!(
                        "For the function {}, the shortest block gap is {} and the last call block is {}",
                        f,
                        py_str(&geti(v, 0)?),
                        py_str(&geti(v, 1)?)
                    ),
                )?;
            }
        }
    }
    Ok(())
}
