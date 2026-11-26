# OpenTracer

EVM transaction trace analyzer and visualizer, written in Rust. Paper: ASE 2024 tool demo ([preprint](https://arxiv.org/pdf/2407.10039), [video](https://www.youtube.com/watch?v=vTdmjWdYd30)).

> The original Python version is on branch [`python-legacy`](../../tree/python-legacy). The Rust version keeps its CLI entry points, `settings.toml`, cache files and output formats.

| | Python (`python-legacy`) | Rust (`main`) |
|---|---|---|
| Opcodes | 145 | **154 live + 16 EOF** (all 256 bytes checked vs revm) |
| EVM versions | none (fixed table) | **Frontier … Amsterdam**, auto-detected |
| 44 mainnet txs, 14 forks (2016 DAO … 2026 Osaka), end to end | 19 / 44 (crashes on the rest) | **44 / 44** |
| Output where Python works | — | **19 / 19 byte-identical** (tree JSON, `visualizeASE`, `visualize`, decoded) |
| Call frames vs geth `callTracer` | 161 / 664 | **664 / 664** |
| Fuzzed programs vs revm (stack, tree) | — | **3 840 cases, 0 failures** |
| ethereum/tests GeneralStateTests (1 660 files, 1.78 M steps) | — | **149 / 149 opcodes covered, 0 failures** |
| README example tx, parse + decode + print (wall, cached trace) | 0.72 s | **0.03 s** |

Details: [DIFFTEST.md](DIFFTEST.md).

## Install

```bash
cargo build --release          # binary: target/release/opentracer
```

## Use

```bash
opentracer trace 0xed2e82bb59e2ea39bfdc7d08ae2f7fcad7200e00163f6e3440b9a5d72fc3ef5d
opentracer trace <tx> --decoded              # ABI + storage decoded
opentracer trace <tx> --html tx.html         # interactive view, one offline file
opentracer trace <tx> --json tree.json       # Python TraceTree.to_dict() format
opentracer --rpc http://127.0.0.1:8545 trace <tx>   # local node (geth/reth/erigon/anvil…)
opentracer --offline trace <tx> --trace-file t.json.gz --meta m.json
opentracer invariants <contract> --end-block <n>
```

```text
[Meta Info]  TxHash: 0xed2e82bb59e2ea39bfdc7d08ae2f7fcad7200e00163f6e3440b9a5d72fc3ef5d   tx.origin: 0x710295b5f326c2e47e6dd2e7f6b5b0f7c5ac2f24
    [CALL] { value:0.00e+00 } 0x0000000000085d4780b73119b644ae5ecd22b376.fallback(830E...0000) -> 1
      [sload] 0x6e41e0fbe643dfdb6043698bf865aada82dc46b953f754a3468eaa272a362dc7: 0xb650eb28d35691dd1bd481325d40e65273844f9b
        [DELEGATECALL] { gas:68985, value:0.00e+00 } 0xb650eb28d35691dd1bd481325d40e65273844f9b.transfer(['0x830eba02481b20f07cbb988312e23f3ade93cc1e', 2018031817111227915404]) -> [True]
          [sload] 0x16[ CALLER-000000000000000000000000710295b5f326c2e47e6dd2e7f6b5b0f7c5ac2f24 ]: 0x0
          [sload] 0x16[ msg.data[4:36]-000000000000000000000000830eba02481b20f07cbb988312e23f3ade93cc1e ]: 0x0
          [sload] 0xd0d5ab6396a7546ff8fd2ace4291181e66a87c625f7c7a692a26032f794550e: 0x6d65d13dabfeccdc8c
          [sstore] 0xd0d5ab6396a7546ff8fd2ace4291181e66a87c625f7c7a692a26032f794550e: 0x0
          [sload] 0xe[ msg.data[4:36]-000000000000000000000000830eba02481b20f07cbb988312e23f3ade93cc1e ]: 0x0
          [sstore] 0xe[ msg.data[4:36]-000000000000000000000000830eba02481b20f07cbb988312e23f3ade93cc1e ]: 0x6d65d13dabfeccdc8c
```

HTML view: [examples/sample.html](examples/sample.html) (call tree, gas icicle, storage/transient/log events, opcode stepper; handles 1M+ steps).

## EVM version detection

| Priority | Source |
|---|---|
| 1 | `--evm-version <fork>` or `[settings] evmVersion` (fork names, solc names, `dencun`/`pectra`/`fusaka`) |
| 2 | chain schedule: chain id + block number + timestamp (mainnet, Sepolia) |
| 3 | trace: newest executed opcode is a lower bound; wins if the schedule is older (L2, unknown chain) |

Per fork: defined opcodes, op names, precompile set (0x01–0x11, 0x100), SELFDESTRUCT (EIP-6780), gas rules (EIP-150, EIP-2929). Node client (`web3_clientVersion`) picks the trace dialect: geth (+ bor, op-geth, coreth), erigon, reth, nethermind, besu, anvil, hardhat. `--show-evm` prints the result.

## Python compatibility

<details><summary>Entry points, modules, files</summary>

| Python | Rust |
|---|---|
| `main.py` `feature0/1/2`, `storeATrace`, `readATrace`, `parseATrace`, `collectTransactionHistory`, `collectTraceAndInvariants` | `opentracer <same name>` (same args, outputs, files) |
| `parserPackage` (`VmtraceParser`, `TraceTree`, decoder, locator) | `crates/ot-parser` (`VmtraceParser::parse_logs`, `TraceTreeExt::visualize_ase`, …) |
| `trackerPackage`, `fetchPackage/StackCarpenter.py` | `crates/ot-tracker` |
| `fetchPackage`, `crawlPackage`, `utilsPackage` | `crates/ot-fetch` |
| `constraintPackage` | `crates/ot-invariants` |
| `TraceTree.visualize*` | `crates/ot-viz` (+ HTML, ANSI) |
| `TxSpectorTranslator/translator.py` | `opentracer feature2` |
| `staticAnalyzer` (slither / vyper) | not ported: Rust reads its caches in `staticAnalyzer/cache/` |

- `settings.toml`: same keys; new optional `evmVersion`.
- Caches (`cache/*.json.gz`, `crawlPackage/database/etherScan.db`, pickles) are shared both ways; Rust writes real Python `TraceTree` / `dataSource` objects.
- Python-compatible output is the default; extra keys (`exit`, `reverted`, `tload/tstore`, `logs`, `precompileName`, `evmVersion`, …) come from extended mode. Per-crate `DEVIATIONS.md` lists every difference.

</details>

## Layout

```text
crates/ot-core       opcode table, EVM fork rules + detection, trace types
crates/ot-tracker    symbolic stack/memory/storage data-flow tracker
crates/ot-parser     call tree, ABI + storage decoding
crates/ot-fetch      RPC, Etherscan, caches, client dialects
crates/ot-viz        text (Python byte-identical), ANSI, HTML
crates/ot-invariants invariant inference (access control, data flow, gas, money flow, oracle, reentrancy, special storage, time lock)
crates/ot-cli        `opentracer` binary
crates/ot-difftest   differential tests (revm, ethereum/tests, Python, callTracer)
```

## Tests

```bash
cargo test --workspace
scripts/fetch_statetests.sh                      # optional: ethereum/tests subset (~100 MB)
cargo run --release -p ot-difftest --bin difftest -- --cases 100000
```

<details><summary>Feature 2 sample: invariants (Punk_1)</summary>

```text
=============== Access Control ======================
func initialize0xcc2a9a5b has only 1 sender
func initialize0xcc2a9a5b has only 1 origin
func invest0xE8B5E51F has only 1 sender
func invest0xE8B5E51F has more than 5 origins
func withdrawTo0xC86283C8 has only 1 sender
func withdrawTo0xC86283C8 has only 1 origin
```

</details>

<details><summary>Optional tools</summary>

- [TrueBlocks](https://trueblocks.io/docs/install/install-core/): transaction history for `invariants` / `feature1` (run `chifra init`; set `rpcProvider` in `$CONFIG/trueBlocks.toml`).
- Storage-layout analysis for new contracts needs the Python `staticAnalyzer` (slither, solc-select, vyper-select) on `python-legacy`; its cache files are read by Rust.

</details>

## Settings

`settings.toml`: `EtherScanApiKey`, `rpcProviders` (needs `debug_traceTransaction`), `ethArchives`, optional `evmVersion`. The sample keys are demo endpoints with low limits.
