#!/bin/sh
# The one run that splits Serat's start on a Linux computer (task #219, NFR-PRF-01,
# RISK-016, TC-248). Builds two programs, takes three kinds of start in turn (Serat, Serat
# with a built index, an empty window), 20 of each, and writes one file,
# serat-cold-start.json, at the top of the repository. Reported only.
#
# The file holds times for every start, the number of cores and the load, the name of the
# distribution, X11 or Wayland, the WebKitGTK version, the commit, the sizes of two of
# Serat's files, and the names of any WEBKIT_* or GDK_BACKEND settings (the value only for
# a few known ones). It holds no user name, computer name, folder path or note name.
# Send only that file: what the terminal shows does name folders.
#
# Left behind, all of which may be deleted afterwards: the builds and the made-up vault
# (bench/vaults) inside the repository; under ~/.local/share and ~/.cache the web view
# data folders app.serat.bench.emptypage and, if Serat was never run here,
# app.serat.desktop; in the temporary folder, small serat-startup and serat-empty files
# of starts that failed. A run that is interrupted also leaves the copy of the vault,
# which the next run removes.
set -eu
cd "$(dirname "$0")/../.."
rm -f serat-cold-start.json serat-cold-start.part
stage=build
said() {
    [ "$1" -eq 0 ] && return 0
    [ -f serat-cold-start.json ] && return 0
    if [ "$stage" = build ]; then
        echo "The build failed and no result file was written. Send the error lines, but first"
        echo "take out any folder names: they can hold your user name."
    else
        echo "No result file was written. Send only the line above that starts with Reason."
        echo "If there is no such line, say only that the run stopped."
    fi
}
trap 'said $?' EXIT
echo "This writes serat-cold-start.json, with times and facts about this computer's display"
echo "and load, and no names or folder paths. The top of this script lists all of it."
built="${CARGO_TARGET_DIR:-$PWD/target}/release"
SERAT_BIN="${SERAT_BIN:-$built/serat}"
SERAT_EMPTY_PAGE_BIN="${SERAT_EMPTY_PAGE_BIN:-$built/prf01-empty-page}"
export SERAT_BIN SERAT_EMPTY_PAGE_BIN
cargo build --release -p serat-app
cargo build --release -p budget --features empty-page --bin prf01-empty-page
cargo build --release -p budget --bin prf01-cold-start-terms
stage=run
echo "Built. Close Serat and other programs now. When windows start to open and close,"
echo "leave them alone and do not use the computer until they stop."
cargo run --release -p budget --bin prf01-cold-start-terms -- --split --out serat-cold-start.json
echo "Done. Send only the file serat-cold-start.json, from this folder."
