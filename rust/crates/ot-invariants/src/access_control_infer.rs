//! Port of `constraintPackage/accessControlInfer.py`.

use crate::common::{abi_lists, check_one_call, has, map_proxy, pl, resolve_fallback};
use crate::error::{exit, Result};
use crate::pprint::pprint2;
use crate::pyobj::{add, contains, geti, gets, lower, py_cmp, py_eq, py_iter, py_str, sub, unpack2, CmpOp, Py, PyDict};
use crate::services::Services;
use serde_json::Value;
use std::io::Write;

struct Entry {
    name: String,
    origin_ne_sender: i64,
    sender: Vec<(String, i64)>,
    origin: Vec<(String, i64)>,
}

fn bump(v: &mut Vec<(String, i64)>, k: &str) {
    match v.iter_mut().find(|(x, _)| x == k) {
        Some((_, c)) => *c += 1,
        None => v.push((k.to_string(), 1)),
    }
}

/// Port of `constraintPackage/accessControlInfer.py::inferAccessControl`.
///
/// `accesslist_table`: `[[contract, [[tx, [[funcCall, ...]]], ...]], ...]`.
pub fn infer_access_control(out: &mut dyn Write, svc: &dyn Services, accesslist_table: &Value) -> Result<()> {
    let table = Py::from_json(accesslist_table);
    for row in py_iter(&table)? {
        let (contract, access_list) = unpack2(&row)?;
        let contract = map_proxy(contract);
        let (_abi, _ro, nro) = abi_lists(svc, &contract, true)?;
        let nro = Py::List(nro);

        // stage 1: training
        let mut acm: Vec<Entry> = vec![];
        for entry in py_iter(&access_list)? {
            let (tx, func_call_list) = unpack2(&entry)?;
            let details = Py::from_json(&svc.tx2_details(&py_str(&tx))?);
            let origin = lower(&gets(&details, "from")?)?;
            check_one_call(out, &func_call_list, "access control infer: not one function call in a transaction")?;
            for mut fc in py_iter(&geti(&func_call_list, 0)?)? {
                let sender = lower(&gets(&fc, "msg.sender")?)?;
                let mut name = Py::s("");
                if has(&fc, "type")? && py_eq(&gets(&fc, "type")?, &Py::s("staticcall")) {
                    continue;
                }
                if has(&fc, "name")? {
                    resolve_fallback(svc, &contract, &mut fc)?;
                    name = add(&name, &gets(&fc, "name")?)?;
                    if !contains(&nro, &gets(&fc, "name")?)? {
                        continue;
                    }
                }
                if py_eq(&name, &Py::s("")) {
                    let skip = has(&fc, "structLogsStart")?
                        && has(&fc, "structLogsEnd")?
                        && py_cmp(&sub(&gets(&fc, "structLogsEnd")?, &gets(&fc, "structLogsStart")?)?, &Py::i(20), CmpOp::Le)?
                        && has(&fc, "type")?
                        && py_eq(&gets(&fc, "type")?, &Py::s("delegatecall"));
                    if skip {
                        continue;
                    }
                    pl(out, &py_str(&tx))?;
                    return Err(exit("access control infer: name is empty"));
                }
                if has(&fc, "Selector")? {
                    name = add(&name, &gets(&fc, "Selector")?)?;
                }
                let name = py_str(&name);
                match acm.iter_mut().find(|e| e.name == name) {
                    None => acm.push(Entry {
                        name,
                        origin_ne_sender: (origin != sender) as i64,
                        sender: vec![(sender, 1)],
                        origin: vec![(origin.clone(), 1)],
                    }),
                    Some(e) => {
                        if origin != sender {
                            e.origin_ne_sender += 1;
                        }
                        bump(&mut e.sender, &sender);
                        bump(&mut e.origin, &origin);
                    }
                }
            }
        }

        // stage 2: infer
        let mut inv = PyDict::new();
        for e in &acm {
            let mut m = PyDict::new();
            m.insert_s("require(origin==sender)", Py::Bool(e.origin_ne_sender == 0));
            for (list, who, owner, manager) in [
                (&e.sender, "senders", "isSenderOwner", "isSenderManager"),
                (&e.origin, "origins", "isOriginOwner", "isOriginManager"),
            ] {
                if list.len() == 1 {
                    m.insert_s(owner, Py::s(list[0].0.clone()));
                }
                if list.len() >= 5 {
                    pl(out, &format!("func {} has more than 5 {}", e.name, who))?;
                } else if list.len() == 1 {
                    pl(out, &format!("func {} has only 1 {}", e.name, &who[..who.len() - 1]))?;
                } else {
                    m.insert_s(manager, Py::List(list.iter().map(|(k, _)| Py::s(k.clone())).collect()));
                }
            }
            inv.insert_s(&e.name, Py::Dict(m));
        }

        pl(out, "==invariant map: ")?;
        let invp = Py::Dict(inv.clone());
        pprint2(out, &invp)?;
        pl(out, "Interpretation of the above invariant map: ")?;
        for (func, m) in inv.iter() {
            pl(out, &format!("For the function {}:", py_str(func)))?;
            let Py::Dict(m) = m else { continue };
            for (key, v) in m.iter() {
                let k = py_str(key);
                if k == "isSenderManager" || k == "isOriginManager" {
                    pl(out, &format!("\tthe invariant {} has parameters {}", k, py_str(v)))?;
                } else {
                    pl(out, &format!("\tis the invariant {} satisfied? {}", k, py_str(v)))?;
                }
            }
        }
    }
    Ok(())
}
