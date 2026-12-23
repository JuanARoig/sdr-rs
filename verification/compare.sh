#!/usr/bin/env bash
# Execute the release models, then compare their output to the Rust functions.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$root/verification/logs"
# An update tests the staged Lean modules against the working Rust tree.
cd "${1:-$root/verification}"
lake build Radio.Operation Radio.Bindings Radio.Delivery Radio.History Radio.Listening Radio.ReceiverTools
lake env lean --run Vectors.lean > "$root/verification/logs/vectors.txt"
cd "$root"
cargo test --locked --release --no-default-features --lib -- --ignored --exact ipad::model_comparison::lean_vs_rust --nocapture | tee verification/logs/comparison.txt
# Cargo returns success if a filter matches zero tests.
grep -Fq '1 passed; 0 failed' verification/logs/comparison.txt
