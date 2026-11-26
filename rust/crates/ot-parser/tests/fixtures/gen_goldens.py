"""Run the ORIGINAL Python parser (parserPackage/parserGlobal.py, parser.py,
traceTree.py + trackerPackage) on every <name>.trace.json fixture and write
<name>.py_tree.json, <name>.py_decoded.json, <name>.py_ase.txt,
<name>.py_ase_decoded.txt and (if <name>.local.json exists) <name>.py_local.json.

Network-backed modules (crawlPackage, staticAnalyzer, web3, fetchPackage) are
replaced by stubs that answer from the fixture files.
Needs: eth-abi==6.0.0, eth-hash[pycryptodome], toml, tomlkit.
Usage: <python> gen_goldens.py      (cwd is irrelevant)
"""
import glob, json, os, sys, tempfile, traceback

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = HERE
while ROOT != "/" and not os.path.isdir(os.path.join(ROOT, "parserPackage")):
    ROOT = os.path.dirname(ROOT)

STUBS = {
    "web3/__init__.py": '''
from eth_hash.auto import keccak as _k
class Web3:
    @staticmethod
    def keccak(primitive=None, text=None, hexstr=None):
        if text is not None: return _k(text.encode())
        if hexstr is not None: return _k(bytes.fromhex(hexstr[2:] if hexstr.startswith("0x") else hexstr))
        return _k(primitive)
    @staticmethod
    def toInt(hexstr=None): return int(hexstr, 16)
''',
    "fetchPackage/__init__.py": "",
    "fetchPackage/fetchTrace.py": "",
    "crawlPackage/__init__.py": "",
    "crawlPackage/fixture.py": "FIX = {}\n",
    "crawlPackage/crawlEtherscan.py": '''
import sys
from web3 import Web3
from crawlPackage.fixture import FIX
class CrawlEtherscan:
    def __init__(self): pass
    def Tx2Receipt(self, tx): return dict(FIX["receipt"])
    def Tx2Receipt2(self, tx): return dict(FIX["receipt"])
    def Contract2DeployTx(self, addr): return "0xdeploy" if addr.lower() in FIX["contracts"] else None
    def Contract2ABI(self, addr): return FIX["abis"].get(addr.lower(), [])
    def Contract2funcSigMap2(self, contractAddress, abi=None):
        if abi is None:
            abi = self.Contract2ABI(contractAddress)
        functionSigMap = {}
        for function in abi:
            readOnly = False if function["type"] == "constructor" else True
            if function["type"] == "function":
                if "stateMutability" in function:
                    readOnly = function["stateMutability"] in ("view", "pure")
                elif "constant" in function:
                    readOnly = bool(function["constant"])
            if function['type'] == 'constructor':
                functionSigMap["constructor"] = ("constructor", [], readOnly)
                for input in function['inputs']:
                    functionSigMap["constructor"][1].append(input['type'])
            elif function['type'] == 'function':
                containsTuple = False
                functionSign = function['name'] + '('
                if len(function['inputs']) == 0:
                    functionSign += ')'
                else:
                    if 'tuple' in function['inputs'][0]['type']:
                        containsTuple = True
                    for input in function['inputs']:
                        functionSign += input['type'] + ','
                    functionSign = functionSign[:-1] + ')'
                functionSelector = "0x" + Web3.keccak(text=functionSign)[:4].hex()
                if not containsTuple:
                    functionSigMap[functionSelector] = (function['name'], [], [], readOnly)
                    for input in function['inputs']:
                        functionSigMap[functionSelector][1].append(input['type'])
                    for output in function['outputs']:
                        functionSigMap[functionSelector][2].append(output['type'])
        return functionSigMap
''',
    "crawlPackage/crawlQuicknode.py": '''
from crawlPackage.fixture import FIX
class CrawlQuickNode:
    def __init__(self): pass
    def Tx2Details(self, tx):
        r = FIX["receipt"]
        return {"contractAddress": r.get("contractAddress"), "from": r["from"], "to": r["to"], "status": r.get("type", "0x2"), "gasUsed": "0x0"}
''',
    "staticAnalyzer/__init__.py": "",
    "staticAnalyzer/analyzer.py": '''
from crawlPackage.crawlEtherscan import CrawlEtherscan
class Analyzer:
    def __init__(self): pass
    def contract2funcSigMap(self, addr):
        m = CrawlEtherscan().Contract2funcSigMap2(addr)
        return {k: (v[0], v[1], v[2]) for k, v in m.items() if k != "constructor"}
    def contract2storageMapping(self, addr): return {}
    def isVyper(self, addr): return False
''',
}


def main():
    stub_dir = tempfile.mkdtemp(prefix="ot_stubs_")
    for rel, src in STUBS.items():
        p = os.path.join(stub_dir, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        open(p, "w").write(src)
    sys.path[:0] = [stub_dir, ROOT]
    os.chdir(ROOT)  # parser modules toml.load("settings.toml")
    from crawlPackage.fixture import FIX
    import parserPackage.parserGlobal as PG
    import parserPackage.parser as PL
    from parserPackage.traceTree import TraceTree
    PG.settings["runtime"]["LoggingUpperBound"] = 1000
    PL.settings["runtime"]["LoggingUpperBound"] = 1000

    for tf in sorted(glob.glob(os.path.join(HERE, "*.trace.json"))):
        name = os.path.basename(tf)[: -len(".trace.json")]
        trace = json.load(open(tf))
        meta = json.load(open(os.path.join(HERE, name + ".meta.json")))
        abis_p = os.path.join(HERE, name + ".abis.json")
        ctx_p = os.path.join(HERE, name + ".ctx.json")
        ctx = json.load(open(ctx_p)) if os.path.exists(ctx_p) else {}
        receipt = {"from": meta["from"], "to": meta["to"], "input": meta["input"], "value": meta["value"],
                   "status": hex(meta.get("status", 1)), "type": "0x2"}
        if ctx.get("created_address"):
            receipt["contractAddress"] = ctx["created_address"]
        FIX.clear()
        FIX.update({"receipt": receipt, "abis": json.load(open(abis_p)) if os.path.exists(abis_p) else {},
                    "contracts": set(ctx.get("contracts", [])) | {
                        "0xaaaa00000000000000000000000000000000000a", "0xbbbb00000000000000000000000000000000000b",
                        "0xcccc00000000000000000000000000000000000c", "0x0000000000085d4780b73119b644ae5ecd22b376",
                        "0xb650eb28d35691dd1bd481325d40e65273844f9b"}})

        def out(suffix, obj):
            p = os.path.join(HERE, name + suffix)
            if isinstance(obj, str):
                open(p, "w").write(obj)
            else:
                json.dump(obj, open(p, "w"), indent=1)

        tree = None
        try:
            tree = PG.VmtraceParserGlobal().parseLogsGlobal(None, meta["hash"], trace)
            out(".py_tree.json", tree.to_dict())
            out(".py_ase.txt", tree.visualizeASE())
        except BaseException as e:  # sys.exit included
            out(".py_tree.json", {"python_error": repr(e)})
        if tree is not None and len(trace["structLogs"]) >= 2 and "status" not in tree.info:
            try:
                tree.decodeABIStorage(trace["structLogs"])
                out(".py_decoded.json", tree.to_dict())
                out(".py_ase_decoded.txt", tree.visualizeASE_decoded())
            except BaseException as e:
                out(".py_decoded.json", {"python_error": repr(e)})
        local = ctx.get("local_contract")
        if local:
            try:
                t = PL.VmtraceParser().parseLogs(local, meta["hash"], trace)
                out(".py_local.json", t.to_dict())
            except BaseException as e:
                out(".py_local.json", {"python_error": repr(e)})
        print(name, "done")


if __name__ == "__main__":
    import io, contextlib
    main()
