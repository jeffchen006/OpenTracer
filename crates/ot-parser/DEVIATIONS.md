# ot-parser: differences from Python `parserPackage/`

`ParseCtx::python_compat()` gives output identical to Python on every trace
where Python works (checked against goldens from the real Python code, see
`tests/fixtures/gen_goldens.py`). `ParseCtx::default()` (extended) adds the
items marked **[ext]**.

## New info keys [ext]

| key | value | where |
|---|---|---|
| `exit` | `return` `stop` `revert` `invalid` `selfdestruct` `returncontract` `gasless` `error` `noframe` | every call/create node |
| `reverted` | `true` | frame ended by REVERT/INVALID/out-of-gas/error; propagated to all descendants; on `firstCall` if the tx failed |
| `error` | geth `error` of the exit step | abnormal exits |
| `precompile`, `precompileName` | `true`, e.g. `"pointEvaluation"` | leaf for a call to a precompile active at the fork (`EvmEnv::precompile`) |
| `evmVersion` | fork name, e.g. `"cancun"` | meta node |
| `client` | `"Geth"` `"Erigon"` `"Reth"` `"Nethermind"` `"Besu"` `"Anvil"` `"Hardhat"` `"Unknown"` | meta node |
| `selfdestruct` | `{"address", "beneficiary", "destroyed"}`; `destroyed` follows EIP-6780 from Cancun (only contracts created in the same tx) | node that ran SELFDESTRUCT |
| `tload/tstore` | `[["tload"\|"tstore", key, value, pc, ii], ...]` | like `sload/sstore` |
| `logs` | `[{"op","topics","data","pc","ii"}, ...]` | LOG0–LOG4 |
| `salt` | stack word | create2, eofcreate |
| `msg.value` | stack word | create/create2/eofcreate (Python: only via CALLVALUE) |
| `calldata` | `"0x" + init code` (memory at the CREATE step; EOFCREATE: input data) | inner create/create2/eofcreate (Python: root create only) |
| `Raw returnvalue` | precompile + success: memory at retOffset in the next step; EOA / failed: `""` | leaf (no-frame) nodes |
| `addr` of a failed create | CREATE2: EIP-1014 from sender/salt/initcode; CREATE: from `ParseCtx::nonces` (bumps journaled per frame and dropped when the frame reverts; new contracts start at 1, or 0 before Spurious Dragon); else recovered from a later ADDRESS/CALLER | create nodes whose struct log shows 0x0 |

New `type` values: `extcall`, `extdelegatecall` (with `proxy`), `extstaticcall`,
`eofcreate`. EOF calls have no gas argument, so they have no `gas` key.

## EVM version [ext]

`ParseCtx::evm` (`ot_core::EvmEnv`, filled by ot-fetch). If its `source` is
`ForkSource::Default`, the parser runs `EvmEnv::detect` on the trace (and picks
`Fork::Eof` if the trace executes EOF-only ops). Fork rules: precompile set
per fork; an opcode not defined at the fork (e.g. PUSH0 before Shanghai,
REVERT/STATICCALL/RETURNDATA* before Byzantium, DELEGATECALL before Homestead)
is an INVALID exit when the trace ends the frame there; SELFDESTRUCT per
EIP-6780. Compat mode is fork-agnostic, like Python.

## Behaviour

| case | Python | Rust |
|---|---|---|
| failed tx | meta + `firstCall` only, `status: "reverted"` | same in compat; [ext] full tree |
| call without depth increase (precompile ≥0x5, EOA, failed call) | CALL: `fallback` leaf; STATICCALL/DELEGATECALL: skipped; CALLCODE/CREATE: frame pushed anyway (stacks corrupt) | frame entry decided by `depth(i+1) == depth(i)+1`; CALL keeps the Python leaf; others skipped (compat) or leaf (ext) |
| STATICCALL target check | Etherscan `Contract2DeployTx` | depth rule above (same result on real traces, no network) |
| CALL to 0x1–0x4 | skipped | compat: skipped; [ext] `precompile` leaf |
| EXTCALL/EXTDELEGATECALL/EXTSTATICCALL/EOFCREATE/RETURNCONTRACT | ignored (tree corrupt) | full frames in both modes |
| gasless exit with no earlier RETURN/CALLDATACOPY | `UnboundLocalError` (parse fails) | `Raw returnvalue: ""` |
| gasless exit, ext | stale `memory[offset:length]` of an older RETURN | `""`; the faulting op is not recorded |
| `updateInfo` overwrite of a different value | `sys.exit` | overwrite |
| stack/len mismatch checks (`sys.exit`) | abort | ignored |
| parser.py: INVALID | not handled (frame never popped) | handled like REVERT |
| parser.py: `error` step | `sys.exit` | frame popped |
| parser.py: CREATE while `logging == 0` | `sys.exit("Depth cannot be 0")` | node skipped |
| parser.py: hard-coded contract hacks (0x2069…, 0x2261…, 0xa81b…, 0x2320…, 0xd77e…, 0xd065…/0x44fb… CALLVALUE) | special cases | not ported; generic path used. Kept: `BZxObjects.*`/`IterableMapping` → `Undecoded`, `0xe8177dcf` → `["uint"]`, special-name list on RETURN, transfer `sstore` heuristics in `track` |
| parser.py meta `status` | receipt `type` field | `ParseCtx::tx_type`, else 1/0 |
| creation tx address | receipt `contractAddress` | `ParseCtx::created_address`, else ADDRESS at depth 1 |
| decodeABIStorage decode error | exception (crash) | keep raw hex |
| decodeABIStorage, extended | ABI only | also `ParseCtx::selectors` text signatures (no return types) |
| decodeABIStorage: tracker on TSTORE/TLOAD/MCOPY…, CREATE, precompile STATICCALL | crash (`Unknown opcode`, `pop()` underflow, `STATICCALL should not be touched`) | works (ot-tracker) |
| any op with an exceptional halt (CREATE2 "write protection", OOG on CALL/CREATE, RETURNDATACOPY out of bounds, ...) | frame left open when the op is a frame op | [ext] every frame deeper than the next step is closed (`exit`, `reverted`, `error`); an op that errored itself gets no leaf |
| frame RETURNs but the parent gets 0 (create code-deposit OOG) | success | [ext] `reverted: true` |
| memory read past msize (calldata, return data, LOG data) | truncated (`extractMemory`) | [ext] zero-padded like EVM memory expansion (cap 4 MiB); a step without `memory` in a trace that has memory = empty memory |
| root `Raw calldata` | rebuilt from CALLDATALOAD words (upper case, partial) | [ext] the tx input |
| gasless exit on a step without `memory` | no `Raw returnvalue` key | compat: same; [ext] `""` |
| huge CALLDATALOAD offsets | Python big ints | saturating math, no panic |
| decodeABIStorage: slot hash with a leading 0 nibble (stack word `0xd0d5…` vs preimage `0x0d0d5…`) | never decoded (README tx 0xed2e…: `balances[msg.sender]` stays raw) | compat: same; [ext] decoded (`0xe[ CALLER-… ]`) |
| `simpleAnalyze` | `list(set())` (random order) | sorted |
| `track` SELFCALLVALUE | `NameError` | returns the data source |
| op with error "stack underflow" (e.g. code starts with CREATE) | `IndexError` | compat: same; [ext] exceptional halt only (`exit: "gasless"`, reverted) |
| nonce of a created contract whose address is in the pre-state | n/a | [ext] set to 1 (0 before Spurious Dragon), not the pre-state value |

## Value formats (same as Python)

`gas` = int from the stack word (arbitrary precision); `gasEnd` = struct-log gas;
`msg.value`, `retOffset`, `retLength`, sload/sstore key/value = stack words
verbatim; `Raw calldata`/`Raw returnvalue` = memory hex without `0x`; root
calldata rebuilt from CALLDATALOAD words in upper case (Python
`formatCalldata`); decoded addresses lower-case (eth_abi 6), bytes → hex
without `0x`.
