//! Code shared by several `constraintPackage` modules.

use crate::error::{exit, Result};
use crate::pyobj::{contains_s, geti, gets, lower, py_eq, py_iter, py_len, py_str, repr, setitem, Py};
use crate::services::{proxy_lookup, Services};
use std::io::Write;

/// Python `print(text)`.
pub(crate) fn pl(out: &mut dyn Write, text: &str) -> Result<()> {
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")?;
    Ok(())
}

/// `if contract in proxyMap: contract = proxyMap[contract]`.
pub(crate) fn map_proxy(contract: Py) -> Py {
    match contract.as_str().and_then(proxy_lookup) {
        Some(i) => Py::s(i),
        None => contract,
    }
}

/// Read-only / non-read-only function names from `Contract2ABI(contract)`.
/// `with_pure`: Python checks `view or pure` (timeLockInfer checks `view` only
/// and has no non-read-only list).
pub(crate) fn abi_lists(svc: &dyn Services, contract: &Py, with_pure: bool) -> Result<(Py, Vec<Py>, Vec<Py>)> {
    let abi = Py::from_json(&svc.contract2_abi(&py_str(contract))?);
    let mut ro = vec![Py::s("fallback")];
    let mut nro = vec![];
    let is = |v: &Py, s: &str| py_eq(v, &Py::s(s));
    for f in py_iter(&abi)? {
        if with_pure {
            if is(&gets(&f, "type")?, "function") {
                let sm = gets(&f, "stateMutability")?;
                if is(&sm, "view") || is(&gets(&f, "stateMutability")?, "pure") {
                    ro.push(gets(&f, "name")?);
                }
            }
            if is(&gets(&f, "type")?, "function") {
                let sm = gets(&f, "stateMutability")?;
                if !is(&sm, "view") && !is(&gets(&f, "stateMutability")?, "pure") {
                    nro.push(gets(&f, "name")?);
                }
            }
        } else if is(&gets(&f, "type")?, "function") && is(&gets(&f, "stateMutability")?, "view") {
            ro.push(gets(&f, "name")?);
        }
    }
    Ok((abi, ro, nro))
}

/// `if funcCall["name"] == "fallback" and funcCall["Selector"] != "0x":
///      funcCall["name"] = analyzer.contract2funcSigMap(contract)[sel.lower()][0]`
pub(crate) fn resolve_fallback(svc: &dyn Services, contract: &Py, fc: &mut Py) -> Result<()> {
    if py_eq(&gets(fc, "name")?, &Py::s("fallback")) && !py_eq(&gets(fc, "Selector")?, &Py::s("0x")) {
        let m = Py::from_json(&svc.contract2_func_sig_map(&py_str(contract))?);
        let sel = Py::s(lower(&gets(fc, "Selector")?)?);
        let name = geti(&crate::pyobj::getitem(&m, &sel)?, 0)?;
        setitem(fc, Py::s("name"), name)?;
    }
    Ok(())
}

/// `if len(funcCallList) != 1: print(funcCallList); sys.exit(msg)`.
pub(crate) fn check_one_call(out: &mut dyn Write, func_call_list: &Py, msg: &str) -> Result<()> {
    if py_len(func_call_list)? != 1 {
        pl(out, &repr(func_call_list))?;
        return Err(exit(msg));
    }
    Ok(())
}

/// `"key" in obj` on a dict-like value.
pub(crate) fn has(obj: &Py, key: &str) -> Result<bool> { contains_s(obj, key) }
