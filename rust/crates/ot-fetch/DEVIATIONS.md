# ot-fetch / ot-cli: intended differences to the Python original

## Cache files (shared with Python)

| File | Python content | Rust writes | Rust reads |
|---|---|---|---|
| `cache/<tx>.json.gz`, `Benchmarks_Traces/...` | gzip(pickle(dict)) | same (dict/list/str/int/bool/None) | yes |
| `cache/<contract>_SplitedTraceTree/<tx>.pickle` | list of `parserPackage.traceTree.TraceTree` | real `TraceTree` instances (`GLOBAL`+`NEWOBJ`+`BUILD`, state = `info`, `internalCalls`, `address2addressesMap`) | yes, as `__dict__` JSON |
| `cache/<contract>/<tx>.pickle` | list of lists of `trackerPackage.dataSource.dataSource` | real `dataSource` instances; `sources` entries that are arrays become tuples | yes, as `__dict__` JSON |
| `cache/<contract>_Access/<tx>.pickle` | list of `info` dicts | same | yes |
| `crawlPackage/cache/*.pickle`, `staticAnalyzer/cache/*.pickle` | dicts (values may be tuples) | dicts | yes; tuples read as lists, int keys as strings |
| `crawlPackage/database/etherScan.db` | sqlite | same schema | yes |

Checked by `tests/pickle_compat.rs`: legacy Python loads Rust pickles and calls
`TraceTree.visualizeASE()` / `dataSource.find()`; Rust loads Python pickles.

Limits (not byte-identical, same Python objects):
- Pickle bytes differ from Python's (memo layout, opcode choice, gzip header time/name).
- `TraceTree.info` / `dataSource.metaData` are JSON in Rust: a Python tuple inside
  them would come back as a list. The Python parser stores only str/int/bool/list/dict
  there, so no case is known.
- `address2addressesMap` is written as `{}`. Python only initialises it (never fills it).
- Reading: any other class instance becomes its attribute dict; the class name is
  dropped. `set`/`frozenset` become lists.
- Ints > 64 bit: exact when serde_json has `arbitrary_precision` (on in the
  workspace through ot-parser), else a `"0x.."` string.

## Fetching
- Stack words are minimal `0x` hex for every client (geth already writes this form).
  Other clients' dialects are normalized (see `normalize::Dialect`). Unknown clients
  (Python cache files) keep op names and `error` values as stored.
- `cache/<tx>.meta.json` and `cache/<tx>.env.json` are new sidecar files (tx metadata, EVM
  detection inputs) so later runs work offline. Python ignores them.
- History without TrueBlocks (`chifra`) comes from Etherscan `txlist` + `txlistinternal`;
  it can list fewer appearances than `chifra list`.
- Archive calls fall back to `rpcProviders` (or `--rpc`) when `ethArchives` fail.

## CLI
- `feature2` / TxSpector: every opcode that pushes one word prints its value (Python
  exits on opcodes it does not list, e.g. TLOAD).
- The detected EVM version goes to stderr; stdout is unchanged (`--show-evm` adds it).
