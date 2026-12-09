#!/bin/bash
# Unit tests, plus the time-matrix render check when a schedule.json is present. Run before every push.
set -euo pipefail
cd "$(dirname "$0")"
python3 -m unittest discover -s tests -p 'test_*.py'
if [ -f schedule.json ]; then python3 selftest.py; else echo "check: no schedule.json, selftest.py skipped"; fi
echo "check: ok"
