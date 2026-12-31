#!/bin/sh
# The one run that splits Serat's start on a Linux computer (task #219, NFR-PRF-01,
# RISK-016, TC-248). Builds two programs, takes three kinds of start in turn (Serat, Serat
# with a built index, an empty window), 20 of each, and writes one file,
# serat-cold-start.json, at the top of the repository. It holds no path, user name or note
# name. Reported only. Send only that file: what the terminal shows does name folders.
#
# Left behind: the builds and the made-up vault (bench/vaults) inside the repository, and
# the web view data folders of the empty page, app.serat.bench.emptypage, under
# ~/.local/share and ~/.cache. All of them may be deleted afterwards.
set -eu
cd "$(dirname "$0")/../.."
rm -f serat-cold-start.json
trap '[ -f serat-cold-start.json ] || echo "No result file was written. Please send the last lines above."' EXIT
built="${CARGO_TARGET_DIR:-$PWD/target}/release"
SERAT_BIN="${SERAT_BIN:-$built/serat}"
SERAT_EMPTY_PAGE_BIN="${SERAT_EMPTY_PAGE_BIN:-$built/prf01-empty-page}"
export SERAT_BIN SERAT_EMPTY_PAGE_BIN
cargo build --release -p serat-app
cargo build --release -p budget --features empty-page --bin prf01-empty-page
echo "Built. Close Serat and other programs now. When windows start to open and close,"
echo "leave them alone and do not use the computer until they stop."
cargo run --release -p budget --bin prf01-cold-start-terms -- --split --out serat-cold-start.json
echo "Done. Send only the file serat-cold-start.json, from this folder."
