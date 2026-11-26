//! Python class instances in shared cache pickles.
//!
//! `main.py` pickles `parserPackage.traceTree.TraceTree` and
//! `trackerPackage.dataSource.dataSource` objects (per-tx caches) and later
//! calls their methods, so Rust writes real instances of those classes
//! ([`Py::Obj`]). Reading gives each instance's `__dict__` as a JSON object,
//! which is the same shape as the Rust `to_dict()` form, so both forms load.

use crate::compressor::Py;
use serde_json::Value;

/// `parserPackage.traceTree.TraceTree`.
pub const TRACE_TREE: (&str, &str) = ("parserPackage.traceTree", "TraceTree");
/// `trackerPackage.dataSource.dataSource`.
pub const DATA_SOURCE: (&str, &str) = ("trackerPackage.dataSource", "dataSource");

fn obj(c: (&str, &str), state: Vec<(String, Py)>) -> Py {
    Py::Obj { module: c.0.into(), name: c.1.into(), state }
}

/// `TraceTree` instance from its dict form `{"info": {...}, "internalCalls": [...]}`
/// (Rust `TraceTreeExt::to_dict`, or a Python-read instance). State = Python `__dict__`:
/// `info`, `internalCalls` (TraceTree instances), `address2addressesMap`.
pub fn trace_tree(v: &Value) -> Py {
    let info = v.get("info").cloned().unwrap_or_else(|| Value::Object(Default::default()));
    let calls = v.get("internalCalls").and_then(|c| c.as_array()).map(|a| a.iter().map(trace_tree).collect()).unwrap_or_default();
    let a2a = v.get("address2addressesMap").cloned().unwrap_or_else(|| Value::Object(Default::default()));
    obj(
        TRACE_TREE,
        vec![("info".into(), Py::Json(info)), ("internalCalls".into(), Py::List(calls)), ("address2addressesMap".into(), Py::Json(a2a))],
    )
}

/// `dataSource` instance from its `to_dict()` form `{"sources", "children", "metaData"}`.
/// Python keeps `sources` entries as `str`, `dict` or `tuple`, so JSON arrays there become tuples.
pub fn data_source(v: &Value) -> Py {
    let sources = v
        .get("sources")
        .and_then(|s| s.as_array())
        .map(|a| a.iter().map(|x| match x { Value::Array(t) => Py::Tuple(t.iter().cloned().map(Py::Json).collect()), o => Py::Json(o.clone()) }).collect())
        .unwrap_or_default();
    let children = v
        .get("children")
        .and_then(|c| c.as_array())
        .map(|a| a.iter().map(|c| if c.is_null() { Py::Json(Value::Null) } else { data_source(c) }).collect())
        .unwrap_or_default();
    let meta = v.get("metaData").cloned().unwrap_or_else(|| Value::Object(Default::default()));
    obj(DATA_SOURCE, vec![("sources".into(), Py::List(sources)), ("children".into(), Py::List(children)), ("metaData".into(), Py::Json(meta))])
}

/// `writeDataSource` payload: `dataSourceMapList` = list (per target call) of lists of `dataSource`.
pub fn data_source_map_list(v: &[Vec<Value>]) -> Py {
    Py::List(v.iter().map(|l| Py::List(l.iter().map(data_source).collect())).collect())
}

/// `writeSplitedTraceTree` payload: list of `TraceTree`.
pub fn splited_trace_tree(v: &[Value]) -> Py {
    Py::List(v.iter().map(trace_tree).collect())
}

/// `writeAccessList` payload: list of `traceTree.info` dicts (plain dicts in Python too).
pub fn access_list(v: &[Value]) -> Py {
    Py::Json(Value::Array(v.to_vec()))
}
