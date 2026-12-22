#!/usr/bin/env bash
# Rebuilds every file in examples/output from examples/virginia.csv.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --quiet
bin=target/release/pmedian
out=examples/output

"$bin" matrix --points examples/virginia.csv --out "$out/od-matrix.csv"

"$bin" solve --points examples/virginia.csv -p 16 --weighted \
  --title "Virginia Superchargers: 5 new sites (population weighted)" \
  --html "$out/virginia-weighted.html" --edges "$out/virginia-weighted-edges.csv"

"$bin" solve --points examples/virginia.csv -p 16 \
  --title "Virginia Superchargers: 5 new sites (unweighted)" \
  --html "$out/virginia-unweighted.html" --edges "$out/virginia-unweighted-edges.csv"
