#!/usr/bin/env bash
# Execute the release models, then compare their output to the Rust functions.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs
lake build Radio.Operation Radio.Ipad
lake env lean --run Vectors.lean > logs/vectors.txt
cd ..
cargo test --locked --release --no-default-features --lib -- --ignored --exact ipad::model_comparison::lean_vs_rust --nocapture | tee verification/logs/comparison.txt
# Cargo returns success if a filter matches zero tests.
grep -Fq '1 passed; 0 failed' verification/logs/comparison.txt
