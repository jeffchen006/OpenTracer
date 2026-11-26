//! Port of `constraintPackage/dataFlowInfer.py`.

use crate::common::{abi_lists, has, map_proxy, pl};
use crate::error::{exit, Result};
use crate::pprint::pprint2;
use crate::pyobj::{
    add, contains, contains_s, execution_list_from_json, execution_table_from_json, geti, getitem, gets, int16, py_eq,
    py_iter, py_len, py_max, py_min, py_str, unpack2, Py, PyDict,
};
use crate::services::Services;
use crate::special_storage::remove_padding_zeros_py;
use serde_json::Value;
use std::io::Write;

fn is_s(v: &Py, s: &str) -> bool { matches!(v, Py::Str(x) if x == s) }
fn is_i(v: &Py, i: i64) -> bool { py_eq(v, &Py::i(i)) }

/// Port of `constraintPackage/dataFlowInfer.py::precheck`.
///
/// `execution_list`: `[[tx, dataS], ...]`.
pub fn precheck(out: &mut dyn Write, execution_list: &Value) -> Result<()> {
    let list = execution_list_from_json(execution_list);
    let mut func_list = PyDict::new();
    for entry in py_iter(&list)? {
        let (_tx, data_s) = unpack2(&entry)?;
        let sources = gets(&data_s, "sources")?;
        let children = gets(&data_s, "children")?;
        let md = gets(&data_s, "metaData")?;
        if !py_iter(&children)?.iter().all(Py::is_none) {
            pl(out, &py_str(&children))?;
            return Err(exit("dataFlowInfer: children is not None"));
        }
        for source in py_iter(&sources)? {
            match &source {
                Py::Dict(_) => {
                    let inputs = gets(&source, "inputs")?;
                    for ii in 0..py_len(&inputs)? {
                        let x = geti(&inputs, ii as i64)?;
                        if py_eq(&x, &gets(&md, "msg.sender")?) || py_eq(&x, &gets(&md, "tx.origin")?) {
                            return Err(exit(
                                "dataFlowInfer: msg.sender or tx.origin is used as input, but this work should be done in Tracker",
                            ));
                        }
                    }
                    let key = add(&add(&add(&gets(&source, "addr")?, &Py::s("."))?, &gets(&source, "name")?)?, &Py::s(py_str(&inputs)))?;
                    func_list.insert(key, md.clone());
                }
                Py::Tuple(_) => {}
                Py::Str(s) => {
                    if s != "msg.value" {
                        pl(out, "source is str")?;
                        pl(out, s)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Port of `constraintPackage/dataFlowInfer.py::funcMsgDataRange2Type`.
///
/// `decoder().type2length` comes from `svc` (it does not exist in the Python
/// `decoder`, so Python raises `AttributeError` for any non-empty `types`).
pub fn func_msg_data_range2_type(svc: &dyn Services, msg_data_start: &Py, msg_data_end: &Py, types: &[Py]) -> Result<Py> {
    let mut types: Vec<Py> = types.to_vec();
    let strs = |v: &[Py], want: &[&str]| v.len() == want.len() && v.iter().zip(want).all(|(a, b)| py_eq(a, &Py::s(*b)));
    if strs(&types, &["address", "address", "uint256[]", "uint256"]) {
        let mut t = vec![Py::s("address"), Py::s("address")];
        t.extend((0..10).map(|_| Py::s("uint256")));
        types = t;
    }
    if strs(&types, &["uint256[2]", "uint256"]) {
        types = vec![Py::s("uint256"); 3];
    }
    let mut index = Py::i(4);
    for ty in &types {
        let start = index.clone();
        let length = Py::from_json(&svc.type2_length(&py_str(ty))?);
        let end = add(&index, &length)?;
        if py_eq(&start, msg_data_start) && py_eq(&end, msg_data_end) {
            return Ok(ty.clone());
        }
        index = end;
    }
    Err(exit("dataFlowInfer: funcMsgDataRange2Type:  error Cannot find type"))
}

/// Port of `constraintPackage/dataFlowInfer.py::ABIName2Types`.
pub fn abi_name2_types(abi: &Py, name: &Py) -> Result<Vec<Py>> {
    for f in py_iter(abi)? {
        if contains_s(&f, "type")? && is_s(&gets(&f, "type")?, "function") && py_eq(&gets(&f, "name")?, name) {
            let mut inputs = vec![];
            for input in py_iter(&gets(&f, "inputs")?)? {
                inputs.push(gets(&input, "type")?);
            }
            return Ok(inputs);
        }
    }
    Err(exit("dataFlowInfer: ABIName2Types:  error Cannot find types"))
}

/// Port of `constraintPackage/dataFlowInfer.py::removePaddingZeros`.
pub fn remove_padding_zeros(value: &str) -> String { crate::special_storage::remove_padding_zeros(value) }

const UINT256: &str = "uint256";
const DEBUG: &str = "unknown(toDebug)";

/// Type of an SLOAD slot (the `source[1] == "SLOAD"` branch).
fn sload_type(out: &mut dyn Write, addr: &Py, slot: &str) -> Result<Option<&'static str>> {
    let mut ty: Option<&'static str> = None;
    let long = slot.chars().count() > 7;
    if long {
        ty = Some(DEBUG);
    }
    let a = addr.as_str().unwrap_or("");
    let s = slot;
    let one_of = |l: &[&str]| l.contains(&s);
    if a == "0x85ca13d8496b2d22d6518faeb524911e096dd7e0" {
        if one_of(&["0x1b", "0x15", "0xc", "0xb"]) {
            ty = Some(UINT256);
        } else if s == "0x8" {
            ty = Some("address");
        } else if one_of(&[
            "0x7401a89df8a9dd78c2fa76725dfb51036ea142fc2baf6d8388f41af046c1690",
            "0x312c53086145320a8a8445bc3e3bf2208a6063363d3fdc561900226a66f81fe",
        ]) {
            ty = None;
        }
    }
    if a == "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754" {
        if one_of(&[
            "0x175ae2e7110df3644daf25235f8a30489611f42116e1143164cddbda86763564",
            "0x39f7066fe7087b8b36bddb5699da6241ebfe90c61eaa733be5bd394055ccc95b",
            "0xe1fd333728a368ab7d362d86ee1061afb1e3c9360949dd90f4b3ed0c255118c",
            "0xe1fd333728a368ab7d362d86ee1061afb1e3c9360949dd90f4b3ed0c255118b",
        ]) || long
        {
            ty = Some(DEBUG);
        } else if one_of(&["0xa", "0xd", "0xb", "0xc", "0x13"]) {
            ty = Some(UINT256);
        }
    }
    if a == "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9" {
        if s == "0x4132299f61b68b6f8d596dda582c1f57aa3301267d410645b4107420e0303db9" {
            ty = Some(DEBUG);
        } else if one_of(&["0xc", "0x5", "0xb", "0xd", "0xe", "0xf", "0x10", "0x11"]) {
            ty = Some(UINT256);
        } else if one_of(&[
            "0x80dbc5d3f0e0389e0b8d69a7ab375b8d56c6b51af32790997a9c525d16f73bd",
            "0x80dbc5d3f0e0389e0b8d69a7ab375b8d56c6b51af32790997a9c525d16f73bc",
            "0x708aa9625783bc519922701c9fd51c68eeb57a08c2ad164a6a993406a3c54626",
            "0x505c80be4ea04e60e068fc17a4e2aacedd0ffa2eb884b1c1431b48867bb183a",
            "0x505c80be4ea04e60e068fc17a4e2aacedd0ffa2eb884b1c1431b48867bb1839",
            "0x1054ddf7a1ff0d6eb7ee6aad404213ec0509ebfd3d990dfa4d41b6723803d685",
            "0xdd0766d0e33e8644542c47e62d93499b074e63cfa4634ec10d3fb82a96f056b4",
            "0x8802a1109073a266a8a3cd91ebf1aa11ceb66d9ab8c74b0ad946a721b5c02d9b",
            "0x38aba75aa7a13f06d8666d042c65a635740f79e93ad07243e589a1225acdf6ca",
            "0x6ea343eccd71e6ae52094a60d4899e7bc51622b406ce4164793d2e1ad41813ef",
            "0x1e46977cbe524007d4f220c1ce9c859c506baeaa284a8e32ad9e5dbef3c41c52",
            "0xed12667540ee44b7cc102a0adfdc1a572f7bfa68436b9e452ea27f486c8938d6",
            "0xd4b7454a8a0b0d07774c286444802a162d27215c0f5c7444587940d0bb950e9a",
            "0x6b8a6e3ac99e15bca83fdb55f69da00b77c28635275c5d79092fc38b13ae9483",
            "0xfd2fccc3e4a07610a93e73b96db95104e3c504cc2def28a03bca173551b809fc",
        ]) {
            ty = Some(DEBUG);
        } else {
            pl(out, &format!("logs:  {s}"))?;
            ty = Some(DEBUG);
        }
    }
    if a == "0x5417da20ac8157dd5c07230cfc2b226fdcfc5663" {
        if s == "0x3" {
            ty = Some("uint8");
        } else if one_of(&["0xc", "0xb", "0xf", "0xd"]) {
            ty = Some(UINT256);
        } else if one_of(&[
            "0x5fae251ae169e8e40026ce4ce85a026bc3adcccdc8459be361195e4cd9240780",
            "0xf53d7d0eac8d4a28c5e36c803b226f3ef35ce8inferMoneyFlowsff0302108a97c0d862a51c6fa4",
        ]) {
            ty = Some(DEBUG);
        }
    }
    if a == "0xd77e28a1b9a9cfe1fc2eee70e391c05d25853cbf" && one_of(&["0x5", "0xb", "0xd", "0xe", "0xf", "0x10", "0x11"]) {
        ty = Some(UINT256);
    }
    if a == "0x9b3be0cc5dd26fd0254088d03d8206792715588b"
        && one_of(&[
            "0x469a3bad2fab7b936c45eecd1f5da52af89cead3e2ed7f732b6f3fc92ed32308",
            "0x39122c9adfb653455d0c05043bd52fcfbc2be864e832efd3abc72ce5a3d7ed5a",
            "0x35",
        ])
    {
        ty = Some(UINT256);
    }
    if a == "0xddd7df28b1fb668b77860b473af819b03db61101" {
        if one_of(&["0x9e", "0x67", "0xa3"]) {
            ty = Some(UINT256);
        } else if s == "0x97" {
            ty = Some("address");
        }
    }
    if a == "0x5f890841f657d90e081babdb532a05996af79fe6"
        && one_of(&[
            "0xc2575a0e9e593c00f959f8c92f12db2869c3395a3b0502d05e2516446f71f85c",
            "0xc2575a0e9e593c00f959f8c92f12db2869c3395a3b0502d05e2516446f71f85b",
            "0x4",
            "0xc",
            "0x9",
            "0x11",
        ])
    {
        ty = Some(UINT256);
    }
    if a == "0x2bbd66fc4898242bdbd2583bbe1d76e8b8f71445" {
        if one_of(&["0x8", "0x10", "0xd", "0xf"]) {
            ty = Some(UINT256);
        } else if s == "0x3" {
            ty = Some("uint");
        } else if s == "0x1" {
            ty = Some("address");
        }
    }
    if a == "0x9c211bfa6dc329c5e757a223fb72f5481d676dc1" && one_of(&["0x7", "0x8", "0x4"]) {
        ty = Some(UINT256);
    }
    if a == "0xacd43e627e64355f1861cec6d3a6688b31a6f952" {
        if one_of(&["0x2", "0x6"]) {
            ty = Some(UINT256);
        } else if s == "0x5" {
            ty = Some("address");
        }
    }
    // Python compares with this mixed-case literal (never equal to a lower-case address).
    if a == "0x5ade7aE8660293F2ebfcEfaba91d141d72d221e8" {
        if one_of(&["0x2", "0x4"]) {
            ty = Some(UINT256);
        } else if s == "0x5" {
            ty = Some("uint32");
        }
    }
    if a == "0x5bd628141c62a901e0a83e630ce5fafa95bbdee4" {
        if one_of(&["0x7", "0x2", "0xa"]) {
            ty = Some(UINT256);
        } else if one_of(&[
            "0x27f1d00d974319457b7f4b014e8dc0e0ed663e9946393800361dc41f57c046e",
            "0x53dc03a44b06740ad6d18337cb5d144c601fc34ffaee097aeec293d4555bf62c",
            "0x27f1d00d974319457b7f4b014e8dc0e0ed663e9946393800361dc41f57c046d",
            "0x3f1c90dbdf914a4ad25fb9c9814e0f51ef0c2551722cbb7728bbfc25dffa708b",
            "0xd61d9f947a2224b51d54f059447c0eb936e880551a0d14029555a4f5e4c6d441",
            "0xbfcc2b9326d560154a295d5f7823ad4bf4002413ac800ade371399e47660f618",
            "0x8b63a218d1b565bd827fd00bd44f9414f2fa51ac57b11d2e006e7dff13d7e5fc",
            "0x6b91aa999d2dc454b5f5cb0d0d0450562d0b059b8091712274352607fb6ba57d",
            "0xf696318862e84cd7fd086a2f4e6aa03ad7846b2556de0b02ff94394799f2312b",
        ]) || s.chars().count() >= 7
        {
            ty = Some(DEBUG);
        }
    }
    // Mixed-case literal in Python, too.
    if a == "0x7Fcb7DAC61eE35b3D4a51117A7c58D53f0a8a670" && one_of(&["0xd", "0xc", "0xb"]) {
        ty = Some(UINT256);
    }
    if a == "0x951d51baefb72319d9fbe941e1615938d89abfe2" {
        if one_of(&["0x16", "0x10"]) {
            ty = Some("int32");
        } else if s == "0xf" {
            ty = Some(UINT256);
        }
    }
    Ok(ty)
}

/// Type of a mapping read (the `source[1] == "Mapping"` branch), `source`
/// already padded to 7 elements when it had 6.
fn mapping_type(source: &Py) -> Result<Option<&'static str>> {
    let g = |i: i64| geti(source, i);
    let a = g(0)?;
    let a = a.as_str().unwrap_or("");
    let slot = |hex_tail: &str| -> Result<bool> { Ok(is_s(&g(2)?, &format!("{:0>64}", hex_tail))) };
    let k = |s: &str| -> Result<bool> { Ok(is_s(&g(3)?, s)) };
    let off = |i: i64| -> Result<bool> { Ok(is_i(&g(4)?, i)) };
    let mut ty = None;
    if a == "0x85ca13d8496b2d22d6518faeb524911e096dd7e0" && slot("19")? && k("CALLER")? && off(0)? {
        ty = Some(UINT256);
    }
    if a == "0x3c710b981f5ef28da1807ce7ed3f2a28580e0754" && slot("10")? {
        if (k("CALLER")? && off(0)?) || (k("CALLER")? && off(1)?) {
            ty = Some(UINT256);
        }
    }
    if a == "0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9" && slot("14")? && k("CALLER")? && (off(0)? || off(1)?) {
        ty = Some(UINT256);
    }
    if a == "0x5417da20ac8157dd5c07230cfc2b226fdcfc5663" && slot("11")? {
        if k("msg.data[4:36]")? && off(0)? {
            ty = Some(UINT256);
        }
        if k("msg.data[4:36]")? && off(1)? {
            ty = Some(UINT256);
        }
    }
    if a == "0x5bd628141c62a901e0a83e630ce5fafa95bbdee4" {
        if slot("09")? {
            if (k("msg.data[4:36]")? && off(0)?) || (k("msg.data[4:36]")? && off(1)?) {
                ty = Some("uint");
            } else if (k("msg.data[68:100]")? && off(0)?) || (k("msg.data[68:100]")? && off(1)?) {
                ty = Some(UINT256);
            } else if k("0000000000000000000000001f9840a85d5af5bf1d1762f925bdaddc4201f984")? && (off(0)? || off(1)?) {
                ty = Some(UINT256);
            }
        } else if slot("0b")? && k("msg.data[4:36]")? && off(0)? {
            ty = Some(UINT256);
        }
    }
    if a == "0xacd43e627e64355f1861cec6d3a6688b31a6f952" && slot("0")? && k("CALLER")? && off(0)? {
        ty = Some("uint");
    }
    Ok(ty)
}

fn opt(t: Option<&'static str>) -> Py { t.map(Py::s).unwrap_or(Py::None) }

fn hex_or_value(v: Py) -> Result<Py> { if let Py::Str(_) = v { Ok(Py::Int(int16(&v)?)) } else { Ok(v) } }

/// Port of `constraintPackage/dataFlowInfer.py::readValuePCTypeFromSource`.
///
/// Returns `(value, pc, type, dataType)`; `Py::None` where Python has `None`.
pub fn read_value_pc_type_from_source(
    out: &mut dyn Write,
    svc: &dyn Services,
    source: &Py,
    meta_data: &Py,
    abi: &Py,
) -> Result<(Py, Py, Py, Py)> {
    let mut source = source.clone();
    let (mut value, mut pc, mut ty, mut data_type) = (Py::None, Py::None, Py::None, Py::None);
    match &source {
        Py::Tuple(_) => {
            let s = source.clone();
            let g = |i: i64| geti(&s, i);
            let tf = || gets(meta_data, "targetFunc");
            if is_s(&g(0)?, "msg.data") {
                if py_len(&s)? == 4 {
                    pl(out, "error")?;
                    return Err(exit("error"));
                }
                value = g(3)?;
                pc = g(-1)?;
                data_type = Py::s("argument");
                let pair = |a: i64, b: i64| -> Result<bool> { Ok(is_i(&g(1)?, a) && is_i(&g(2)?, b)) };
                if is_s(&tf()?, "handle") && pair(164, 297)? {
                    ty = Py::s("bytes");
                } else if is_s(&tf()?, "unlock") && pair(132, 206)? {
                    ty = Py::s("bytes");
                } else if is_s(&tf()?, "exchange") && is_i(&g(3)?, 0) {
                    if pair(132, 196)? || pair(132, 228)? || pair(164, 228)? || pair(164, 260)? {
                        ty = Py::s("bytes");
                    }
                } else if is_s(&tf()?, "remove_liquidity_one_coin") && is_i(&g(3)?, 0) {
                    if pair(132, 196)? || pair(132, 228)? || pair(100, 164)? || pair(100, 196)? {
                        ty = Py::s("bytes");
                    }
                } else {
                    let types = abi_name2_types(abi, &tf()?)?;
                    ty = func_msg_data_range2_type(svc, &g(1)?, &g(2)?, &types)?;
                }
            } else if is_s(&g(1)?, "SLOAD") {
                source = Py::Tuple(vec![g(0)?, g(1)?, remove_padding_zeros_py(&g(2)?)?, g(3)?]);
                value = Py::Int(int16(&geti(&source, -2)?)?);
                pc = geti(&source, -1)?;
                data_type = Py::s("storage");
                let slot = geti(&source, 2)?;
                let slot = slot.as_str().unwrap_or_default().to_string();
                ty = opt(sload_type(out, &geti(&source, 0)?, &slot)?);
            } else if is_s(&g(1)?, "Mapping") {
                value = Py::Int(int16(&g(-2)?)?);
                pc = g(-1)?;
                data_type = Py::s("mapping");
                if py_len(&s)? == 6 {
                    source = Py::Tuple(vec![g(0)?, g(1)?, g(2)?, g(3)?, Py::i(0), g(4)?, g(5)?]);
                }
                ty = opt(mapping_type(&source)?);
            } else if is_s(&g(0)?, "SELFBALANCE") {
                value = hex_or_value(g(1)?)?;
                pc = g(-1)?;
                ty = Py::s(UINT256);
                data_type = Py::s("selfbalance");
            } else if is_s(&g(0)?, "CALLVALUE") {
                value = hex_or_value(gets(meta_data, "value")?)?;
                pc = Py::i(-1);
                ty = Py::s(UINT256);
                data_type = Py::s("callvalue");
            } else if is_s(&g(0)?, "BALANCE") {
                value = hex_or_value(g(1)?)?;
                pc = g(-1)?;
                ty = Py::s(UINT256);
                data_type = Py::s("balance");
            } else if is_s(&g(0)?, "ADDRESS") || is_s(&g(0)?, "CALLER") || is_s(&g(0)?, "ORIGIN") {
                return Ok((Py::None, Py::None, Py::s("address"), Py::s("address")));
            } else {
                pl(out, &py_str(&s))?;
                return Err(exit("dataFlowRange1: source is not identified"));
            }
        }
        Py::Str(x) if x == "msg.value" => {
            value = hex_or_value(gets(meta_data, "msg.value")?)?;
            pc = Py::i(-1);
            ty = Py::s(UINT256);
            data_type = Py::s("callvalue");
        }
        Py::Dict(_) => {
            let outputs = gets(&source, "outputs")?;
            if py_len(&outputs)? == 1 {
                value = geti(&outputs, 0)?;
                pc = gets(&source, "pc")?;
                ty = geti(&gets(&source, "outputTypes")?, 0)?;
            } else {
                return Err(exit("what to do with multiple outputs?"));
            }
            if has(&source, "name")? {
                let n = gets(&source, "name")?;
                if is_s(&n, "balanceOf") {
                    data_type = Py::s("balance");
                } else if ["totalSupply", "investedUnderlyingBalance", "getFeeRate", "withdrawalProtectionFee", "get_virtual_price"]
                    .iter()
                    .any(|x| is_s(&n, x))
                {
                    data_type = Py::s("externalStaticCall");
                }
            }
        }
        _ => {}
    }
    if data_type.is_none() {
        pl(out, &py_str(&source))?;
    }
    Ok((value, pc, ty, data_type))
}

fn dict_mut<'a>(d: &'a mut PyDict, k: &Py) -> &'a mut PyDict {
    if !d.contains(k) {
        d.insert(k.clone(), Py::Dict(PyDict::new()));
    }
    match d.get_mut(k) {
        Some(Py::Dict(m)) => m,
        _ => unreachable!("value was just set to a dict"),
    }
}

/// Port of `constraintPackage/dataFlowInfer.py::inferDataFlows`.
///
/// `execution_table`: `[[contract, [[tx, dataS], ...]], ...]` where `dataS`
/// is a `dataSource.to_dict()` value (arrays in `sources` are tuples).
/// `enter_funcs` / `exit_funcs` are unused, as in Python.
pub fn infer_data_flows(
    out: &mut dyn Write,
    svc: &dyn Services,
    execution_table: &Value,
    _enter_funcs: &[&str],
    _exit_funcs: &[&str],
) -> Result<()> {
    let table = execution_table_from_json(execution_table);
    for row in py_iter(&table)? {
        let (contract, execution_list) = unpack2(&row)?;
        let contract = map_proxy(contract);
        let (abi, _ro, _nro) = abi_lists(svc, &contract, true)?;

        // stage 1: training
        let mut mapping_map = PyDict::new(); // name -> {pc: [values]}
        let mut callvalue_map = PyDict::new(); // name -> [values]
        let mut data_flow_map = PyDict::new(); // name -> {pc: (source, [values])}
        for entry in py_iter(&execution_list)? {
            let (tx, data_s) = unpack2(&entry)?;
            if is_s(&tx, "0x30fd944ddd5a68a9ab05048a243b852daf5f707e0448696b172cea89e757f4e5") {
                continue;
            }
            let sources = gets(&data_s, "sources")?;
            let children = gets(&data_s, "children")?;
            for child in py_iter(&children)? {
                if !child.is_none() {
                    pl(out, "bug")?;
                    return Err(exit("dataFlowInfer: child is not None"));
                }
            }
            let md = gets(&data_s, "metaData")?;
            let name = add(&add(&gets(&md, "targetFunc")?, &Py::s("_"))?, &gets(&md, "targetFuncType")?)?;

            let only_msg_value = py_len(&sources)? == 1 && is_s(&geti(&sources, 0)?, "msg.value");
            let pc0 = if has(&md, "pc")? {
                gets(&md, "pc")?
            } else if only_msg_value {
                Py::i(-1)
            } else {
                return Err(exit("dataFlowInfer: pc is not in metaData"));
            };
            if pc0.is_none() {
                return Err(exit("dataFlowInfer: pc is None"));
            }

            for source in py_iter(&sources)? {
                let (value, pc, ty, data_type) = read_value_pc_type_from_source(out, svc, &source, &md, &abi)?;
                if value.is_none() && pc.is_none() {
                    continue;
                }
                if ty.is_none() {
                    pl(out, &format!("buggy tx: {}", py_str(&tx)))?;
                    pl(out, &py_str(&source))?;
                    return Err(exit("dataFlowInfer: type is None"));
                } else if contains(&ty, &Py::s("toDebug"))? {
                    pl(out, &format!("buggy tx: {}", py_str(&tx)))?;
                    pl(out, &py_str(&source))?;
                    return Err(exit("dataFlowInfer: type is toDebug"));
                }
                if is_s(&data_type, "mapping") {
                    let m = dict_mut(&mut mapping_map, &name);
                    match m.get_mut(&pc) {
                        Some(Py::List(v)) => v.push(value),
                        _ => m.insert(pc.clone(), Py::List(vec![value])),
                    }
                } else if is_s(&data_type, "callvalue") {
                    match callvalue_map.get_mut(&name) {
                        Some(Py::List(v)) => v.push(value),
                        _ => callvalue_map.insert(name.clone(), Py::List(vec![value])),
                    }
                } else if contains(&ty, &Py::s("int"))? {
                    let m = dict_mut(&mut data_flow_map, &name);
                    match m.get_mut(&pc) {
                        Some(Py::Tuple(t)) => {
                            if let Some(Py::List(v)) = t.get_mut(1) {
                                v.push(value)
                            }
                        }
                        _ => m.insert(pc.clone(), Py::Tuple(vec![source.clone(), Py::List(vec![value])])),
                    }
                }
            }
        }

        let mut inv_mapping = PyDict::new();
        let mut inv_callvalue = PyDict::new();
        let mut inv_dataflow = PyDict::new();

        // stage 2: infer
        for (func, m) in mapping_map.iter() {
            let Py::Dict(m) = m else { continue };
            if m.is_empty() {
                continue;
            }
            let fm = dict_mut(&mut inv_mapping, func);
            for (pc, vals) in m.iter() {
                let Py::List(v) = vals else { continue };
                fm.insert(pc.clone(), Py::Tuple(vec![py_min(v)?, py_max(v)?]));
            }
        }
        for (func, vals) in callvalue_map.iter() {
            let Py::List(v) = vals else { continue };
            inv_callvalue.insert(func.clone(), Py::Tuple(vec![py_min(v)?, py_max(v)?]));
        }
        for (func, m) in data_flow_map.iter() {
            let Py::Dict(m) = m else { continue };
            if m.is_empty() {
                continue;
            }
            for (pc, entry) in m.iter() {
                let src = geti(entry, 0)?;
                let Py::List(v) = geti(entry, 1)? else { continue };
                let max_v = py_max(&v)?;
                let min_v = py_min(&v)?;
                if v.len() >= 2 && !py_eq(&max_v, &min_v) {
                    dict_mut(&mut inv_dataflow, func).insert(pc.clone(), Py::List(vec![src, Py::Tuple(vec![min_v, max_v])]));
                }
            }
        }
        let mut inv = PyDict::new();
        inv.insert_s("mapping", Py::Dict(inv_mapping));
        inv.insert_s("callvalue", Py::Dict(inv_callvalue));
        inv.insert_s("dataFlow", Py::Dict(inv_dataflow));
        let inv = Py::Dict(inv);

        pl(out, "==invariant map: ")?;
        pprint2(out, &inv)?;
        pl(out, "Interpretation of the above invariant map: ")?;
        for key in py_iter(&inv)? {
            pl(out, &format!("For the invariant {}:", py_str(&key)))?;
            let by_func = getitem(&inv, &key)?;
            for func in py_iter(&by_func)? {
                pl(out, &format!("\tIt can be applied to function {}:", py_str(&func)))?;
                let f = getitem(&by_func, &func)?;
                for key2 in py_iter(&f)? {
                    pl(out, &format!("\t\tFor Data Source read from pc = {}", py_str(&key2)))?;
                    let e = getitem(&f, &key2)?;
                    pl(out, &format!("\t\t\twith lowerbound = {}", py_str(&geti(&geti(&e, 1)?, 0)?)))?;
                    let e = getitem(&f, &key2)?;
                    pl(out, &format!("\t\t\twith upperbound = {}", py_str(&geti(&geti(&e, 1)?, 1)?)))?;
                }
            }
        }
    }
    Ok(())
}
