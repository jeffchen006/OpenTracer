"""Generate golden data-source fixtures for ot-tracker.

Run:  python gen.py <python-legacy checkout>
It builds random but valid struct-log programs with a tiny EVM simulator,
runs the ORIGINAL Python trackerPackage.tracker on them, and writes
case_*.json = {"quirks": bool, "steps": [...], "expected": [...]}.
`cargo test -p ot-tracker` only reads these files.
"""
import json, os, random, sys, types

legacy = sys.argv[1]
sys.path.insert(0, legacy)

# ---- stubs for modules that need network / heavy deps ----
def stub(name, **attrs):
    m = types.ModuleType(name)
    m.__dict__.update(attrs)
    sys.modules[name] = m
class decoder:
    def extractMemory(self, memoryList, offset, length):
        w = ''.join(x.removeprefix("0x") for x in memoryList)
        o = int(offset, 16) * 2; l = int(length, 16) * 2
        return w[o:o + l]
class Analyzer:
    def isVyper(self, c): return False
    def contract2storageMapping(self, c): return None
stub("utilsPackage"); stub("utilsPackage.compressor", writeCompressedJson=None, readCompressedJson=None)
stub("parserPackage"); stub("parserPackage.decoder", decoder=decoder)
stub("staticAnalyzer"); stub("staticAnalyzer.analyzer", Analyzer=Analyzer)
from trackerPackage.tracker import tracker  # noqa: E402

M = (1 << 256) - 1
CALLER = 0x3882a1e71636c4d5896af656793cb358e6e9713f
ORIGIN = 0x00a0b86991c6218b36c1d19d4a2e9eb0ce3606eb
ADDRESS = 0x5ade7ae8660293f2ebfcefaba91d141d72d221e8
MASKS = [
    (1 << 160) - 1, 0xff, 0xffffffff, M,
    0xffffffff << 224, M ^ 0xff, M ^ (((1 << 96) - 1) << 56), M ^ (((1 << 40) - 1) << 16),
    M ^ 0xff00, ((1 << 96) - 1) << 160, M ^ (((1 << 96) - 1) << 152), M ^ (0xffff << 80), 0x1234,
]

class Sim:
    def __init__(s, rnd, calldata):
        s.r = rnd; s.st = []; s.mem = bytearray(); s.pc = 0; s.cd = calldata; s.steps = []
        s.last_hash = None
    def memwords(s):
        while len(s.mem) % 32: s.mem.append(0)
        return [s.mem[i:i + 32].hex() for i in range(0, len(s.mem), 32)]
    def mw(s, o, b):
        if o + len(b) > len(s.mem): s.mem.extend(b"\0" * (o + len(b) - len(s.mem)))
        s.mem[o:o + len(b)] = b
        s.memwords()
    def mr(s, o, l):
        if o + l > len(s.mem): s.mw(o + l, b"")
        return bytes(s.mem[o:o + l]) + b"\0" * max(0, o + l - len(s.mem))
    def emit(s, op, call_info=None):
        s.steps.append({"sl": {"pc": s.pc, "op": op, "gas": 100000 - len(s.steps), "gasCost": 3, "depth": 1,
                               "stack": [hex(x) for x in s.st], "memory": s.memwords()}, "call_info": call_info})
        s.pc += 1
    def push(s, v):
        s.emit("PUSH%d" % max(1, (v.bit_length() + 7) // 8) if v else "PUSH1"); s.st.append(v & M)
    def op(s, name, call_info=None):
        s.emit(name, call_info)
        st, r = s.st, s.r
        pop = lambda: st.pop()
        if name.startswith("DUP"): st.append(st[-int(name[3:])]); return
        if name.startswith("SWAP"):
            n = int(name[4:]); st[-1], st[-n - 1] = st[-n - 1], st[-1]; return
        if name.startswith("LOG"):
            for _ in range(int(name[3:]) + 2): pop()
            return
        if name in ("ADD", "SUB", "MUL", "DIV", "AND", "OR", "XOR", "LT", "GT", "EQ", "SHL", "SHR", "BYTE", "SAR", "MOD", "EXP"):
            a, b = pop(), pop()
            v = {"ADD": a + b, "SUB": a - b, "MUL": a * b, "DIV": a // b if b else 0, "AND": a & b, "OR": a | b,
                 "XOR": a ^ b, "LT": int(a < b), "GT": int(a > b), "EQ": int(a == b), "SHL": b << a if a < 256 else 0,
                 "SHR": b >> a if a < 256 else 0, "BYTE": (b >> (8 * (31 - a))) & 0xff if a < 32 else 0,
                 "SAR": b >> min(a, 255), "MOD": a % b if b else 0, "EXP": pow(a, b, 1 << 256)}[name]
            st.append(v & M); return
        if name in ("ISZERO", "NOT"):
            a = pop(); st.append(int(a == 0) if name == "ISZERO" else a ^ M); return
        if name == "ADDMOD": a, b, c = pop(), pop(), pop(); st.append((a + b) % c if c else 0); return
        if name == "CALLDATALOAD":
            i = pop(); st.append(int.from_bytes((s.cd + b"\0" * 64)[i:i + 32], "big")); return
        if name == "CALLDATACOPY":
            d, o, l = pop(), pop(), pop(); s.mw(d, (s.cd + b"\0" * 128)[o:o + l]); return
        if name == "CODECOPY":
            d, o, l = pop(), pop(), pop(); s.mw(d, bytes(r.randrange(256) for _ in range(l))); return
        if name == "RETURNDATACOPY":
            d, o, l = pop(), pop(), pop(); s.mw(d, bytes(r.randrange(256) for _ in range(l))); return
        if name == "MLOAD": o = pop(); st.append(int.from_bytes(s.mr(o, 32), "big")); return
        if name == "MSTORE": o, v = pop(), pop(); s.mw(o, v.to_bytes(32, "big")); return
        if name == "MSTORE8": o, v = pop(), pop(); s.mw(o, bytes([v & 0xff])); return
        if name == "KECCAK256":
            o, l = pop(), pop(); s.mr(o, l); h = r.getrandbits(256); s.last_hash = h; st.append(h); return
        if name == "SLOAD": pop(); st.append(r.choice([0, 1, r.getrandbits(128)])); return
        if name == "SSTORE": pop(); pop(); return
        if name == "POP" or name == "JUMP": pop(); return
        if name == "JUMPI": pop(); pop(); return
        if name == "JUMPDEST": return
        if name in ("EXTCODESIZE", "EXTCODEHASH", "BLOCKHASH", "BALANCE"):
            if name != "BALANCE": pop()
            else: pop()
            st.append(r.getrandbits(64)); return
        env = {"CALLER": CALLER, "ORIGIN": ORIGIN, "ADDRESS": ADDRESS, "TIMESTAMP": 1700000000, "NUMBER": 18000000,
               "CALLVALUE": 0, "GAS": 99000, "PC": s.pc - 1, "CALLDATASIZE": len(s.cd), "RETURNDATASIZE": 32,
               "SELFBALANCE": 10 ** 18}
        if name in env: st.append(env[name]); return
        if name in ("CALL", "STATICCALL"):
            for _ in range(7 if name == "CALL" else 6): pop()
            st.append(1); return
        raise Exception(name)

def program(seed):
    r = random.Random(seed)
    cd = bytes.fromhex("a9059cbb") + CALLER.to_bytes(32, "big") + r.getrandbits(256).to_bytes(32, "big")
    s = Sim(r, cd)
    s.mw(0, b"\0" * 0x140)
    quirks = seed % 3 == 0
    have_ret = False
    for _ in range(r.randrange(40, 110)):
        n = len(s.st)
        k = r.random()
        if k < 0.10 or n < 3:
            s.push(r.choice([0, 4, 0x20, 0x24, 0x40, r.getrandbits(32), r.getrandbits(160)]))
        elif k < 0.16:
            s.op(r.choice(["CALLER", "ORIGIN", "ADDRESS", "TIMESTAMP", "NUMBER", "CALLVALUE", "GAS", "PC",
                           "CALLDATASIZE", "SELFBALANCE"]))
        elif k < 0.22:
            s.push(r.choice([4, 0x24, 0x44, 0])); s.op("CALLDATALOAD")
        elif k < 0.28:
            s.push(r.choice(MASKS)); s.op(r.choice(["DUP2", "SWAP1"])); s.op("AND")
        elif k < 0.32:
            s.push(r.choice([0xe0, 8, 0x60, 4, 0xa0, 0x100])); s.op(r.choice(["SHL", "SHR"]))
        elif k < 0.40:
            s.op(r.choice(["ADD", "SUB", "MUL", "OR", "XOR", "LT", "EQ", "ISZERO", "NOT", "SAR", "MOD", "EXP"]))
        elif k < 0.44:
            s.push(r.choice([0, 0x20, 0x40, 0x41, 0x60])); s.op(r.choice(["MSTORE", "MSTORE8"]))
        elif k < 0.48:
            s.push(r.choice([0, 0x10, 0x20, 0x40])); s.op("MLOAD")
        elif k < 0.51:
            s.push(r.choice([4, 0x20, 0x44])); s.push(r.choice([0, 4, 0x24])); s.push(r.choice([0x80, 0x0, 0x20]))
            s.op("CALLDATACOPY")
        elif k < 0.53:
            s.push(0x20); s.push(r.randrange(100)); s.push(0xa0); s.op("CODECOPY")
        elif k < 0.60:
            # mapping access: keccak(key . slot) [+k] -> SLOAD / SSTORE
            src = r.choice(["CALLER", "CD", "CONST", "ORIGIN"])
            if src == "CD": s.push(4); s.op("CALLDATALOAD")
            elif src == "CONST": s.push(r.getrandbits(160))
            else: s.op(src)
            if src != "CONST" and r.random() < 0.5: s.push((1 << 160) - 1); s.op("AND")
            s.push(0); s.op("MSTORE")
            s.push(r.randrange(12)); s.push(0x20); s.op("MSTORE")
            s.push(0x40); s.push(0); s.op("KECCAK256")
            if r.random() < 0.4: s.push(r.randrange(1, 4)); s.op("ADD")
            if r.random() < 0.7: s.op("SLOAD")
            else: s.push(r.getrandbits(64)); s.op("SWAP1"); s.op("SSTORE")
        elif k < 0.63:
            s.push(0x20); s.push(r.choice([0, 0x20])); s.op("KECCAK256")
        elif k < 0.67:
            s.push(r.randrange(8)); s.op("SLOAD")
        elif k < 0.69:
            s.push(r.randrange(8)); s.op("SSTORE")
        elif k < 0.74:
            s.op("DUP%d" % r.randrange(1, min(n, 16) + 1))
        elif k < 0.79:
            s.op("SWAP%d" % r.randrange(1, min(n - 1, 16) + 1))
        elif k < 0.82:
            s.op("POP")
        elif k < 0.84:
            s.push(r.randrange(31)); s.op("BYTE")
        elif k < 0.86:
            s.op(r.choice(["EXTCODESIZE", "EXTCODEHASH", "BLOCKHASH"]) if not quirks or r.random() < .5 else "BALANCE")
        elif k < 0.88:
            s.op("JUMPDEST"); s.push(r.randrange(100)); s.op("JUMP")
        elif k < 0.90 and n >= 3:
            s.op("LOG%d" % r.randrange(0, min(n - 2, 4) + 1))
        elif k < 0.94:
            # tracked call: args in memory 0x80.., ret at 0x100
            op = r.choice(["CALL", "STATICCALL"])
            s.push(0x20); s.push(0x100); s.push(0x44); s.push(0x80 - 4 * 0)
            if op == "CALL": s.push(0)
            s.push(0xdead); s.push(0x5000)
            info = {"name": r.choice(["transfer", "balanceOf", "fallback"]), "msg.value": "0x0",
                    "retOffset": "0x100", "retLength": "0x20", "structLogsStart": len(s.steps),
                    "structLogsEnd": len(s.steps) + 10, "Selector": "0xa9059cbb",
                    "Decoded calldata": ["0x" + format(CALLER, "040x"), r.randrange(1000)],
                    "Decoded calldata types": ["address", "uint256"],
                    "Decoded returnvalue": [True], "Decoded returnvalue types": ["bool"]}
            s.op(op, call_info=info)
            have_ret = True
        elif have_ret and k < 0.96:
            s.push(0x20); s.push(0); s.push(0xc0); s.op("RETURNDATACOPY")
        else:
            s.op("JUMPDEST")
    s.emit("STOP")
    for i, st in enumerate(s.steps):  # keep memory only where the tracker reads it
        prev = s.steps[i - 1]["sl"]["op"] if i else None
        if st["sl"]["op"] != "KECCAK256" and prev != "CALLDATACOPY":
            del st["sl"]["memory"]
    return quirks, s.steps

def fmt_entry(e):
    return "[" + ", ".join("[{}, {}, {}]".format(a, b, str(d)) for a, b, d in e.dataSrcMap) + "]"

def run(quirks, steps):
    t = tracker("0x5ade7ae8660293f2ebfcefaba91d141d72d221e8")
    exp = []
    for i, st in enumerate(steps[:-1]):
        sl, nxt = st["sl"], steps[i + 1]["sl"]
        if st["call_info"] is not None:
            t.trackCall(json.loads(json.dumps(sl)), json.loads(json.dumps(st["call_info"])))
        else:
            t.stackTrack(json.loads(json.dumps(sl)), nextStructLog=json.loads(json.dumps(nxt)))
        exp.append({
            "stack": [fmt_entry(e) for e in t.stackTracker.stack],
            "memory": ["[{}, {}, {}]".format(a, b, str(d)) for a, b, d in t.memoryTracker.memoryMap],
        })
    final = {
        "stack_ds": [str(e.getInterval()) for e in t.stackTracker.stack],
        "find": {n: bool(any(d.find(n) for e in t.stackTracker.stack for _, _, d in e.dataSrcMap) or t.memoryTracker.find(n)) for n in ["CALLER", "SHA3", "msg.data", "TIMESTAMP", "transfer", "ORIGIN"]},
        "preimage": {k: [str(x) for x in v] for k, v in t.preimage.items()},
        "state_changes": [[k, v, None if ks is None else fmt_entry(ks), None if vs is None else fmt_entry(vs)]
                          for k, v, ks, vs in t.stateChanges],
    }
    return exp, final

out = os.path.dirname(os.path.abspath(__file__))
n_ok = 0
for seed in range(24):
    quirks, steps = program(seed)
    # Python quirk: BALANCE pushes without pop; only emitted in quirk cases
    try:
        exp, final = run(quirks, steps)
    except SystemExit as e:
        print("seed", seed, "python exit:", e); continue
    with open(os.path.join(out, "case_%02d.json" % seed), "w") as f:
        json.dump({"quirks": quirks, "steps": steps, "expected": exp, "final": final}, f, separators=(",", ":"))
    n_ok += 1
print("wrote", n_ok, "cases")
