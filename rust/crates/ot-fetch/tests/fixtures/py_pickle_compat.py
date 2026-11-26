"""Pickle compatibility helper for tests/pickle_compat.rs (run with the legacy Python code).

usage: python py_pickle_compat.py LEGACY_DIR load PATH   -> loads Rust pickles, prints JSON
       python py_pickle_compat.py LEGACY_DIR dump DIR    -> writes Python pickles of real objects

The legacy code imports slither/vyper/packaging (static analysis only); stubs stand in when missing.
"""
import importlib.abc, importlib.machinery, json, os, pickle, sys, types


class _Stub(importlib.abc.MetaPathFinder, importlib.abc.Loader):
    # static-analysis dependencies only; consulted last, so installed modules win
    ROOTS = ("slither", "crytic_compile", "solc_select", "packaging", "vyper")

    def find_spec(self, name, path, target=None):
        if name.split(".")[0] in self.ROOTS:
            return importlib.machinery.ModuleSpec(name, self, is_package=True)
        return None

    def create_module(self, spec):
        m = types.ModuleType(spec.name)
        m.__path__ = []
        m.__getattr__ = lambda attr: type(attr, (), {})
        return m

    def exec_module(self, module):
        pass


legacy, mode, path = sys.argv[1], sys.argv[2], sys.argv[3]
sys.meta_path.append(_Stub())
os.chdir(legacy)  # legacy modules read settings.toml from the cwd
sys.path.insert(0, legacy)
from parserPackage.traceTree import TraceTree  # noqa: E402
from trackerPackage.dataSource import dataSource  # noqa: E402


def load_all(p):
    out = []
    with open(p, "rb") as f:
        while True:
            try:
                out.append(pickle.load(f))
            except EOFError:
                return out


if mode == "load":
    res = {}
    # readSplitedTraceTree: list of TraceTree objects -> call real methods
    [trees] = load_all(os.path.join(path, "tree.pickle"))
    res["tree_types"] = [type(t).__module__ + "." + type(t).__name__ for t in trees]
    res["visualizeASE"] = [t.visualizeASE() for t in trees]
    res["a2a"] = [t.address2addressesMap for t in trees]
    # readDataSource: list of lists of dataSource objects
    [dsml] = load_all(os.path.join(path, "ds.pickle"))
    ds = dsml[0][0]
    res["ds_type"] = type(ds).__module__ + "." + type(ds).__name__
    res["ds_find"] = [ds.find("CALLER"), ds.find("msg.data")]
    res["ds_source_types"] = [type(s).__name__ for s in ds.sources]
    res["ds_dict"] = ds.to_dict()
    print(json.dumps(res))
elif mode == "dump":
    root = TraceTree({"meta": True, "txHash": "0xabc", "origin": "0x1111111111111111111111111111111111111111"})
    call = TraceTree({"type": "firstCall", "addr": "0x2222222222222222222222222222222222222222", "gas": 1000,
                      "msg.value": "0x0", "name": "transfer", "structLogsStart": 0, "structLogsEnd": 9})
    inner = TraceTree({"type": "staticcall", "addr": "0x3333333333333333333333333333333333333333", "gas": "0x64",
                       "Selector": "0x70a08231", "structLogsStart": 3, "structLogsEnd": 5})
    call.internalCalls.append(inner)
    root.internalCalls.append(call)
    root.address2addressesMap = {"0x2222222222222222222222222222222222222222": ["0x3333333333333333333333333333333333333333"]}
    child = dataSource(opcode="CALLER")
    d = dataSource(opcode=("msg.data", 4, 36))
    d.sources.append("CALLER")
    d.children.append(child)
    d.metaData = {"name": "transfer", "gas": 1000}
    with open(os.path.join(path, "tree.pickle"), "wb") as f:
        pickle.dump([root], f)
    with open(os.path.join(path, "ds.pickle"), "wb") as f:
        pickle.dump([[d]], f)
    print(json.dumps({"visualizeASE": root.visualizeASE(), "ds_dict": d.to_dict()}))
