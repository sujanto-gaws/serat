#!/bin/sh
# The one run that splits Serat's start on a Linux computer (task #219, NFR-PRF-01,
# RISK-016, TC-248). Builds two programs, takes three kinds of start in turn (Serat, Serat
# with a built index, an empty window), 20 of each, and writes one file,
# serat-cold-start.json, at the top of the repository. It holds no path, user name or note
# name. Reported only.
set -eu
cd "$(dirname "$0")/../.."
built="${CARGO_TARGET_DIR:-$PWD/target}/release"
SERAT_BIN="${SERAT_BIN:-$built/serat}"
SERAT_EMPTY_PAGE_BIN="${SERAT_EMPTY_PAGE_BIN:-$built/prf01-empty-page}"
export SERAT_BIN SERAT_EMPTY_PAGE_BIN
cargo build --release -p serat-app
cargo build --release -p budget --features empty-page --bin prf01-empty-page
echo "Built. Waiting two minutes so that the build is not in the measurement."
sleep 120
cargo run --release -p budget --bin prf01-cold-start-terms -- --split --out serat-cold-start.json
