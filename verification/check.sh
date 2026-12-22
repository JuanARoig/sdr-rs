#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [[ $# != 0 ]]; then
    exec python3 -u tools/update.py "$@"
fi
python3 -m unittest discover -s tools -p 'test_*.py'
python3 tools/snapshot.py
lake build
lake env lean Audit.lean
lake env leanchecker --verbose Radio
