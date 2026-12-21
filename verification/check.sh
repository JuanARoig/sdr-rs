#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [[ ${1:-} == "--regenerate" ]]; then
    bash tools/mir.sh "$PWD/.."
    python3 tools/extract.py "$PWD/.."
elif [[ $# != 0 ]]; then
    echo "Usage: bash check.sh [--regenerate]" >&2
    exit 2
else
    python3 tools/snapshot.py
fi
lake build
lake env lean Audit.lean
lake env leanchecker --verbose Radio
if [[ ${1:-} == "--regenerate" ]]; then
    python3 tools/snapshot.py --write
fi
