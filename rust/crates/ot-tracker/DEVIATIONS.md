# ot-tracker: intended differences from Python `trackerPackage/`

Golden tests (`tests/golden/`, made by `gen.py` from the python-legacy branch) show
byte-identical stack, memory, preimage and SSTORE output where Python does not crash.

| Area | Python | Rust |
|---|---|---|
| `sys.exit` / `raise` (stack too short, unknown op, AND mask with >1 zero run, SHA3 key not in preimage, info mismatch in `trackCall`, CREATE/RETURN/DELEGATECALL in `stackTrack`) | process exits | message in `Tracker.warnings`, tracking continues; short stack is padded with empty words at the bottom |
| Opcodes Python does not handle in `stackTrack` | `Unknown opcode` exception | PUSH0 (via PUSH*), PREVRANDAO/RANDOM, BLOBBASEFEE, DATASIZE, DATALOADN: `(op, value, pc)`; BLOBHASH, DATALOAD: pop + new source; CLZ: merge; TLOAD: `(contract, "TLOAD", key, value, pc)` → `TLOAD+xxxxxxxx`; TSTORE → `transient_changes`; MCOPY copies memory intervals; EXTCODECOPY → `address(A).code[a:b]`; DATACOPY → `address(this).data[a:b]`; RETURNDATALOAD uses the last call's source; RJUMP/RJUMPI/RJUMPV; DUPN/SWAPN/EXCHANGE: immediate inferred from the next StructLog stack; CALLF/RETF/JUMPF/CREATE*/EOFCREATE/RETURN/SELFDESTRUCT/unknown: arity from `ot_core` (or stack delta) |
| `dataSource.__str__` for tuples DIFFICULTY, GASLIMIT, BASEFEE, CHAINID, CODESIZE, GASPRICE, MSIZE, COINBASE, `RETURNDATACOPY` fallback, `SHA3-n` (n ≠ 64) | `sys.exit("unknown tuple type")` | prints the opcode name; `SHA3-n-<last 4 nibbles>` |
| Function source without `inputs` | `KeyError` | `name([])` |
| BALANCE | pushes without pop (stack grows) | pops 1, pushes 1. `python_quirks = true` restores Python |
| CALL/STATICCALL in `stackTrack` (precompiles) | 0x1: `merge_last_n(6, retLength)` (for CALL one word too many is left); 0x2–0x4: stack unchanged; others: exit. Return memory is never written | the inputs are merged into the success word (pops 7/6, pushes 1), and the return memory gets the sources of the argument memory. So an `ecrecover` result that is later hashed as a mapping key gets a label such as `msg.data[100:476]-<key>` (the signature bytes), where Python prints the raw key. `python_quirks = true` restores Python: verified on 3 mainnet txs, preimages are identical |
| CALLCODE in `trackCall` | exit | handled like CALL |
| `tracker.find(name)` | crashes (`stackEntry` has no `find`) | works (stack words, then memory) |
| `stackEntry.__str__` | de-duplicates and re-orders intervals by hash, **mutating** the entry | de-duplicates only, no mutation, order kept |
| `storageTracker.read` | crashes (merges a `stackEntry` into a `dataSource`) | merges the entry's sources |
| Missing `memory` / `next` StructLog | `KeyError` | empty memory / value `0x0` |
| SHA3 with length 0 | exit | warning, `SHA3-0` source |
| Analyzer (`isVyper`, `contract2storageMapping`) | network / cache lookup | caller sets `Tracker.is_vyper` and `Tracker.storage_mapping` |
| "warning: mapPosition … not in storageMappingMap" | printed to stdout | pushed to `Tracker.warnings` |
| `pruneStructLog` | `StackCarpenter` dicts, exit on unknown op | arity from `ot_core` (all 256 bytes); memory also kept for EOF calls/creates and after MCOPY/DATACOPY. The `del stack[:-0]` quirk (needed length 0 keeps whole stack) is kept |
| `StackCarpenter` unknown op | exit | 0 |
| Big numbers | Python int | interval bounds are `f64` with an int/float flag (prints `12` vs `12.0` like Python); stack words and source values are `BigUint`/`BigInt` |

## EVM version (fork) handling (Rust only)

- `Tracker::new` has no fork gate: every `ot_core` opcode is accepted, and source names are the op strings from the trace (Python behaviour).
- `Tracker::with_env(addr, &EvmEnv)` gates on `env.fork`: an opcode not defined at that fork (e.g. PUSH0 before Shanghai) has no stack effect, sets `halted`, and adds a warning, as INVALID does on chain.
- With an env, `(op, value, pc)` source names use the geth mnemonic (`ot_core::fork::geth_name`): 0x44 is always `DIFFICULTY`, even after the Merge, as geth and Python print it.
- A step with error `invalid opcode: X` (how modern geth reports an inactive op by its mnemonic) did not execute: no stack effect, `halted` is set, and `step_effect` is 0/0. Python tracks it as a normal op; `python_quirks = true` restores that in the tracker.
- `step_effect` does not need a fork. `step_effect_at(cur, next, fork)` returns 0/0 for an opcode not defined at `fork`.
