#!/usr/bin/env python3
"""Real mainnet blocks around every fork boundary (for ot_core MAINNET.fork_at).

Activation data here is taken independently from the EIPs/meta-EIPs (not from
ot-core). Block forks: blocks N-1 and N. Timestamp forks: binary search for the
first block with timestamp >= T. Writes corpus/forks/mainnet_boundaries.json:
[{"fork", "activation", "before": {number, timestamp}, "after": {...},
  "want_before", "want_after"}]   (want_* = newest fork active at that block).
Usage: fetch_fork_boundaries.py [--rpc URL]   (default: settings.toml rpcProviders[0])
"""
import json, os, sys, time, argparse, requests

FORKS = [  # (name, kind, value)
    ("frontier", "block", 0), ("homestead", "block", 1_150_000), ("tangerine_whistle", "block", 2_463_000),
    ("spurious_dragon", "block", 2_675_000), ("byzantium", "block", 4_370_000), ("constantinople", "block", 7_280_000),
    ("petersburg", "block", 7_280_000), ("istanbul", "block", 9_069_000), ("muir_glacier", "block", 9_200_000),
    ("berlin", "block", 12_244_000), ("london", "block", 12_965_000), ("arrow_glacier", "block", 13_773_000),
    ("gray_glacier", "block", 15_050_000), ("paris", "block", 15_537_394), ("shanghai", "time", 1_681_338_455),
    ("cancun", "time", 1_710_338_135), ("prague", "time", 1_746_612_311), ("osaka", "time", 1_764_798_551),
]
HERE = os.path.dirname(os.path.abspath(__file__))


def rpc(url, m, p):
    for t in range(10):
        try:
            r = requests.post(url, json={"jsonrpc": "2.0", "id": 1, "method": m, "params": p}, timeout=60).json()
            if "result" in r and r["result"] is not None:
                return r["result"]
        except Exception:
            pass
        time.sleep(1 + 2 * t)
    raise RuntimeError(m)


def blk(url, n):
    b = rpc(url, "eth_getBlockByNumber", [hex(n), False])
    return {"number": int(b["number"], 16), "timestamp": int(b["timestamp"], 16)}


def newest(number, ts):
    cur = None
    for name, kind, v in FORKS:
        if (kind == "block" and number >= v) or (kind == "time" and ts >= v):
            cur = name
    return cur


def main():
    ap = argparse.ArgumentParser(); ap.add_argument("--rpc"); a = ap.parse_args()
    url = a.rpc
    if not url:
        import toml
        root = os.path.join(HERE, "..", "..")
        for c in [os.path.join(HERE, "..", "settings.toml"), os.path.join(root, "settings.toml")]:
            if os.path.exists(c):
                url = toml.load(c)["settings"]["rpcProviders"][0]; break
    latest = int(rpc(url, "eth_blockNumber", []), 16)
    out = []
    for name, kind, v in FORKS[1:]:
        if kind == "block":
            n = v
        else:
            lo, hi = 15_537_394, latest
            if blk(url, hi)["timestamp"] < v:
                print(name, "not reached"); continue
            while lo < hi:
                mid = (lo + hi) // 2
                if blk(url, mid)["timestamp"] >= v: hi = mid
                else: lo = mid + 1
            n = lo
        b, c = blk(url, n - 1), blk(url, n)
        e = {"fork": name, "activation": [kind, v], "before": b, "after": c,
             "want_before": newest(b["number"], b["timestamp"]), "want_after": newest(c["number"], c["timestamp"])}
        out.append(e); print(json.dumps(e), flush=True)
    p = os.path.join(HERE, "..", "corpus", "forks", "mainnet_boundaries.json")
    json.dump(out, open(p, "w"), indent=1)


if __name__ == "__main__":
    main()
