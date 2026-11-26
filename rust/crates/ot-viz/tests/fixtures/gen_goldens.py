"""Regenerate ot-viz golden outputs from the ORIGINAL Python TraceTree.

Usage:  python3 gen_goldens.py   (set OT_PY_ROOT to a python-legacy checkout
once the Python files are gone from this tree)
Loads parserPackage/traceTree.py source, strips heavy imports (web3 etc.),
and runs visualize / visualizeASE / visualizeASE_decoded / simpleVisualize
on every tree_*.json in this directory.

Lists under keys that the live Python parser fills with tuples are converted
to tuples, so the goldens match what `str(info)` prints in a real run.
"""
import json, os, re, sys, glob

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("OT_PY_ROOT", HERE)
while ROOT != "/" and not os.path.isdir(os.path.join(ROOT, "parserPackage")):
    ROOT = os.path.dirname(ROOT)
src = open(os.path.join(ROOT, "parserPackage", "traceTree.py")).read()
src = re.sub(r"^from (trackerPackage|crawlPackage|parserPackage)\S* import .*$", "", src, flags=re.M)
src = src.split('if __name__ == "__main__":')[0]
ns = {"__name__": "tt", "__file__": os.path.join(ROOT, "parserPackage", "traceTree.py")}
exec(compile(src, "traceTree.py", "exec"), ns)
TraceTree = ns["TraceTree"]

TUPLE_KEYS = ["sload/sstore", "sload/sstore_decoded", "sstore", "selfbalance", "balance"]


def fix(d):
    info = d["info"]
    for k in TUPLE_KEYS:
        if k in info and isinstance(info[k], list):
            info[k] = [tuple(x) if isinstance(x, list) else x for x in info[k]]
    for c in d["internalCalls"]:
        fix(c)
    return d


for path in sorted(glob.glob(os.path.join(HERE, "tree_*.json"))):
    name = os.path.basename(path)[:-5]
    spec = json.load(open(path))
    tree = TraceTree().from_dict(fix(spec["tree"]))
    outs = {
        "visualize": tree.visualize(),
        "ase": tree.visualizeASE(),
        "ase_decoded": tree.visualizeASE_decoded(),
        "simple": tree.simpleVisualize(spec.get("addresses", [])),
    }
    for k, v in outs.items():
        with open(os.path.join(HERE, f"{name}.{k}.txt"), "w") as f:
            f.write(v)
    print("wrote", name)
