#!/usr/bin/env python3
"""Fetch the Oracle-C mainnet corpus.

For every line "<txhash>\t<category>\t<note>" in <corpus>/txs.tsv this writes
  <corpus>/<tx>.meta.json        {"tx": eth_getTransactionByHash, "receipt": eth_getTransactionReceipt,
                                  "block": {"number", "timestamp"}}
  <corpus>/<tx>.json.gz          the trace exactly as Python OpenTracer caches it:
                                 fetchPackage.fetchTrace.fetcher().getTrace(tx, FullTrace=False)
                                 + utilsPackage.compressor.writeCompressedJson (main.py storeATrace)
  <corpus>/<tx>.calltracer.json.gz  (same gzip+pickle container) debug_traceTransaction {"tracer": "callTracer"} (Oracle D)
If the Python fetcher crashes (a Python bug), the error goes to <tx>.fetch_error.txt
and the cache is written by `cook_like_python` (Python's prune, error kept as is).

Usage: fetch_mainnet.py --py-root <python-legacy worktree> [--corpus <dir>] [--rpc URL]
RPC default: first settings.toml [settings] rpcProviders entry (in --py-root).
Never prints API keys.
"""
import argparse, gzip, io, json, os, sys, time, traceback, contextlib

import requests

HERE = os.path.dirname(os.path.abspath(__file__))


def rpc(url, method, params, tries=8):
    last = None
    for t in range(tries):
        try:
            r = requests.post(url, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=600).json()
            if "result" in r:
                return r["result"]
            last = r.get("error")
        except Exception as e:  # network hiccup
            last = repr(e)
        time.sleep(2 + 3 * t)
    raise RuntimeError(f"{method} failed: {last}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--py-root", required=True)
    ap.add_argument("--corpus", default=os.path.join(HERE, "..", "corpus", "mainnet"))
    ap.add_argument("--rpc")
    ap.add_argument("--only", nargs="*")
    a = ap.parse_args()
    corpus = os.path.abspath(a.corpus)
    py_root = os.path.abspath(a.py_root)
    os.chdir(py_root)  # Python modules toml.load("settings.toml") from cwd
    sys.path.insert(0, py_root)
    import toml
    url = a.rpc or toml.load("settings.toml")["settings"]["rpcProviders"][0]
    from fetchPackage.fetchTrace import fetcher  # real Python fetcher (web3)
    from utilsPackage.compressor import writeCompressedJson
    fe = fetcher()
    fe.urls = [url]
    fe.w3s = fe.w3s[:1]

    for line in open(os.path.join(corpus, "txs.tsv")):
        if not line.strip() or line.startswith("#"):
            continue
        tx = line.split("\t")[0].strip()
        if a.only and tx not in a.only:
            continue
        base = os.path.join(corpus, tx)
        meta = json.load(open(base + ".meta.json")) if os.path.exists(base + ".meta.json") else \
            {"tx": rpc(url, "eth_getTransactionByHash", [tx]), "receipt": rpc(url, "eth_getTransactionReceipt", [tx])}
        if "block" not in meta:  # number + timestamp, for fork detection (EvmEnv::detect)
            b = rpc(url, "eth_getBlockByNumber", [meta["receipt"]["blockNumber"], False])
            meta["block"] = {"number": int(b["number"], 16), "timestamp": int(b["timestamp"], 16)}
            json.dump(meta, open(base + ".meta.json", "w"), indent=1, sort_keys=True)
        if not os.path.exists(base + ".json.gz"):
            try:
                for attempt in range(6):  # network errors (HTTP 429) are not Python bugs: retry
                    try:
                        with contextlib.redirect_stdout(io.StringIO()):
                            d = fe.getTrace(tx, FullTrace=False)
                        break
                    except requests.exceptions.RequestException:
                        if attempt == 5:
                            raise
                        time.sleep(5 + 10 * attempt)
                writeCompressedJson(base + ".json.gz", d)  # exactly main.py storeATrace
                print(tx, "python fetcher ok", file=sys.stderr)
            except BaseException:  # Python sys.exit()s on opcodes it does not know (TLOAD, MCOPY, ...)
                err = traceback.format_exc()
                open(base + ".fetch_error.txt", "w").write(err)
                print(tx, "PYTHON FETCHER CRASHED:", err.strip().splitlines()[-1], file=sys.stderr)
                raw = rpc(url, "debug_traceTransaction", [tx, fe.debug_traceTransactionSettings])
                writeCompressedJson(base + ".json.gz", cook_like_python(fe, raw))
        if not os.path.exists(base + ".calltracer.json.gz"):
            ct = rpc(url, "debug_traceTransaction", [tx, {"tracer": "callTracer", "tracerConfig": {"withLog": True}}])
            writeCompressedJson(base + ".calltracer.json.gz", ct)  # same container as Python caches


MISSING_ARITY = {"TLOAD": (1, 1), "TSTORE": (2, 0), "MCOPY": (3, 0), "BLOBHASH": (1, 1), "BLOBBASEFEE": (0, 1),
                 "PREVRANDAO": (0, 1), "CLZ": (1, 1), "SLOTNUM": (0, 1)}


def cook_like_python(fe, result):
    """fetcher.cookResult with pruneStructLog, but keeping a string `error`
    (Python does dict(error) and crashes on geth's string errors)."""
    # Python StackCarpenter lacks these (sys.exit on first use); add the true arities.
    import copy
    fe = copy.copy(fe)
    fe.stackCarpenter = copy.deepcopy(fe.stackCarpenter)  # do not leak the fix into later "python fetcher ok" runs
    for op, (i, o) in MISSING_ARITY.items():
        fe.stackCarpenter.opcodeInputStackmap.setdefault(op, i)
        fe.stackCarpenter.opcodeOutputStackmap.setdefault(op, o)
    out = dict(result)
    last = {}
    for i, sl in enumerate(out["structLogs"]):
        sl = dict(sl)
        err = sl.pop("error", None)
        c = fe.pruneStructLog(sl, last.get(sl["depth"]), FullTrace=False)
        if err is not None:
            c["error"] = err
        out["structLogs"][i] = c
        last[sl["depth"]] = c["op"]
    return out


if __name__ == "__main__":
    main()
