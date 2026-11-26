//! Port of `constraintPackage/specialStorage.py`.

use crate::common::{abi_lists, check_one_call, has, map_proxy, pl};
use crate::error::{attribute_error, exit, Result};
use crate::pyobj::{geti, gets, int16, py_iter, py_len, py_max, py_min, repr, unpack, unpack2, Py, PyDict};
use crate::services::Services;
use serde_json::Value;
use std::io::Write;

/// Port of `constraintPackage/specialStorage.py::removePaddingZeros`
/// (same as `dataFlowInfer.py::removePaddingZeros`).
pub fn remove_padding_zeros(value: &str) -> String {
    if value == "0x0000000000000000000000000000000000000000000000000000000000000000" {
        return "0x0".into();
    }
    let t = value.strip_prefix("0x").unwrap_or(value);
    format!("0x{}", t.trim_start_matches('0'))
}

/// `removePaddingZeros` on a Python value (non-`str` raises `AttributeError`).
pub(crate) fn remove_padding_zeros_py(v: &Py) -> Result<Py> {
    match v {
        Py::Str(s) => Ok(Py::s(remove_padding_zeros(s))),
        o => Err(attribute_error(format!("'{}' object has no attribute 'startswith'", o.type_name()))),
    }
}

/// `(contract, {slot: tag})` table of `contractSlot2Type`.
const SLOT_TAGS: &[(&str, &[(&str, &str)])] = &[
    ("0x5e181bdde2fa8af7265cb3124735e9a13779c021", &[("0xb", "totalBorrow"), ("0xc", "totalReserve"), ("0xd", "totalSupply")]),
    ("0x4c2a8a820940003cfe4a16294b239c8c55f29695", &[("0xb", "totalBorrow"), ("0xc", "totalReserve"), ("0xd", "totalSupply")]),
    ("0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f", &[("0xb", "totalBorrow"), ("0xc", "totalReserve"), ("0xd", "totalSupply")]),
    (
        "0x85ca13d8496b2d22d6518faeb524911e096dd7e0",
        &[("0x1b", "totalSupply"), ("0x15", "totalBorrow"), ("0xc", "variable"), ("0xb", "variable"), ("0x8", "variable")],
    ),
    ("0x6046c3ab74e6ce761d218b9117d5c63200f4b406", &[("0x4", "totalBorrow"), ("0x5", "totalReserve")]),
    (
        "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754",
        &[("0xa", "variable"), ("0xd", "totalSupply"), ("0xb", "totalBorrow"), ("0xc", "totalReserve"), ("0x13", "variable")],
    ),
    ("0xd06527d5e56a3495252a528c4987003b712860ee", &[("0xb", "totalBorrow"), ("0xc", "totalReserve"), ("0xd", "totalSupply")]),
    ("0xec260f5a7a729bb3d0c42d292de159b4cb1844a3", &[("0x70", "totalReserve")]),
    (
        "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9",
        &[
            ("0xc", "variable"),
            ("0x5", "variable"),
            ("0xb", "variable"),
            ("0xd", "totalBorrow"),
            ("0xe", "totalReserve"),
            ("0xf", "variable"),
            ("0x10", "variable"),
            ("0x11", "totalSupply"),
        ],
    ),
    (
        "0x5417da20ac8157dd5c07230cfc2b226fdcfc5663",
        &[("0x3", "totalSupply"), ("0xc", "totalReserve"), ("0xb", "totalBorrow"), ("0xf", "variable"), ("0xd", "variable")],
    ),
    (
        "0xd77e28a1b9a9cfe1fc2eee70e391c05d25853cbf",
        &[
            ("0x5", "variable"),
            ("0xb", "variable"),
            ("0xd", "totalBorrow"),
            ("0xe", "totalReserve"),
            ("0xf", "variable"),
            ("0x10", "variable"),
            ("0x11", "totalSupply"),
        ],
    ),
    ("0x9b3be0cc5dd26fd0254088d03d8206792715588b", &[("0x35", "totalSupply")]),
    // 0x97 basedToken: Python sets `type = "address"`, not `tag`.
    ("0xddd7df28b1fb668b77860b473af819b03db61101", &[("0x9e", "variable"), ("0x67", "totalSupply"), ("0xa3", "variable")]),
    (
        "0x5f890841f657d90e081babdb532a05996af79fe6",
        &[("0x4", "variable"), ("0xc", "variable"), ("0x9", "variable"), ("0x11", "totalSupply")],
    ),
    // 0x3 and 0x1: Python sets `type`, not `tag`.
    (
        "0x2bbd66fc4898242bdbd2583bbe1d76e8b8f71445",
        &[("0x8", "totalSupply"), ("0x10", "variable"), ("0xd", "variable"), ("0xf", "variable")],
    ),
    ("0x9c211bfa6dc329c5e757a223fb72f5481d676dc1", &[("0x7", "variable"), ("0x8", "variable"), ("0x4", "variable")]),
    // 0x5 reserveRatio: Python sets `type`, not `tag`.
    ("0x5ade7ae8660293f2ebfcefaba91d141d72d221e8", &[("0x2", "totalSupply"), ("0x4", "totalReserve")]),
    ("0x5bd628141c62a901e0a83e630ce5fafa95bbdee4", &[("0x7", "variable"), ("0x2", "totalSupply"), ("0xa", "variable")]),
    ("0x7fcb7dac61ee35b3d4a51117a7c58d53f0a8a670", &[("0xd", "totalSupply"), ("0xc", "totalReserve"), ("0xb", "totalBorrow")]),
];

/// Port of `constraintPackage/specialStorage.py::contractSlot2Type`.
///
/// Returns `None` for unknown slots. `len(slot)` raises `TypeError` for a
/// value without length, like Python.
pub fn contract_slot2_type(contract: &Py, slot: &Py) -> Result<Option<&'static str>> {
    if py_len(slot)? > 7 {
        return Ok(None);
    }
    let (Some(c), Some(s)) = (contract.as_str(), slot.as_str()) else { return Ok(None) };
    Ok(SLOT_TAGS
        .iter()
        .find(|(addr, _)| *addr == c)
        .and_then(|(_, tags)| tags.iter().find(|(sl, _)| *sl == s))
        .map(|(_, t)| *t))
}

/// Port of `constraintPackage/specialStorage.py::inferSpecialStorage`.
///
/// `accesslist_table`: `[[contract, [[tx, [[funcCall, ...]]], ...]], ...]`.
pub fn infer_special_storage(out: &mut dyn Write, svc: &dyn Services, accesslist_table: &Value) -> Result<()> {
    let table = Py::from_json(accesslist_table);
    for row in py_iter(&table)? {
        let (contract, access_list) = unpack2(&row)?;
        let contract = map_proxy(contract);
        abi_lists(svc, &contract, true)?;

        // stage 1: training  {slot: (tag, [values])}
        let mut ssm: Vec<(Py, &'static str, Vec<Py>)> = vec![];
        for entry in py_iter(&access_list)? {
            let (_tx, func_call_list) = unpack2(&entry)?;
            check_one_call(out, &func_call_list, "money flow infer2: not one function call in a transaction")?;
            for fc in py_iter(&geti(&func_call_list, 0)?)? {
                let contract = gets(&fc, "addr")?;
                let proxy = if has(&fc, "proxy")? { gets(&fc, "proxy")? } else { Py::None };
                if !has(&fc, "sstore")? {
                    continue;
                }
                for item in py_iter(&gets(&fc, "sstore")?)? {
                    let v = unpack(&item, 3)?;
                    let slot = v[0].clone();
                    let mut value = v[1].clone();
                    if let Py::Str(_) = value {
                        value = Py::Int(int16(&value)?);
                    }
                    let tag1 = contract_slot2_type(&contract, &slot)?;
                    let tag2 = contract_slot2_type(&proxy, &slot)?;
                    let tag = if tag1 == Some("totalSupply") || tag2 == Some("totalSupply") {
                        Some("totalSupply")
                    } else if tag1 == Some("totalBorrow") || tag2 == Some("totalBorrow") {
                        Some("totalBorrow")
                    } else {
                        None
                    };
                    if let Some(tag) = tag {
                        match ssm.iter_mut().find(|(s, _, _)| crate::pyobj::py_eq(s, &slot)) {
                            None => ssm.push((slot, tag, vec![value])),
                            Some((_, _, vals)) => vals.push(value),
                        }
                    }
                }
            }
        }

        // stage 2: infer
        let mut inv = PyDict::new();
        for (_slot, tag, values) in &ssm {
            if !inv.contains_s(tag) {
                inv.insert_s(tag, Py::Tuple(vec![py_min(values)?, py_max(values)?]));
            } else {
                return Err(exit("special storage: multiple slots for the same tag"));
            }
        }
        pl(out, "==invariant map: ")?;
        pl(out, &repr(&Py::Dict(inv)))?;
    }
    Ok(())
}
