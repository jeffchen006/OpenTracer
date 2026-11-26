"""Build synthetic geth struct-log traces for ot-parser tests.

Usage:  <python with eth_hash> gen_fixtures.py
Writes <name>.trace.json, <name>.meta.json (ot_core::TxMeta) and optional
<name>.abis.json ({addr: ABI}) / <name>.ctx.json next to this file.
Then run gen_goldens.py to produce <name>.py_tree.json from the ORIGINAL
Python parser.
"""
import json, os
from eth_hash.auto import keccak

HERE = os.path.dirname(os.path.abspath(__file__))
EOA = 0x710295B5F326C2E47E6DD2E7F6B5B0F7C5AC2F24
A = 0xAAAA00000000000000000000000000000000000A
B = 0xBBBB00000000000000000000000000000000000B
C = 0xCCCC00000000000000000000000000000000000C
PROXY = 0x0000000000085D4780B73119B644AE5ECD22B376
IMPL = 0xB650EB28D35691DD1BD481325D40E65273844F9B
TO = 0x830EBA02481B20F07CBB988312E23F3ADE93CC1E
TRANSFER = 0xA9059CBB
BALANCE_OF = 0x70A08231


def h(x):
    return hex(x)


def a40(x):
    return "0x%040x" % x


def word(x):
    return "%064x" % x


class Builder:
    def __init__(self):
        self.logs = []
        self.frames = []
        self.gas = 3_000_000
        self.new_frame(1, b"", 0)

    def new_frame(self, depth, calldata, value, ret=None):
        self.frames.append({"stack": [], "mem": bytearray(), "pc": 0, "depth": depth,
                            "calldata": calldata, "value": value, "ret": ret})

    @property
    def f(self):
        return self.frames[-1]

    def emit(self, op, err=None, pc_inc=1):
        f = self.f
        mem = bytes(f["mem"])
        d = {"pc": f["pc"], "op": op, "gas": self.gas, "gasCost": 3, "depth": f["depth"],
             "stack": [h(x) for x in f["stack"]],
             "memory": [mem[i:i + 32].hex() for i in range(0, len(mem), 32)]}
        if err:
            d["error"] = err
        self.logs.append(d)
        f["pc"] += pc_inc
        self.gas -= 3

    def op(self, name, pop=0, push=()):
        self.emit(name)
        for _ in range(pop):
            self.f["stack"].pop()
        self.f["stack"].extend(push)

    def push(self, v, n=None):
        n = n or max(1, (v.bit_length() + 7) // 8)
        self.emit("PUSH%d" % n, pc_inc=1 + n)
        self.f["stack"].append(v)

    def memw(self, off, data):
        m = self.f["mem"]
        end = off + len(data)
        if len(m) < end:
            m.extend(b"\0" * (((end + 31) // 32) * 32 - len(m)))
        m[off:end] = data

    def mstore(self, off, val):
        self.push(val); self.push(off)
        self.op("MSTORE", 2)
        self.memw(off, val.to_bytes(32, "big"))

    def prologue(self):
        # non-payable check pattern, skipped by the Python parser
        self.push(0x80); self.push(0x40); self.op("MSTORE", 2); self.memw(0x40, (0x80).to_bytes(32, "big"))
        self.op("CALLVALUE", 0, [self.f["value"]]); self.op("DUP1", 0, [self.f["value"]]); self.op("ISZERO", 1, [int(self.f["value"] == 0)])
        self.push(0x10, 2); self.op("JUMPI", 2); self.op("JUMPDEST"); self.op("POP", 1)

    def calldataload(self, off):
        cd = self.f["calldata"].ljust(off + 32, b"\0")
        self.push(off)
        self.op("CALLDATALOAD", 1, [int.from_bytes(cd[off:off + 32], "big")])

    def dispatch(self, sel):
        self.op("CALLDATASIZE", 0, [len(self.f["calldata"])]); self.op("POP", 1)
        self.calldataload(0); self.push(0xe0); self.op("SHR", 2, [sel])
        self.op("DUP1", 0, [sel]); self.push(sel, 4); self.op("EQ", 2, [1]); self.push(0x100, 2)
        self.op("JUMPI", 2); self.op("JUMPDEST")

    def callvalue(self):
        self.op("CALLVALUE", 0, [self.f["value"]]); self.op("POP", 1)

    def sload(self, key, val):
        self.push(key); self.op("SLOAD", 1, [val]); self.op("POP", 1)

    def sstore(self, key, val):
        self.push(val); self.push(key); self.op("SSTORE", 2)

    def caller_word(self, off, caller):
        self.op("CALLER", 0, [caller]); self.push(off); self.op("MSTORE", 2); self.memw(off, caller.to_bytes(32, "big"))

    def keccak(self, off, ln):
        data = bytes(self.f["mem"][off:off + ln])
        r = int.from_bytes(keccak(data), "big")
        self.push(ln); self.push(off); self.op("KECCAK256", 2, [r])
        return r

    def call(self, op, addr, calldata=b"", value=0, ret=(0, 0), enter=True, ok=1, gas=50000, retdata=b""):
        argoff = 0x200
        if calldata:
            self.memw(argoff, calldata)
        f = self.f
        if op in ("CALL", "CALLCODE"):
            args = [gas, addr, value, argoff, len(calldata), ret[0], ret[1]]
        elif op in ("STATICCALL", "DELEGATECALL"):
            args = [gas, addr, argoff, len(calldata), ret[0], ret[1]]
        elif op == "EXTCALL":
            args = [addr, argoff, len(calldata), value]
        else:  # EXTDELEGATECALL / EXTSTATICCALL
            args = [addr, argoff, len(calldata)]
        for x in reversed(args):
            f["stack"].append(x)
        self.emit(op)
        for _ in args:
            f["stack"].pop()
        if enter:
            cv = f["value"] if op == "DELEGATECALL" else value
            self.new_frame(f["depth"] + 1, calldata, cv, ret)
        else:
            if retdata and ret[1]:
                self.memw(ret[0], retdata[:ret[1]])
            f["stack"].append(ok)

    def create(self, op, new_addr, value=0, init=b"\x60\x00", enter=True):
        f = self.f
        self.memw(0x300, init)
        args = [value, 0x300, len(init)] + ([0x1234] if op == "CREATE2" else [])
        if op == "EOFCREATE":
            args = [value, 0x1234, 0x300, len(init)]
        for x in reversed(args):
            f["stack"].append(x)
        self.emit(op, pc_inc=2 if op == "EOFCREATE" else 1)
        for _ in args:
            f["stack"].pop()
        if enter:
            self.new_frame(f["depth"] + 1, b"", value, None)
            self.f["new_addr"] = new_addr
        else:
            f["stack"].append(new_addr)

    def _leave(self, ok, retdata=b""):
        child = self.frames.pop()
        if not self.frames:
            return
        p = self.f
        if "new_addr" in child:
            p["stack"].append(child["new_addr"] if ok else 0)
        else:
            r = child["ret"]
            if r and r[1] and retdata:
                self.memw(r[0], retdata[:r[1]])
            p["stack"].append(1 if ok else 0)

    def ret(self, data=b"", op="RETURN"):
        off = 0x400
        if data:
            self.memw(off, data)
        self.push(len(data)); self.push(off)
        self.emit(op, pc_inc=2 if op == "RETURNCONTRACT" else 1)
        self._leave(True, data)

    def stop(self):
        self.emit("STOP"); self._leave(True)

    def revert(self, data=b""):
        self.push(len(data)); self.push(0); self.emit("REVERT", err="execution reverted"); self._leave(False)

    def invalid(self):
        self.emit("INVALID", err="invalid opcode: INVALID"); self._leave(False)

    def oog(self, op="SSTORE", stack=(1, 2)):
        self.f["stack"].extend(stack)
        self.emit(op, err="out of gas"); self._leave(False)

    def out(self):
        return {"gas": 3_000_000 - self.gas, "failed": False, "returnValue": "", "structLogs": self.logs}


def enc(sel, *words):
    return sel.to_bytes(4, "big") + b"".join(w.to_bytes(32, "big") for w in words)


def save(name, b, meta, abis=None, failed=False, ctx=None):
    t = b.out()
    t["failed"] = failed
    json.dump(t, open(os.path.join(HERE, name + ".trace.json"), "w"), indent=0)
    m = {"hash": "0x" + keccak(name.encode()).hex(), "from": a40(EOA), "gas": 3_000_000, "blockNumber": 1, "value": "0x0",
         "status": 0 if failed else 1}
    m.update(meta)
    json.dump(m, open(os.path.join(HERE, name + ".meta.json"), "w"), indent=1)
    if abis:
        json.dump(abis, open(os.path.join(HERE, name + ".abis.json"), "w"), indent=1)
    if ctx:
        json.dump(ctx, open(os.path.join(HERE, name + ".ctx.json"), "w"), indent=1)


ERC20_ABI = [
    {"type": "function", "name": "transfer", "inputs": [{"name": "to", "type": "address"}, {"name": "v", "type": "uint256"}],
     "outputs": [{"name": "", "type": "bool"}], "stateMutability": "nonpayable"},
    {"type": "function", "name": "balanceOf", "inputs": [{"name": "o", "type": "address"}],
     "outputs": [{"name": "", "type": "uint256"}], "stateMutability": "view"},
]


def nested():
    cd = enc(TRANSFER, TO, 1000)
    b = Builder(); b.f["calldata"] = cd
    b.prologue(); b.dispatch(TRANSFER); b.calldataload(4); b.op("POP", 1); b.calldataload(0x24); b.op("POP", 1)
    b.sload(0x1, 0x64)
    b.call("CALL", B, enc(TRANSFER, TO, 7), value=0, ret=(0x80, 0x20))
    b.prologue(); b.dispatch(TRANSFER); b.calldataload(4); b.op("POP", 1)
    b.sload(0x2, 0x5); b.sstore(0x2, 0x4); b.op("SELFBALANCE", 0, [0x10]); b.op("POP", 1)
    b.ret((1).to_bytes(32, "big"))
    b.call("STATICCALL", C, enc(BALANCE_OF, TO), ret=(0xa0, 0x20))
    b.dispatch(BALANCE_OF); b.calldataload(4); b.op("POP", 1); b.sload(0x3, 0x99)
    b.ret((0x99).to_bytes(32, "big"))
    b.push(TO); b.op("BALANCE", 1, [0x123]); b.op("POP", 1)
    b.sstore(0x1, 0x63)
    b.ret((1).to_bytes(32, "big"))
    save("nested", b, {"to": a40(A), "input": "0x" + cd.hex()}, {a40(A): ERC20_ABI, a40(B): ERC20_ABI, a40(C): ERC20_ABI},
         ctx={"local_contract": a40(B)})


def create():
    b = Builder()
    b.callvalue()
    b.create("CREATE", B, value=5)
    b.callvalue(); b.sstore(0x0, 0x1); b.ret(b"\x60\x00\x60\x00")
    b.op("POP", 1)
    b.create("CREATE2", C)
    b.sstore(0x0, 0x2); b.stop()
    b.op("POP", 1)
    b.stop()
    save("create", b, {"to": a40(A), "input": "0x"})


def creation_tx():
    b = Builder()
    b.op("ADDRESS", 0, [A]); b.op("POP", 1)
    b.sstore(0x0, 0x1)
    b.ret(b"\x60\x00")
    save("creation_tx", b, {"to": None, "input": "0x6080"}, ctx={"created_address": a40(A)})


def revert():
    b = Builder()
    b.call("CALL", B, enc(TRANSFER, TO, 1), ret=(0x80, 0x20))
    b.sstore(0x5, 0x6)
    b.call("CALL", C, enc(BALANCE_OF, TO), ret=(0x80, 0x20))
    b.sload(0x1, 0x1); b.invalid()
    b.revert()
    b.sload(0x9, 0x0)
    b.stop()
    save("revert", b, {"to": a40(A), "input": "0x"})


def failed_tx():
    b = Builder()
    b.call("CALL", B, enc(TRANSFER, TO, 1), ret=(0x80, 0x20))
    b.sstore(0x5, 0x6); b.stop()
    b.revert()
    save("failed_tx", b, {"to": a40(A), "input": "0x"}, failed=True)


def precompile():
    b = Builder()
    b.call("STATICCALL", 0x1, b"\x11" * 128, ret=(0x80, 0x20), enter=False, retdata=(EOA).to_bytes(32, "big"))
    b.call("STATICCALL", 0x2, b"abc", ret=(0x80, 0x20), enter=False, retdata=b"\x22" * 32)
    b.call("STATICCALL", 0x5, b"\x00" * 96, ret=(0x80, 0x20), enter=False, retdata=b"\x01" + b"\0" * 31)
    b.call("CALL", 0x4, b"\x33" * 4, ret=(0x80, 0x4), enter=False, retdata=b"\x33" * 4)
    b.call("STATICCALL", 0x100, b"\x44" * 160, ret=(0x80, 0x20), enter=False, retdata=b"\0" * 31 + b"\x01")
    b.stop()
    save("precompile", b, {"to": a40(A), "input": "0x"})


def eoa_call():
    b = Builder()
    b.call("CALL", TO, b"", value=10 ** 18, ret=(0, 0), enter=False)
    b.call("CALL", B, enc(TRANSFER, TO, 1), ret=(0x80, 0x20))
    b.call("CALL", TO, b"", value=5, enter=False)
    b.stop()
    b.stop()
    save("eoa_call", b, {"to": a40(A), "input": "0x", "value": "0x0"})


def gasless():
    b = Builder()
    b.call("CALL", B, enc(TRANSFER, TO, 1), ret=(0x80, 0x20))
    b.sload(0x1, 0x2)
    b.oog("SSTORE", (0x7, 0x1))
    b.sstore(0x2, 0x3)
    b.stop()
    save("gasless", b, {"to": a40(A), "input": "0x"})


def proxy():
    """Delegatecall proxy, modelled on README tx 0xed2e82bb... (TUSD proxy -> impl)."""
    amount = 2018031817111227915404
    cd = enc(TRANSFER, TO, amount)
    b = Builder(); b.f["calldata"] = cd
    b.f["value"] = 0
    b.callvalue()
    b.op("CALLDATASIZE", 0, [len(cd)]); b.op("POP", 1)
    impl_slot = 0x6e41e0fbe643dfdb6043698bf865aada82dc46b953f754a3468eaa272a362dc7
    b.sload(impl_slot, IMPL)
    b.calldataload(0); b.op("POP", 1); b.calldataload(4); b.op("POP", 1); b.calldataload(0x24); b.op("POP", 1)
    b.call("DELEGATECALL", IMPL, cd, ret=(0, 0x20), gas=68985)
    b.prologue(); b.dispatch(TRANSFER); b.calldataload(4); b.op("POP", 1); b.calldataload(0x24); b.op("POP", 1)
    b.caller_word(0, EOA); b.mstore(0x20, 0x16); k1 = b.keccak(0, 0x40); b.op("POP", 1)
    b.sload(k1, 0x0)
    b.mstore(0, TO); b.mstore(0x20, 0xe); k2 = b.keccak(0, 0x40); b.op("POP", 1)
    b.sload(k2, 0x0)
    bal = 0xd0d5ab6396a7546ff8fd2ace4291181e66a87c625f7c7a692a26032f794550e
    b.sload(bal, 0x6d65d13dabfeccdc8c); b.sstore(bal, 0x0)
    b.sstore(k2, 0x6d65d13dabfeccdc8c)
    b.memw(0, (amount).to_bytes(32, "big"))
    for v in [EOA, 0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef, 0x20, 0x0]:
        b.push(v)
    b.op("LOG2", 4)
    b.ret((1).to_bytes(32, "big"))
    b.op("RETURNDATASIZE", 0, [0x20]); b.op("POP", 1)
    b.ret((1).to_bytes(32, "big"))
    save("proxy", b, {"to": a40(PROXY), "input": "0x" + cd.hex()}, {a40(IMPL): ERC20_ABI},
         ctx={"local_contract": a40(IMPL)})


def transient_and_logs():
    b = Builder()
    b.push(0x7); b.push(0x1); b.op("TSTORE", 2)
    b.push(0x1); b.op("TLOAD", 1, [0x7]); b.op("POP", 1)
    b.mstore(0, 0xabc)
    for v in [0xbeef, 0x20, 0x0]:
        b.push(v)
    b.op("LOG1", 3)
    b.push(0x0); b.push(0x0); b.op("LOG0", 2)
    b.stop()
    save("transient_logs", b, {"to": a40(A), "input": "0x"})


def eof():
    b = Builder()
    b.call("EXTCALL", B, enc(TRANSFER, TO, 1), value=3)
    b.sstore(0x1, 0x2)
    b.call("EXTSTATICCALL", 0x1, b"\x00" * 128, enter=False)
    b.op("RETURNDATASIZE", 0, [0]); b.op("POP", 1)
    b.ret(b"")
    b.call("EXTDELEGATECALL", C, enc(BALANCE_OF, TO))
    b.sload(0x9, 0x1)
    b.ret(b"\x00" * 32)
    b.create("EOFCREATE", 0xDDDD00000000000000000000000000000000000D, value=0)
    b.sstore(0x0, 0x1)
    b.ret(b"", op="RETURNCONTRACT")
    b.op("POP", 1)
    b.stop()
    save("eof", b, {"to": a40(A), "input": "0x"})


if __name__ == "__main__":
    for f in [nested, create, creation_tx, revert, failed_tx, precompile, eoa_call, gasless, proxy, transient_and_logs, eof]:
        f()
    print("ok")
