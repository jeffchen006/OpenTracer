//! Port of `parserPackage/locator.py`.

use serde_json::Value;

pub const EVENT: i32 = 0;
pub const FUNCTION: i32 = 1;
pub const RETURNVALUE: i32 = 2;
/// call value attached to the function call
pub const SELFCALLVALUE: i32 = 3;
/// call value attached to an external function call
pub const CALLVALUE: i32 = 4;
/// call value attached to a fallback function call
pub const FALLBACK: i32 = 5;

pub const DEPOSIT: i32 = 99;
pub const INVEST: i32 = 100;
pub const WITHDRAW: i32 = 101;
pub const TRANSFER: i32 = 102;

/// Python `locator(targetFunc, type, *, name, funcPara, funcAddress, position,
/// returnValuePosition, fromAddr)`: marks values the tracker should follow.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Locator {
    pub r#type: i32,
    pub target_func: Option<String>,
    pub from_addr: Option<String>,
    /// FUNCTION: callee name; EVENT: event name.
    pub func_name: Option<String>,
    /// FUNCTION: argument index; EVENT: event position.
    pub arg_position: Option<usize>,
    /// FUNCTION: required (position, value) pairs on the decoded calldata.
    pub func_para: Vec<(usize, Value)>,
    /// FUNCTION / CALLVALUE: callee address filter.
    pub func_address: Option<String>,
    pub return_value_position: Option<usize>,
    pub kind: Option<String>,
}

impl Locator {
    /// Python `locator(targetFunc, type)` with no keyword arguments.
    pub fn new(target_func: impl Into<Option<String>>, r#type: i32) -> Self {
        Locator { r#type, target_func: target_func.into(), ..Default::default() }
    }
    /// `locator(targetFunc, FUNCTION, name=, position=, funcPara=, funcAddress=)`.
    pub fn function(target_func: &str, name: &str, position: usize, func_para: Vec<(usize, Value)>, func_address: Option<&str>) -> Self {
        Locator {
            r#type: FUNCTION, target_func: Some(target_func.into()), func_name: Some(name.into()),
            arg_position: Some(position), func_para, func_address: func_address.map(Into::into), ..Default::default()
        }
    }
    /// Build from JSON with the Python keyword names:
    /// `{"targetFunc", "type" (int or "FUNCTION"/"EVENT"/...), "name", "position",
    ///   "funcPara": [[pos, value], ...], "funcAddress", "returnValuePosition", "fromAddr"}`.
    /// `null` gives `None` (Python lists of locators may contain None).
    pub fn from_json(v: &Value) -> anyhow::Result<Option<Self>> {
        if v.is_null() { return Ok(None) }
        let o = v.as_object().ok_or_else(|| anyhow::anyhow!("locator: expected an object"))?;
        let st = |k: &str| o.get(k).and_then(Value::as_str).map(|s| s.to_lowercase());
        let us = |k: &str| o.get(k).and_then(Value::as_u64).map(|x| x as usize);
        let ty = match o.get("type") {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(-1) as i32,
            Some(Value::String(s)) => match s.to_uppercase().as_str() {
                "EVENT" => EVENT, "FUNCTION" => FUNCTION, "RETURNVALUE" => RETURNVALUE,
                "SELFCALLVALUE" => SELFCALLVALUE, "CALLVALUE" => CALLVALUE, "FALLBACK" => FALLBACK,
                x => anyhow::bail!("locator: unknown type {x}"),
            },
            _ => anyhow::bail!("locator: missing type"),
        };
        let func_para = o.get("funcPara").and_then(Value::as_array).map(|a| {
            a.iter().filter_map(|p| Some((p.get(0)?.as_u64()? as usize, p.get(1)?.clone()))).collect()
        }).unwrap_or_default();
        Ok(Some(Locator {
            r#type: ty,
            // targetFunc keeps its case (function names are case-sensitive)
            target_func: o.get("targetFunc").and_then(Value::as_str).map(String::from),
            from_addr: st("fromAddr"),
            func_name: o.get("name").and_then(Value::as_str).map(String::from),
            arg_position: us("position"),
            func_para,
            func_address: st("funcAddress"),
            return_value_position: us("returnValuePosition"),
            kind: None,
        }))
    }

    /// Python `isTrackedDeeper()`.
    pub fn is_tracked_deeper(&self) -> bool { self.r#type == FUNCTION }
}
