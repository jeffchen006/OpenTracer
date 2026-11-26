# Differential tests (`crates/ot-difftest`)

| Oracle | Input | Result |
|---|---|---|
| **A1** opcode table vs revm 43 | 256 bytes × {Cancun, Prague, Osaka, Amsterdam}: stack delta + min stack | **0 mismatches** (602 pass, 344 undefined in both, 78 not executable: EOF / later fork) |
| **A1-fork** `op_at(b, f)` vs revm | 256 bytes × 15 SpecIds (Frontier…Amsterdam) = 3 825 pairs | **0 mismatches** |
| SpecId ↔ `Fork` map | 15 SpecIds; 4 forks without a SpecId (Constantinople, glaciers) | 1:1, same op sets |
| Precompiles per fork | 0x01–0x200 × 15 SpecIds vs `Precompiles::new` | **0 mismatches** |
| Fork schedule | 17 real mainnet boundaries (block before/after, EIP data) | `MAINNET.fork_at` **34/34** |
| **A2** grammar fuzzer vs revm | 3 000 cases (Cancun/Prague/Osaka), 689 k steps, 37 k frames, 102 ops, depth ≤ 100 | **0 hard failures** (`step_effect`, `Tracker` height, parser tree, prune) |
| **A2-fork** | 840 cases, 14 forks, old-fork-only and newer-op programs, 2 geth naming dialects | **0 hard failures**; `EvmEnv::detect` exact |
| **B** ethereum/tests v17.2 GeneralStateTests | full: 1 660 files, 1 646 runs, 1.78 M steps; `cargo test`: 166 files, gas ≤ 400 k | opcode coverage **149/149 (100 %)**, 102 undefined bytes executed; **0 hard failures** (oracle, `step_effect`, tracker, parser) |
| **C** Rust vs Python | 44 mainnet txs, 14 forks (2016 DAO … 2026 Osaka), Python-written caches | Python fetcher crashes **14/44**, parser **25/44**. Where Python works (19): tree JSON, `visualizeASE`, `visualize`, decoded **19/19 byte-identical** |
| **C** cache sharing | Python cache → Rust; Rust cache → Python | 44/44 read; 19/19 Python outputs identical from Rust-written caches; `settings.toml` loads |
| **C** fork detection | same 44 txs | `EvmEnv::detect` = schedule fork **44/44** |
| **D** geth `callTracer` | 44 txs, 664 frames | Rust **664/664 frames, 44/44 exact**; Python 161/664, 13/44 complete |
| Client dialects (ot-fetch) | 150 traces × 9 dialects = 1 350 | **0 mismatches** |

```bash
cargo test -p ot-difftest      # all of the above, offline, ~4 min (debug); Rust->Python cache test needs OT_PY + OT_PY_ROOT
cargo run --release -p ot-difftest --bin difftest -- --cases 100000 --only a2
OT_B_PER_TEST=1 cargo run --release -p ot-difftest --bin difftest -- --only b   # full B (~15 min)
```

<details><summary>Bugs found (all reported to the owners)</summary>

| # | Where | Bug | Status |
|---|---|---|---|
| 1 | ot-core | 0x4b SLOTNUM (Amsterdam) missing | fixed |
| 2 | ot-core | DUPN/SWAPN/EXCHANGE tagged Osaka/EOF; revm: Amsterdam (EIP-8024) | fixed |
| 3 | ot-core | `detect`/`min_fork_from_trace` counts a named inactive op (`"invalid opcode: DELEGATECALL"`) → fork too new (124/840) | fixed |
| 4 | ot-core | 0x44 name: geth prints `DIFFICULTY` after the merge too | fixed (`geth_name`) |
| 5 | ot-parser | frame not closed on exceptional halt; rest of trace misattributed (412/500 cases) | fixed |
| 6 | ot-parser | calldata read past msize truncated, not zero-padded | fixed (ext; compat = Python) |
| 7 | ot-parser | failed CALL (OutOfFunds) to a contract not marked reverted | fixed |
| 8 | ot-parser | panic: add overflow in `Decoder::get_calldata` (huge CALLDATALOAD offset) | fixed |
| 9 | ot-parser | failed CREATE* address 0x0 → EIP-1014 / nonces | fixed |
| 10 | ot-parser | nonce bump not rolled back when the enclosing frame reverts → wrong CREATE address | fixed |
| 11 | ot-parser | decoded storage: Python looks up preimages with the unpadded key; compat now does the same | fixed (compat = Python) |
| 12 | ot-fetch | 64-digit decimal stack word read as hex (decimal dialect) | fixed |
| 13 | oracle (own) | revm reports an aborted CREATE (EIP-2681) as `Return` without address | fixed |
| 14 | ot-parser | CREATE with empty stack (stack underflow) at pc 0 of a frame → `IndexError` (stBadOpcode/undefinedOpcodeFirstByte) | fixed (ext; compat raises like Python) |
| 15 | ot-parser | inner CREATE address wrong when the new contract pre-exists with nonce 0 (stRevertTest/RevertInCreateInInit_Paris) | fixed |
| 16 | oracle (own) | aborted creation tx (EIP-2681): revm says Success; status now from the root frame | fixed |
| P1 | Python fetcher | `sys.exit` on 27 opcodes missing from `StackCarpenter` (TLOAD, TSTORE, MCOPY, BLOBHASH, BLOBBASEFEE, PREVRANDAO, CLZ, SLOTNUM, EOF …): 13/44 txs | Python bug |
| P2 | Python fetcher | `dict(error)` on geth's string `error` → ValueError (any OOG step) | Python bug |
| P3 | Python parser | `sys.exit("calldatasize is changed")` / KeyError `calldatasize`: 25/44 txs | Python bug |
| P4 | Python tracker | `Unknown opcode: MCOPY` in decode | Python bug |
| P5 | Python parser | reverted tx → only meta + firstCall node | Python limitation |
| P6 | Python decode | preimage lookup with unpadded key → hashes starting with 0 never decoded (README tx line 7); ext mode decodes them (keccak-verified) | Python bug |
| P7 | Python crawler | `Tx2Status` returns Etherscan's API status ("1"), not the tx status → pre-Byzantium failures look successful | Python bug |

</details>

<details><summary>Intended deviations / soft diffs (not counted as failures)</summary>

- `treecmp::SOFT`: inner CREATE leaf without init code; failed-CREATE address 0x0 when no nonce or ADDRESS is available; python_compat on full vs pruned logs (`"Raw returnvalue"` on gasless exit, same as Python); python_compat `IndexError` on a frame that underflows at its first op (Python raises too).
- Extended mode (`ParseCtx::default()`) adds keys and parses reverted txs; see `crates/*/DEVIATIONS.md`.

</details>

<details><summary>Method and limits</summary>

- **Oracle A** (`src/oracle.rs`): revm `Inspector` emits geth struct logs (pc, op, gas, gasCost, depth from 1, minimal-hex stack, 32-byte memory words, `storage` on SLOAD/SSTORE, geth error strings and op names) and a ground-truth call tree (kind, caller, code address, value, input, output, success, sload/sstore/tload/tstore, logs, step ranges). Runs over 400 k steps or 512 MB of snapshots are skipped.
- **B**: each (test, newest fork, ≤ N post indexes) runs under revm with the test `env`; post state is not checked (revm is trusted). Coverage = executed ot_core ops active ≤ Cancun. `cargo test` clamps gas (coverage 126/149 there); the full run covers all 149.
- **C**: traces fetched by Python's own `fetcher().getTrace` (`scripts/fetch_mainnet.py`). Where Python crashes, the cache is written with Python's prune plus the missing arities. Goldens: `scripts/py_ref.py` runs the real `python-legacy` code; Etherscan and slither are offline stubs. Diff: `to_dict` key by key, text byte by byte.
- **Eras in C**: Homestead (2016 DAO), Spurious Dragon, Byzantium, Petersburg, Istanbul, Muir Glacier, Berlin, London, Gray Glacier, Paris, Shanghai, Cancun ×2, Prague, Osaka ×30. Gap: Frontier, Tangerine Whistle, Arrow Glacier.
- **Clients**: only the QuickNode demo (Geth 1.17.8) serves public struct logs. drpc serves `callTracer` only; reth/erigon/publicnode endpoints block `debug_*`. So the client dialects are synthetic (rewritten revm traces), not real erigon/reth/nethermind output.
- Data: `corpus/mainnet` (7.6 MB, committed, incl. Python goldens in `py/`), `corpus/forks` (7 KB); `corpus/statetests` (121 MB, gitignored; `scripts/fetch_statetests.sh`). Python env: a `python-legacy` worktree + a venv with web3/eth-abi/toml (`OT_PY`, `OT_PY_ROOT`).

</details>
