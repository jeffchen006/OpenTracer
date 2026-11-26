#!/usr/bin/env bash
# Oracle B: fetch a pinned subset of ethereum/tests GeneralStateTests (filled JSON).
# Output: <rust>/corpus/statetests/ethereum-tests (gitignored).  ~30 MB.
# Usage: scripts/fetch_statetests.sh [dest]
set -euo pipefail
TAG=v17.2   # c67e485ff8b5be9abc8ad15345ec21aa22e290d9
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${1:-$HERE/../corpus/statetests/ethereum-tests}"
DIRS=(
  GeneralStateTests/stBadOpcode GeneralStateTests/stStackTests GeneralStateTests/stMemoryTest
  GeneralStateTests/stCallCodes GeneralStateTests/stDelegatecallTestHomestead GeneralStateTests/stStaticCall
  GeneralStateTests/stCreate2 GeneralStateTests/stCreateTest GeneralStateTests/stRevertTest
  GeneralStateTests/stReturnDataTest GeneralStateTests/stLogTests GeneralStateTests/stPreCompiledContracts
  GeneralStateTests/stPreCompiledContracts2 GeneralStateTests/stSelfBalance GeneralStateTests/stShift
  GeneralStateTests/stSStoreTest GeneralStateTests/stCallCreateCallCodeTest GeneralStateTests/stSystemOperationsTest
  GeneralStateTests/stChainId GeneralStateTests/stExtCodeHash GeneralStateTests/stEIP150singleCodeGasPrices
  GeneralStateTests/stRandom GeneralStateTests/stSpecialTest GeneralStateTests/stArgsZeroOneBalance
  GeneralStateTests/VMTests GeneralStateTests/Shanghai GeneralStateTests/Cancun
)
# v17 ships the filled GeneralStateTests as one tarball (9.3 MB): fetch only that blob.
if [ ! -f "$DEST/fixtures_general_state_tests.tgz" ]; then
  mkdir -p "$DEST"
  git -C "$DEST" init -q
  git -C "$DEST" remote add origin https://github.com/ethereum/tests 2>/dev/null || true
  git -C "$DEST" sparse-checkout set --no-cone /fixtures_general_state_tests.tgz
  git -C "$DEST" fetch -q --depth 1 --filter=blob:none origin "refs/tags/$TAG"
  git -C "$DEST" checkout -q FETCH_HEAD
fi
cd "$DEST"
tar xzf fixtures_general_state_tests.tgz --wildcards "${DIRS[@]/%//*}" 2>/dev/null || tar xzf fixtures_general_state_tests.tgz
echo "ethereum/tests $TAG -> $DEST: $(find "$DEST/GeneralStateTests" -name '*.json' | wc -l) json files"
