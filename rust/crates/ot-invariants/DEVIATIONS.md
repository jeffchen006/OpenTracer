# ot-invariants: intended differences from Python `constraintPackage/`

| Python | Rust |
|---|---|
| `sys.exit("msg")` / `sys.exit(0)` | `Err(InvError::Exit(ExitStatus::Msg / Code))`, after writing the same stdout text. The message is not printed (Python prints it to stderr); the caller can do that. |
| Uncaught exception (`KeyError`, `TypeError`, `IndexError`, `NameError`, ...) | `Err(InvError::Py { kind, msg })`, `kind` = Python class name. Messages are close to, not always equal to, Python's. |
| `print(...)` to stdout | Written to the `&mut dyn Write` argument. |
| `CrawlEtherscan`, `CrawlQuickNode`, `Analyzer`, `decoder`, `readDataSource`, `readSplitedTraceTree`, `os.path.exists`, `settings.toml` | `Services` trait (no network, no files). `settings.toml` is not read (no module uses it). |
| `FilterTx`, `categoryContract2Paths`, `printFPMap` (oracleControl) are not defined anywhere | `Services` methods; the defaults return the Python `NameError`. |
| `decoder.type2length` does not exist (Python raises `AttributeError` in `funcMsgDataRange2Type`) | `Services::type2_length`; the default returns that `AttributeError`. |
| `oracleControl.py` calls `CrawlQuickNode()` / `CrawlEtherscan()` it gets from `parserPackage.decoder import *` | Not needed (the objects are unused there). |
| `funcCall["name"] = <resolved fallback name>` mutates the caller's data | Mutates a private copy; the caller's `Value` is unchanged. |
| Trace trees are `TraceTree` objects | JSON `{"info": {...}, "internalCalls": [...]}`. |
| Tuples inside `dataSource.to_dict()` | JSON arrays; arrays directly in `sources` are read back as tuples (affects `print`/`pprint`: `(...)`). |
| Python ints are unbounded | `BigInt`. JSON integers are exact because this crate enables serde_json `arbitrary_precision` (ot-parser already does, so the workspace build is unchanged). |
| `int / int` (correctly rounded) | Same, except for results in the subnormal range (possible double rounding). |
| `str.isprintable` in `repr(str)` | Approximated for non-ASCII characters (Cc, Zs, Zl, Zp and common Cf ranges are escaped). |
| `pprint` `_safe_key` falls back to `id()` for unorderable values of the same type | Those values keep their insertion order (stable sort). |
| Module tables only used by unported code (`benchmark2token`, `benchmark2vault`, `vaultContractBenchmarks`, `etherBenchmarks`, oracleControl `main`) | Not ported. `replaceBackMap` is ported but unused (as in Python). |
| `CrawlQuickNode.TokenBalanceOf` prints cache messages | `Services::token_balance_of` gets the output stream; printing is up to the implementation. |

## Additions (not in Python)

- `gas_control_infer::infer_gas_control_at(out, svc, table, fork: Option<ot_core::Fork>)`:
  same output as `infer_gas_control`, plus, per contract, one extra line after
  the Python output when the training transactions (those that add a gas
  sample) are on both sides of Berlin (`ot_core::fork::has_access_lists`,
  EIP-2929 changed state-access gas costs):
  `Note: training transactions span the Berlin fork (EIP-2929 gas costs): N pre-Berlin, M post-Berlin; gas bounds mix both cost schedules`.
  `fork = None` takes each transaction's fork from `Services::tx2_block` and
  the mainnet schedule (an extra service call that Python does not make);
  `fork = Some(f)` uses `f` for all transactions, so no note is printed.
  `infer_gas_control` is unchanged and byte-identical to Python.
- `JsonServices`: a `Services` implementation backed by one JSON document.

## Python bugs kept on purpose

- `dataFlowInfer.readValuePCTypeFromSource`, SLOAD branch: after rebuilding the
  4-tuple, `value = int(source[-2], 16)` parses the *slot* and `pc` is the old
  value field.
- `inferDataFlows` interpretation loop indexes `[key2][1][0]`, which fails
  (`TypeError` / `IndexError`) as soon as a `mapping` or `callvalue` invariant exists.
- `inferMoneyFlows` never creates `transferTokenBalance`, so the z-score
  (`np.mean` / `np.std`) branch never runs; it is ported anyway.
- Mixed-case address literals (Eminence, InverseFi) in `readValuePCTypeFromSource`
  never match lower-case input.
- `parseTraceTree` overwrites, rather than extends, a `replaceMap` target key
  seen in an earlier trace tree.
