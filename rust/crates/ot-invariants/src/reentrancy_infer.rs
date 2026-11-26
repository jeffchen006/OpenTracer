//! Port of `constraintPackage/reentrancyInfer.py`.

use crate::common::{check_one_call, has, pl, resolve_fallback};
use crate::error::Result;
use crate::pyobj::{add, contains, geti, gets, py_eq, py_gt, py_iter, py_lt, repr, unpack2, Py, PyDict};
use crate::services::Services;
use serde_json::Value;
use std::io::Write;

/// Port of `constraintPackage/reentrancyInfer.py::inferReentrancy`.
///
/// `accesslist_table`: `[[contract, [[tx, [[funcCall, ...]]], ...]], ...]`.
pub fn infer_reentrancy(
    out: &mut dyn Write,
    svc: &dyn Services,
    accesslist_table: &Value,
    enter_function: &[&str],
    exit_function: &[&str],
) -> Result<()> {
    let table = Py::from_json(accesslist_table);
    for row in py_iter(&table)? {
        let (contract, access_list) = unpack2(&row)?;
        // tokenMoveFunctions = list(set(enter + exit)): only used with `in`.
        let token_move = Py::List(enter_function.iter().chain(exit_function).map(|s| Py::s(*s)).collect());

        let mut last_tx = Py::i(0);
        let mut last_moves: Vec<(Py, Py, Py)> = vec![];
        let mut inv = PyDict::new();
        inv.insert_s("NonReentrantLocks", Py::Bool(!enter_function.is_empty() || !exit_function.is_empty()));

        for entry in py_iter(&access_list)? {
            let (tx, func_call_list) = unpack2(&entry)?;
            check_one_call(out, &func_call_list, "access control infer: not one function call in a transaction")?;
            for mut fc in py_iter(&geti(&func_call_list, 0)?)? {
                let mut name = Py::s("");
                if has(&fc, "name")? {
                    resolve_fallback(svc, &contract, &mut fc)?;
                    name = add(&name, &gets(&fc, "name")?)?;
                    if !contains(&token_move, &gets(&fc, "name")?)? {
                        continue;
                    }
                }
                let s = gets(&fc, "structLogsStart")?;
                let e = gets(&fc, "structLogsEnd")?;
                if contains(&token_move, &name)? {
                    if py_eq(&tx, &last_tx) {
                        for (os, oe, on) in &last_moves {
                            if (py_gt(&s, os)? && py_lt(&e, oe)?) || (py_gt(os, &s)? && py_lt(oe, &e)?) {
                                inv.insert_s("NonReentrantLocks", Py::Bool(false));
                            }
                            if py_eq(&s, os) && py_eq(&e, oe) && py_eq(&name, on) {
                                pl(out, "now is the time")?;
                            }
                        }
                        last_moves.push((s, e, name));
                    } else {
                        last_tx = tx.clone();
                        last_moves = vec![(s, e, name)];
                    }
                }
            }
        }

        pl(out, "==invariant list: ")?;
        pl(out, &repr(&Py::Dict(inv.clone())))?;
        pl(out, "Interpretation of the above invariant map: ")?;
        if inv.get_s("NonReentrantLocks").is_some_and(|v| py_eq(v, &Py::Bool(false))) {
            pl(out, "re-entrancy guard cannot be applied")?;
        } else {
            pl(out, "re-entrancy guard can be applied")?;
        }
    }
    Ok(())
}
