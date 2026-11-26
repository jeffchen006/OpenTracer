#!/usr/bin/env python3
"""Golden-file generator for ot-invariants.

Runs the original Python constraintPackage functions on synthetic inputs and
saves, for every case `cases/<name>.json`:
  cases/<name>.txt     exact stdout
  cases/<name>.status  "ok" | "exit\\n<str(code)>" | "exception\\n<ClassName>"
plus `pyops.json` (values with their repr and pprint output, int true
division, float repr) and `numpy.json` (np.mean / np.std bit patterns).

External services are stubbed via sys.modules injection; each case carries
its service data under "services" (same keys as ot_invariants::JsonServices).

Usage: python gen.py [PATH_TO_PYTHON_LEGACY_CHECKOUT]
       (default: $OT_LEGACY). Needs numpy. Run with `python -I`.
"""
import ast, contextlib, importlib, io, json, os, random, struct, sys, types, pprint

HERE = os.path.dirname(os.path.abspath(__file__))
LEGACY = sys.argv[1] if len(sys.argv) > 1 else os.environ["OT_LEGACY"]
CASES = os.path.join(HERE, "cases")

# ------------------------------------------------------------------ stubs
class Svc:
    data = {}

def lk(table, key):
    return Svc.data[table][key]

def mod(name, **attrs):
    m = types.ModuleType(name)
    m.__dict__.update(attrs)
    sys.modules[name] = m
    return m

class CrawlEtherscan:
    def Contract2ABI(self, c): return lk("abi", c)

class CrawlQuickNode:
    def Tx2Details(self, tx): return lk("tx_details", tx)
    def Tx2Block(self, tx): return lk("tx_block", tx)
    def TokenBalanceOf(self, token, account, block): return lk("token_balance", f"{token}|{account}|{block}")

class Analyzer:
    def contract2funcSigMap(self, c): return lk("func_sig_map", c)

class decoder:
    def __getattr__(self, n):
        if n == "type2length" and "type_length" in Svc.data:
            return lambda t: lk("type_length", t)
        raise AttributeError(f"'decoder' object has no attribute '{n}'")

class TT:
    def __init__(self, d):
        self.info = d["info"]
        self.internalCalls = [TT(c) for c in d["internalCalls"]]

def readDataSource(path, contract=None, tx=None):
    rel = os.path.relpath(path, os.path.join(LEGACY, "constraintPackage"))
    return Svc.data.get("data_source", {}).get(rel, [])

def readSplitedTraceTree(script_dir, contract, tx):
    raw = Svc.data.get("trace_tree", {}).get(f"{contract}|{tx}", [])
    return [[TT(t) for t in obj] for obj in raw]

def proxy_map():
    src = open(os.path.join(LEGACY, "parserPackage", "parser.py")).read()
    for n in ast.parse(src).body:
        if isinstance(n, ast.Assign) and getattr(n.targets[0], "id", None) == "proxyMap":
            return ast.literal_eval(n.value)
    raise RuntimeError("proxyMap not found")

for pkg in ["parserPackage", "trackerPackage", "fetchPackage", "crawlPackage", "utilsPackage", "staticAnalyzer"]:
    m = mod(pkg); m.__path__ = []
mod("parserPackage.locator")
mod("parserPackage.parser", proxyMap=proxy_map())
# real decoder.py star-exports CrawlEtherscan / CrawlQuickNode / Analyzer
mod("parserPackage.decoder", decoder=decoder, CrawlEtherscan=CrawlEtherscan, CrawlQuickNode=CrawlQuickNode,
    Analyzer=Analyzer)
mod("trackerPackage.dataSource")
mod("fetchPackage.fetchTrace", fetcher=object)
mod("crawlPackage.crawlQuicknode", CrawlQuickNode=CrawlQuickNode)
mod("crawlPackage.crawlEtherscan", CrawlEtherscan=CrawlEtherscan)
mod("utilsPackage.compressor", readDataSource=readDataSource, readSplitedTraceTree=readSplitedTraceTree)
mod("staticAnalyzer.analyzer", Analyzer=Analyzer)
mod("toml", load=lambda path: {})
sys.path.insert(0, LEGACY)

MODS = {n: importlib.import_module("constraintPackage." + n) for n in [
    "accessControlInfer", "dataFlowInfer", "gasControlInfer", "moneyFlowInfer",
    "oracleControl", "reentrancyInfer", "specialStorage", "timeLockInfer"]}

class FakePath:
    @staticmethod
    def exists(p):
        oc = MODS["oracleControl"]
        return any(p == oc.SCRIPT_DIR + "/../cache/" + c + "_SplitedTraceTree" for c in Svc.data.get("exists", []))

class FakeOs:
    path = FakePath

class FilterTx:
    def contract2Category(self, c): return lk("category", c)
    def contract2ExploitTx(self, c): return lk("exploit_tx", c)

def categoryContract2Paths(category, contract): return lk("paths", contract)
def printFPMap(inv, fp, benchmark): print(fp)

def conv_ds(d):
    if not isinstance(d, dict): return d
    out = {}
    for k, v in d.items():
        if k == "sources" and isinstance(v, list):
            v = [tuple(s) if isinstance(s, list) else s for s in v]
        elif k == "children" and isinstance(v, list):
            v = [conv_ds(c) if isinstance(c, dict) else c for c in v]
        out[k] = v
    return out

def conv_list(lst):
    if not isinstance(lst, list): return lst
    return [[e[0], conv_ds(e[1])] + e[2:] if isinstance(e, list) and len(e) >= 2 else e for e in lst]

def conv_table(t):
    if not isinstance(t, list): return t
    return [[r[0], conv_list(r[1])] + r[2:] if isinstance(r, list) and len(r) >= 2 else r for r in t]

def run_case(case):
    Svc.data = case.get("services", {})
    m = MODS[case["module"]]
    if case["module"] == "oracleControl":
        m.os = FakeOs
        for name, flag, obj in [("FilterTx", "filter_tx", FilterTx),
                                ("categoryContract2Paths", "filter_tx", categoryContract2Paths),
                                ("printFPMap", "print_fp_map", printFPMap)]:
            if Svc.data.get(flag):
                setattr(m, name, obj)
            elif hasattr(m, name):
                delattr(m, name)
    args = json.loads(json.dumps(case["args"]))
    if case["func"] in ("inferDataFlows", "inferMoneyFlows"):
        args[0] = conv_table(args[0])
    if case["func"] == "precheck":
        args[0] = conv_list(args[0])
    buf = io.StringIO()
    status = "ok"
    with contextlib.redirect_stdout(buf):
        try:
            getattr(m, case["func"])(*args)
        except SystemExit as e:
            status = "exit\n" + str(e.code)
        except Exception as e:
            status = "exception\n" + type(e).__name__
            if os.environ.get("GEN_DEBUG"):
                import traceback
                traceback.print_exc(file=sys.stderr)
    return buf.getvalue(), status

# --------------------------------------------------------------- builders
def addr(i): return "0x" + format(0xabc0000000000000000000000000000000000000 + i * 0x1111, "040x")
def txh(i): return "0x" + format(i, "064x")
def fn(name, sm="nonpayable", inputs=()):
    return {"type": "function", "name": name, "stateMutability": sm,
            "inputs": [{"name": f"a{k}", "type": t} for k, t in enumerate(inputs)]}
ABI = [fn("deposit", inputs=["uint256"]), fn("withdraw", inputs=["address", "uint256"]), fn("balanceOf", "view"),
       fn("version", "pure"), {"type": "event", "name": "Transfer"}, fn("withdrawTo", inputs=["address", "uint256"])]

CASES_DEF = {}
def case(name, module, func, args, services):
    CASES_DEF[name] = {"module": module, "func": func, "args": args, "services": services}

C1 = addr(1)
PROXY = "0xf0358e8c3cd5fa238a29301d0bea3d63a17bedbe"
IMPL = "0x9b3be0cc5dd26fd0254088d03d8206792715588b"

# gas control
def gcall(name, sel, gas, gas_end, **kw):
    d = {"name": name, "Selector": sel, "gas": gas, "gasEnd": gas_end}
    d.update(kw); return d
gas_txs = []
for i in range(6):
    calls = [gcall("deposit", "0xb6b55f25", 300000 + 1000 * i, 250000 - 333 * i),
             gcall("balanceOf", "0x70a08231", 5000, 4000)]
    if i % 2: calls.append(gcall("fallback", "0x2E1A7D4D", 90000 + i, 80000))
    if i == 3: calls.append({"name": "withdraw", "Selector": "0x00f714ce"})
    if i == 4: calls.append({"name": "withdraw", "Selector": "0x00f714ce", "gas": 7})
    if i == 5: calls.append({"Selector": "0xdeadbeef", "gas": 10 ** 20, "gasEnd": 1})
    gas_txs.append([txh(i), [calls]])
SVC_GAS = {"abi": {C1: ABI, IMPL: ABI}, "func_sig_map": {C1: {"0x2e1a7d4d": ["withdraw", ["uint256"], [], False]}}}
case("gas_basic", "gasControlInfer", "inferGasControl", [[[C1, gas_txs]]], SVC_GAS)
case("gas_proxy_single", "gasControlInfer", "inferGasControl",
     [[[PROXY, [[txh(9), [[gcall("withdraw", "0x00f714ce", 1, 0)]]]]], [C1, gas_txs[:2]]]], SVC_GAS)
case("gas_two_calls_exit", "gasControlInfer", "inferGasControl",
     [[[C1, [[txh(1), [[gcall("deposit", "0x1", 1, 0)], []]]]]]], SVC_GAS)
case("gas_type_error", "gasControlInfer", "inferGasControl",
     [[[C1, [[txh(1), [[gcall("deposit", "0x1", "0x10", 3)]]]]]]], SVC_GAS)
case("gas_missing_abi", "gasControlInfer", "inferGasControl", [[[addr(77), []]]], SVC_GAS)

# access control
def acall(name, sender, sel="0x12345678", **kw):
    d = {"name": name, "msg.sender": sender, "Selector": sel}; d.update(kw); return d
acc_txs, details = [], {}
for i in range(8):
    o = addr(100 + i % 3).upper().replace("0X", "0x")
    details[txh(i)] = {"from": o}
    calls = [acall("deposit", addr(100 + i % 3)),
             acall("withdraw", addr(200 + i)),
             acall("withdrawTo", addr(300)),
             acall("balanceOf", addr(1)),
             {"msg.sender": addr(5), "type": "staticcall"},
             {"msg.sender": addr(5), "type": "delegatecall", "structLogsStart": 10, "structLogsEnd": 25}]
    if i == 2: calls.append(acall("fallback", addr(300), "0xABCDEF01"))
    acc_txs.append([txh(i), [calls]])
SVC_ACC = {"abi": {C1: ABI}, "tx_details": details,
           "func_sig_map": {C1: {"0xabcdef01": ["withdrawTo", [], [], False]}}}
case("access_basic", "accessControlInfer", "inferAccessControl", [[[C1, acc_txs]]], SVC_ACC)
case("access_name_empty", "accessControlInfer", "inferAccessControl",
     [[[C1, acc_txs[:2] + [[txh(3), [[{"msg.sender": addr(5), "type": "call"}]]]]]]], SVC_ACC)
case("access_two_calls", "accessControlInfer", "inferAccessControl", [[[C1, [[txh(0), [[], []]]]]]], SVC_ACC)

# time locks
tl_txs, tl_blocks, tl_details = [], {}, {}
plan = [("deposit", 100), ("withdrawTo", 100), ("deposit", 105), ("deposit", 120), ("withdraw", 121),
        ("withdrawTo", 140), ("withdraw", 170), ("balanceOf", 171)]
for i, (f, b) in enumerate(plan):
    tl_blocks[txh(i)] = b
    tl_details[txh(i)] = {"from": addr(50 + (i % 2)).upper().replace("0X", "0x")}
    tl_txs.append([txh(i), [[{"name": f, "msg.sender": addr(50), "Selector": "0x1"}]]])
SVC_TL = {"abi": {C1: ABI}, "tx_details": tl_details, "tx_block": tl_blocks}
case("timelock_basic", "timeLockInfer", "inferTimeLocks", [[[C1, tl_txs]], ["deposit"], ["withdrawTo", "withdraw"]], SVC_TL)
case("timelock_no_funcs", "timeLockInfer", "inferTimeLocks", [[[C1, tl_txs]], [], ["withdrawTo"]], SVC_TL)
case("timelock_overlap", "timeLockInfer", "inferTimeLocks", [[[C1, tl_txs]], ["deposit"], ["deposit"]], SVC_TL)
dup = [[txh(i), [[{"name": "checkSameSenderBlock", "msg.sender": addr(50)}]]] for i in range(2)]
case("timelock_dup_key", "timeLockInfer", "inferTimeLocks",
     [[[C1, dup]], ["deposit"], ["withdraw"]],
     {"abi": {C1: ABI}, "tx_details": {txh(0): {"from": addr(1)}, txh(1): {"from": addr(1)}}, "tx_block": {txh(0): 1, txh(1): 9}})

# re-entrancy
def rcall(name, s, e): return {"name": name, "structLogsStart": s, "structLogsEnd": e}
re_txs = [[txh(1), [[rcall("deposit", 0, 100), rcall("balanceOf", 3, 5), rcall("withdraw", 10, 50)]]],
          [txh(1), [[rcall("withdraw", 10, 50)]]],
          [txh(2), [[rcall("deposit", 0, 10), rcall("deposit", 20, 30)]]]]
case("reentrancy_nested", "reentrancyInfer", "inferReentrancy", [[[C1, re_txs]], ["deposit"], ["withdraw"]], {})
case("reentrancy_flat", "reentrancyInfer", "inferReentrancy", [[[C1, re_txs[2:]]], ["deposit"], []], {})
case("reentrancy_empty", "reentrancyInfer", "inferReentrancy", [[[C1, re_txs]], [], []], {})
case("reentrancy_missing_key", "reentrancyInfer", "inferReentrancy",
     [[[C1, [[txh(1), [[{"name": "deposit"}]]]]]], ["deposit"], []], {})

# special storage
CB1 = "0x5e181bdde2fa8af7265cb3124735e9a13779c021"
ss_txs = [[txh(i), [[{"addr": CB1, "sstore": [["0xd", hex(10 ** 24 + i * 7), 5], ["0xb", 1000 - i, 6],
                                              ["0xc", "0x5", 7], ["0x1234567890", "0x1", 8]]},
                     {"addr": addr(9), "proxy": "0xd77e28a1b9a9cfe1fc2eee70e391c05d25853cbf",
                      "sstore": [["0x11", "0x" + "f" * 64, 9]] if i == 0 else []},
                     {"addr": addr(9)}]]] for i in range(4)]
SVC_SS = {"abi": {CB1: ABI, addr(3): ABI}}
case("special_storage_basic", "specialStorage", "inferSpecialStorage",
     [[[CB1, [ss_txs[1], ss_txs[2], ss_txs[3]]]]], SVC_SS)
case("special_storage_dup_tag", "specialStorage", "inferSpecialStorage", [[[CB1, ss_txs]]], SVC_SS)
case("special_storage_two_calls", "specialStorage", "inferSpecialStorage", [[[addr(3), [[txh(1), []]]]]], SVC_SS)

# money flow
TOKEN, ORIG = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", addr(42)
def ds(sources, md, children=None):
    return {"sources": sources, "children": children if children is not None else [None] * len(sources), "metaData": md}
mf, mf_blocks, mf_bal = [], {}, {}
amounts = [10 ** 21, 5 * 10 ** 20, 3, 2 ** 70 + 1, 77, 10 ** 18]
for i, a in enumerate(amounts):
    tx = txh(100 + i); mf_blocks[tx] = 1000 + i // 2
    md = {"targetFunc": "deposit" if i % 2 == 0 else "withdraw", "targetFuncType": "deposit" if i % 2 == 0 else "withdraw",
          "pc": 1000 + (i % 3), "value": hex(a) if i % 2 else a}
    if i == 1: md["sstore"] = ["transferFrom", ["0x1", "0x0"], ["0x2", hex(10 ** 22)]]
    if i == 3: md["sstore"] = ["transfer", ["0x1", hex(10 ** 22)], ["0x2", "0x9"]]
    mf.append([tx, ds([["msg.data", 4, 36, a, 77]], md)])
mf.append([txh(200), ds(["msg.value"], {"targetFunc": "mint", "targetFuncType": "deposit", "msg.value": "0x64"})])
mf.append([txh(201), ds(["msg.value"], {"targetFunc": "mint", "targetFuncType": "deposit", "msg.value": 5})])
mf.append(["0x30fd944ddd5a68a9ab05048a243b852daf5f707e0448696b172cea89e757f4e5", ds([], {})])
mf_blocks[txh(200)] = 1002; mf_blocks[txh(201)] = 1002
mf_bal[f"{TOKEN}|{ORIG}|999"] = 10 ** 23
SVC_MF = {"abi": {C1: ABI}, "tx_block": mf_blocks, "token_balance": mf_bal}
case("money_flow_basic", "moneyFlowInfer", "inferMoneyFlows", [[[C1, mf]], ORIG, TOKEN], SVC_MF)
bad_bal = dict(mf_bal); bad_bal[f"{TOKEN}|{ORIG}|1001"] = 1
case("money_flow_balance_mismatch", "moneyFlowInfer", "inferMoneyFlows", [[[C1, mf]], ORIG, TOKEN],
     {**SVC_MF, "token_balance": bad_bal, "tx_block": {**mf_blocks, txh(102): 1005}})
case("money_flow_bad_type", "moneyFlowInfer", "inferMoneyFlows",
     [[[C1, [[txh(100), ds([["msg.data", 4, 36, 1, 2]], {"targetFunc": "f", "targetFuncType": "borrow", "pc": 1, "value": 3})]]]], ORIG, TOKEN], SVC_MF)
case("money_flow_no_amount", "moneyFlowInfer", "inferMoneyFlows",
     [[[C1, [[txh(100), ds([["CALLER", 5]], {"targetFunc": "f", "targetFuncType": "deposit", "pc": 1})]]]], ORIG, TOKEN], SVC_MF)

# data flow
BZX = "0x85ca13d8496b2d22d6518faeb524911e096dd7e0"
DABI = [fn("deposit", inputs=["uint256"]), fn("withdraw", inputs=["address", "uint256"]),
        fn("swap", inputs=["address", "address", "uint256[]", "uint256"])]
def dmd(func, typ="withdraw", **kw):
    d = {"targetFunc": func, "targetFuncType": typ, "pc": 10, "msg.sender": addr(1), "tx.origin": addr(2)}; d.update(kw); return d
df = []
for i in range(5):
    srcs = [["msg.data", 4, 36, addr(7) if False else 1000 * (i + 1), 300],
            ["msg.data", 36, 68, 3 ** (40 + i), 301],
            [BZX, "SLOAD", "0x" + "0" * 62 + "1b", hex(10 ** 20 + i), 400],
            ["SELFBALANCE", hex(5 + i), 500], ["BALANCE", 9 - i, 501], ["CALLER", 3],
            {"name": "totalSupply", "outputs": [10 ** 6 + i], "pc": 600, "outputTypes": ["uint256"], "addr": addr(8), "inputs": []},
            {"name": "getReserves", "outputs": [i], "pc": 601, "outputTypes": ["uint112"], "addr": addr(8), "inputs": []},
            "random"]
    df.append([txh(300 + i), ds(srcs, dmd("withdraw"))])
df.append([txh(399), ds([["msg.data", 4, 36, 0, 302], ["msg.data", 36, 68, 7, 303]],
                       dmd("swap", "deposit"))])
df.append(["0x30fd944ddd5a68a9ab05048a243b852daf5f707e0448696b172cea89e757f4e5", ds([], {})])
SVC_DF = {"abi": {BZX: DABI, C1: DABI}, "type_length": {"uint256": 32, "address": 32, "uint256[]": 32}}
case("data_flow_basic", "dataFlowInfer", "inferDataFlows", [[[BZX, df]], [], ["withdraw"]], SVC_DF)
mp = [[txh(500 + i), ds([[BZX, "Mapping", "0" * 62 + "19", "CALLER", hex(10 ** 18 * (i + 1)), 700]], dmd("borrow"))]
      for i in range(3)]
case("data_flow_mapping", "dataFlowInfer", "inferDataFlows", [[[BZX, mp]], [], []], SVC_DF)
cv = [[txh(600 + i), ds(["msg.value"], {"targetFunc": "mint", "targetFuncType": "deposit", "msg.value": hex(5 + i)})]
      for i in range(3)]
case("data_flow_callvalue", "dataFlowInfer", "inferDataFlows", [[[C1, cv]], [], []], SVC_DF)
case("data_flow_no_type2length", "dataFlowInfer", "inferDataFlows", [[[BZX, df[:1]]], [], []],
     {"abi": {BZX: DABI}})
case("data_flow_todebug", "dataFlowInfer", "inferDataFlows",
     [[[BZX, [[txh(1), ds([[addr(4), "SLOAD", "0x" + "a" * 64, 1]], dmd("withdraw"))]]]], [], []], SVC_DF)
case("data_flow_rari_logs", "dataFlowInfer", "inferDataFlows",
     [[[C1, [[txh(1), ds([["0x67db14e73c2dce786b5bbbfa4d010deab4bbfcf9", "SLOAD", "0x77", 1]], dmd("withdraw"))]]]], [], []], SVC_DF)
case("data_flow_child", "dataFlowInfer", "inferDataFlows",
     [[[C1, [[txh(1), ds(["msg.value"], dmd("withdraw"), [ds([], {})])]]]], [], []], SVC_DF)
case("data_flow_unknown_tuple", "dataFlowInfer", "inferDataFlows",
     [[[C1, [[txh(1), ds([["TIMESTAMP", 5, 6]], dmd("withdraw"))]]]], [], []], SVC_DF)
case("precheck_ok", "dataFlowInfer", "precheck",
     [[[txh(1), ds(["msg.value", "CALLER", ["x", 1], {"addr": "0xa", "name": "f", "inputs": [1, "b"]}], dmd("f"))]]], {})
case("precheck_children", "dataFlowInfer", "precheck", [[[txh(1), ds(["msg.value"], dmd("f"), [{"a": 1}])]]], {})

# oracle control
CB = "0x5E181bDde2fA8af7265CB3124735E9a13779c021"
O1, O2 = "0x833e440332caa07597a5116fbb6163f0e15f743d", "0x9e30a82e98c17650b4e4ce6c45a9779349073b35"
def tree(info, kids=()): return {"info": info, "internalCalls": list(kids)}
def oc(a, arg, v): return tree({"addr": a.upper().replace("0X", "0x"), "name": "getUnderlyingPrice",
                                 "Decoded calldata": [arg], "Decoded returnvalue types": ["uint256"], "Decoded returnvalue": [v]})
otx = [txh(700 + i) for i in range(8)]
prices = [10 ** 18, 11 * 10 ** 17, 9 * 10 ** 17, 10 ** 18 + 1, 5 * 10 ** 18, 10 ** 18, 3, 10 ** 30]
tt = {}
for i, t in enumerate(otx):
    kids = [oc(O1, "0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f", prices[i]),
            oc(O2, "0x5e181bdde2fa8af7265cb3124735e9a13779c021", prices[i] + i),
            oc(O1, "0xdead", 1)]
    if i == 2: kids.append(tree({"addr": O1, "name": "getUnderlyingPrice", "Decoded calldata": ["0xa80e737ded94e8d2483ec8d2e52892d9eb94cf1f", 1]}))
    tt[f"{CB}|{t}"] = [[tree({"name": "borrow", "addr": CB}, [tree({"name": "x", "addr": addr(1)}, kids)]),
                        tree({"name": "repay", "addr": CB}, kids[:1])]]
tt[f"{CB}|{otx[1]}"] = [[]]
WARP = "0x6046c3Ab74e6cE761d218B9117d5c63200f4b406"
SVC_OR = {"filter_tx": True, "print_fp_map": True, "category": {CB: "lending", WARP: "lending"},
          "paths": {CB: [[t.upper().replace("0X", "0x") for t in otx], None], WARP: [[], None]},
          "exploit_tx": {CB: otx[6].upper().replace("0X", "0x"), WARP: txh(1)}, "exists": [CB],
          "data_source": {"cache/trainingSet/CheeseBank_1.pickle": [otx[:4]],
                          "cache/testingSet/CheeseBank_1.pickle": [otx[4:]]},
          "trace_tree": tt}
case("oracle_basic", "oracleControl", "inferOracleRange", [["CheeseBank_1", "Warp"]], SVC_OR)
case("oracle_no_filtertx", "oracleControl", "inferOracleRange", [["CheeseBank_1"]], {})
case("oracle_no_printfpmap", "oracleControl", "inferOracleRange", [["CheeseBank_1"]], {**SVC_OR, "print_fp_map": False})
case("oracle_not_exist", "oracleControl", "inferOracleRange", [["CheeseBank_1"]], {**SVC_OR, "exists": []})
case("oracle_unknown_benchmark", "oracleControl", "inferOracleRange", [["NoSuch"]], SVC_OR)

# ------------------------------------------------------------ pyops / numpy
def enc(o):
    if o is None: return ["n"]
    if isinstance(o, bool): return ["b", o]
    if isinstance(o, int): return ["i", str(o)]
    if isinstance(o, float): return ["f", struct.pack(">d", o).hex()]
    if isinstance(o, str): return ["s", o]
    if isinstance(o, list): return ["l", [enc(x) for x in o]]
    if isinstance(o, tuple): return ["t", [enc(x) for x in o]]
    if isinstance(o, dict): return ["d", [[enc(k), enc(v)] for k, v in o.items()]]
    raise TypeError(o)

def pyops():
    rnd = random.Random(7)
    def rv(depth):
        k = rnd.randrange(10 if depth < 3 else 6)
        if k == 0: return rnd.choice([None, True, False])
        if k == 1: return rnd.choice([0, -1, 7, 2 ** 64 + 3, -(10 ** 30), rnd.randrange(10 ** 12)])
        if k == 2: return rnd.choice([0.1, 1e-05, 1.0, -0.0, 1e16, 1.5e300, 123456.789, rnd.random(), float(rnd.randrange(10 ** 6))])
        if k in (3, 4, 5):
            w = ["alpha", "beta gamma", "0x" + "ab" * 20, "it's", 'say "hi"', "tab\there", "line\nbreak", "",
                 "word " * rnd.randrange(1, 30), "x" * rnd.randrange(60, 120)]
            return rnd.choice(w)
        if k == 6: return [rv(depth + 1) for _ in range(rnd.randrange(0, 6))]
        if k == 7: return tuple(rv(depth + 1) for _ in range(rnd.randrange(0, 4)))
        keys = lambda: rnd.choice(["k" + str(rnd.randrange(30)), rnd.randrange(-5, 50), "0x" + format(rnd.randrange(16 ** 40), "040x")])
        return {keys(): rv(depth + 1) for _ in range(rnd.randrange(0, 6))}
    vals = [rv(0) for _ in range(120)]
    vals += [{"z": 1, 3: 2, None: 0, (1, 2): "t"}, ("single",), (), [], {}, "a b " * 50,
             {"func": {"require(gasStart <= constant)": 10 ** 20, "require(gasStart - gasEnd <= constant)": 12345}}]
    lines, cases = [], []
    for v in vals:
        entry = {"value": enc(v), "repr": repr(v), "pformat": []}
        for ind in (1, 2, 4):
            for wid in (20, 40, 80):
                entry["pformat"].append([ind, wid, pprint.PrettyPrinter(indent=ind, width=wid).pformat(v)])
        cases.append(entry)
    divs = []
    for _ in range(300):
        a = rnd.choice([rnd.randrange(-10 ** 40, 10 ** 40), rnd.randrange(1, 10 ** 6), rnd.randrange(2 ** 60), 0])
        b = rnd.choice([rnd.randrange(1, 10 ** 40), rnd.randrange(1, 10 ** 3), -rnd.randrange(1, 2 ** 70)])
        divs.append([str(a), str(b), struct.pack(">d", a / b).hex()])
    floats = [[struct.pack(">d", f).hex(), repr(f)] for f in
              [0.1, 1e-05, 1.0, 1e16, 1e15, 123456789012345.6, 1.5e-7, 2.5e+300, 5e-324, -0.0, 0.0001, 1e22, 3.0e-5]
              + [rnd.uniform(-1, 1) * 10 ** rnd.randrange(-20, 25) for _ in range(200)]]
    return {"values": cases, "truediv": divs, "float_repr": floats}

def numpy_cases():
    import numpy as np
    rnd = random.Random(11)
    arrays = [[0.1, 0.2, 0.3], [0.1] * 1000, [1e-05] * 7, list(range(1, 9)), [0.1 * i for i in range(129)],
              [rnd.random() for _ in range(257)], [rnd.uniform(-1e6, 1e6) for _ in range(1003)],
              [1e300, -1e300, 1.0, 3.0] * 40, [0.1, 1e-16, 1e16, -1e16] * 70, [2 / 3]]
    for n in [1, 7, 8, 9, 15, 16, 17, 127, 128, 129, 200, 255, 256, 257, 511, 1024, 5000]:
        arrays.append([rnd.choice([0.1, 0.7, 1e-5, rnd.random(), rnd.uniform(0, 1e-3)]) for _ in range(n)])
    out = []
    for a in arrays:
        x = np.array(a)
        out.append({"data": [struct.pack(">d", v).hex() for v in a],
                    "mean": struct.pack(">d", float(np.mean(x))).hex(),
                    "std": struct.pack(">d", float(np.std(x))).hex()})
    return out

def main():
    os.makedirs(CASES, exist_ok=True)
    for name, c in sorted(CASES_DEF.items()):
        out, status = run_case(c)
        with open(os.path.join(CASES, name + ".json"), "w") as f:
            json.dump(c, f, indent=1)
        with open(os.path.join(CASES, name + ".txt"), "w") as f:
            f.write(out)
        with open(os.path.join(CASES, name + ".status"), "w") as f:
            f.write(status)
        print(name + ": " + status.replace("\n", " "), file=sys.stderr)
    with open(os.path.join(HERE, "pyops.json"), "w") as f:
        json.dump(pyops(), f)
    with open(os.path.join(HERE, "numpy.json"), "w") as f:
        json.dump(numpy_cases(), f)

if __name__ == "__main__":
    main()
