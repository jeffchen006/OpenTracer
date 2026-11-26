#!/usr/bin/env python3
"""Python reference outputs for Oracle C (Rust vs Python OpenTracer).

Runs the ORIGINAL Python code (branch python-legacy, a git worktree given by
--py-root) on each cached trace <corpus>/<tx>.json.gz, exactly like main.py
feature0():
    metaTraceTree = analyzeOneTxGlobal(tx, path)    # parserGlobal.py
    metaTraceTree.visualizeASE()
    metaTraceTree.decodeABIStorage(readCompressedJson(path)["structLogs"])
    metaTraceTree.visualizeASE_decoded()
and writes to <out>/:
    <tx>.py_tree.json          to_dict() after parsing
    <tx>.py_ase.txt            visualizeASE()
    <tx>.py_raw.txt            visualize()  (str(info) per node)
    <tx>.py_decoded.json       to_dict() after decodeABIStorage
    <tx>.py_ase_decoded.txt    visualizeASE_decoded()
    <tx>.py_log.txt            stdout/stderr of the Python run (errors, warnings)

Network modules are replaced by offline stubs:
  crawlPackage.crawlEtherscan.CrawlEtherscan: Tx2Receipt/Tx2Receipt2 answer from
    <tx>.meta.json (RPC receipt + tx input/value = what Etherscan's proxy API returns);
    Contract2ABI answers from <corpus>/abis/<addr>.json if present, else [].
  staticAnalyzer.analyzer.Analyzer: no slither; funcSigMap from the same ABIs.
web3, eth_abi, fetchPackage, trackerPackage, parserPackage are the real modules.

Usage: py_ref.py --py-root /tmp/.../ot-legacy [--corpus rust/corpus/mainnet] [--out <corpus>/py] [tx ...]
"""
import argparse, contextlib, glob, io, json, os, sys, traceback, types

HERE = os.path.dirname(os.path.abspath(__file__))
STATE = {"meta": None, "abis": {}}


def contract2funcSigMap2(abi):
    # copy of crawlEtherscan.CrawlEtherscan.Contract2funcSigMap2 (network-free part)
    from web3 import Web3
    m = {}
    for function in abi:
        readOnly = False if function["type"] == "constructor" else True
        if function["type"] == "function":
            if "stateMutability" in function:
                readOnly = function["stateMutability"] in ("view", "pure")
            elif "constant" in function:
                readOnly = bool(function["constant"])
        if function["type"] == "constructor":
            m["constructor"] = ("constructor", [i["type"] for i in function["inputs"]], readOnly)
        elif function["type"] == "function":
            sig = function["name"] + "(" + ",".join(i["type"] for i in function["inputs"]) + ")"
            containsTuple = len(function["inputs"]) > 0 and "tuple" in function["inputs"][0]["type"]
            sel = "0x" + Web3.keccak(text=sig)[:4].hex().removeprefix("0x")
            if not containsTuple:
                m[sel] = (function["name"], [i["type"] for i in function["inputs"]], [o["type"] for o in function.get("outputs", [])], readOnly)
    return m


def install_stubs():
    ce = types.ModuleType("crawlPackage.crawlEtherscan")

    class CrawlEtherscan:
        def __init__(self, *a, **k): pass
        def Tx2Receipt(self, tx):
            r = dict(STATE["meta"]["receipt"])
            if "status" not in r or r["status"] is None:  # pre-Byzantium receipt: Python calls Tx2Status
                r["status"] = self.Tx2Status(tx)
            return r
        def Tx2Status(self, tx):
            # Python returns int(response['status']) of Etherscan gettxreceiptstatus, i.e. the
            # API-level status "1" (OK), never the tx status: reproduced as is.
            return 1
        def Tx2Receipt2(self, tx):
            r = dict(STATE["meta"]["receipt"])
            r["input"] = STATE["meta"]["tx"]["input"]
            r["value"] = STATE["meta"]["tx"]["value"]
            return r
        def Contract2ABI(self, addr): return STATE["abis"].get(addr.lower(), [])
        def Contract2funcSigMap2(self, addr, abi=None):
            return contract2funcSigMap2(abi if abi is not None else self.Contract2ABI(addr))
        def Contract2DeployTx(self, addr): return None
        def getEtherScanAPIkey(self): return ""
    ce.CrawlEtherscan = CrawlEtherscan
    cq = types.ModuleType("crawlPackage.crawlQuicknode")

    class CrawlQuickNode:
        def __init__(self, *a, **k): pass
        def Tx2Details(self, tx):
            r = STATE["meta"]["receipt"]
            return {"contractAddress": r.get("contractAddress"), "from": r["from"], "to": r["to"], "status": r.get("type", "0x2"), "gasUsed": r.get("gasUsed")}
    cq.CrawlQuickNode = CrawlQuickNode
    an = types.ModuleType("staticAnalyzer.analyzer")

    class Analyzer:
        def __init__(self, *a, **k): pass
        def contract2funcSigMap(self, addr):
            return {k: v[:3] for k, v in CrawlEtherscan().Contract2funcSigMap2(addr).items() if k != "constructor"}
        def contract2storageMapping(self, addr): return {}
        def isVyper(self, addr): return False
    an.Analyzer = Analyzer
    for name, mod in [("crawlPackage", types.ModuleType("crawlPackage")), ("crawlPackage.crawlEtherscan", ce),
                      ("crawlPackage.crawlQuicknode", cq), ("staticAnalyzer", types.ModuleType("staticAnalyzer")),
                      ("staticAnalyzer.analyzer", an)]:
        sys.modules[name] = mod
    sys.modules["crawlPackage"].crawlEtherscan = ce
    sys.modules["crawlPackage"].crawlQuicknode = cq
    sys.modules["staticAnalyzer"].analyzer = an


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--py-root", required=True)
    ap.add_argument("--corpus", default=os.path.join(HERE, "..", "corpus", "mainnet"))
    ap.add_argument("--out")
    ap.add_argument("txs", nargs="*")
    a = ap.parse_args()
    corpus = os.path.abspath(a.corpus)
    out = os.path.abspath(a.out or os.path.join(corpus, "py"))
    os.makedirs(out, exist_ok=True)
    os.chdir(os.path.abspath(a.py_root))
    sys.path.insert(0, os.getcwd())
    install_stubs()
    import parserPackage.parserGlobal as PG
    from utilsPackage.compressor import readCompressedJson
    PG.settings["runtime"]["LoggingUpperBound"] = 1000  # main.py: changeLoggingUpperBound(1000)
    for f in glob.glob(os.path.join(corpus, "abis", "*.json")):
        STATE["abis"][os.path.basename(f)[:-5].lower()] = json.load(open(f))
    txs = a.txs or sorted(os.path.basename(p)[: -len(".meta.json")] for p in glob.glob(os.path.join(corpus, "*.meta.json")))
    for tx in txs:
        path = os.path.join(corpus, tx + ".json.gz")
        if not os.path.exists(path):
            continue
        STATE["meta"] = json.load(open(os.path.join(corpus, tx + ".meta.json")))
        log = io.StringIO()
        res = {}
        with contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
            try:
                t = PG.analyzeOneTxGlobal(tx, path)
                if t is None:
                    raise RuntimeError("analyzeOneTxGlobal returned None")
                res["py_tree.json"] = json.dumps(t.to_dict(), indent=1)
                res["py_ase.txt"] = t.visualizeASE()
                res["py_raw.txt"] = t.visualize()
                temp = readCompressedJson(path)
                if len(temp["structLogs"]) >= 10:  # main.py skips decoding for short traces
                    t.decodeABIStorage(temp["structLogs"])
                    res["py_decoded.json"] = json.dumps(t.to_dict(), indent=1, default=str)
                    res["py_ase_decoded.txt"] = t.visualizeASE_decoded()
            except BaseException:  # sys.exit() in Python code too
                print("PY_REF EXCEPTION\n" + traceback.format_exc())
        for k, v in res.items():
            open(os.path.join(out, f"{tx}.{k}"), "w").write(v)
        open(os.path.join(out, f"{tx}.py_log.txt"), "w").write(log.getvalue()[-200000:])
        print(tx, "ok" if "py_tree.json" in res else "PYTHON FAILED", "decoded" if "py_decoded.json" in res else "", flush=True)


if __name__ == "__main__":
    main()
