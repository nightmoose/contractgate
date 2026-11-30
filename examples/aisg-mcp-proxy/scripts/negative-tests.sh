#!/usr/bin/env bash
# Every row from `synth --invalid` must be rejected, and for the rule it was
# built to break. Same recipe as docs/integrations/gate-agent-tools.md.
# Run from examples/aisg-mcp-proxy. Needs the contractgate binary on PATH
# or at CONTRACTGATE_BIN (default ../../target/debug/contractgate).
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
CONTRACTGATE_BIN="${CONTRACTGATE_BIN:-../../target/debug/contractgate}"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for contract in contracts/*.yaml; do
  name=$(basename "$contract" .yaml)
  "$CONTRACTGATE_BIN" synth "$contract" --invalid --rows 100 --seed 1 -o "$work/$name.rows.json"

  python3 - "$work/$name.rows.json" "$work/$name.records.json" <<'PY'
import json, sys
rows = json.load(open(sys.argv[1]))
json.dump([r["record"] for r in rows], open(sys.argv[2], "w"))
PY

  code=0
  "$CONTRACTGATE_BIN" test --contract "$contract" --data "$work/$name.records.json" \
    --format json --quiet > "$work/$name.result.json" || code=$?
  [ "$code" -eq 1 ] || { echo "$name: expected exit 1 from contractgate test, got $code"; exit 1; }

  python3 - "$name" "$work/$name.rows.json" "$work/$name.result.json" <<'PY'
import json, sys
name, rows_path, result_path = sys.argv[1:4]
rows = json.load(open(rows_path))
result = json.load(open(result_path))
assert result["fail"] == result["total"] == len(rows), f"{name}: some invalid rows passed"
by_index = {r["record"]: r for r in result["records"]}
for i, row in enumerate(rows):
    broken = row["broken_rule"]["field"]
    fields = {v["field"] for v in by_index[i]["violations"]}
    assert broken in fields, f"{name}: row {i} was rejected, but not for '{broken}' ({sorted(fields)})"
print(f"{name}: {len(rows)} of {len(rows)} invalid rows rejected, each for its labeled rule")
PY

  cases="tests/must-reject/$name.json"
  if [ -f "$cases" ]; then
    code=0
    "$CONTRACTGATE_BIN" test --contract "$contract" --data "$cases" --format json --quiet \
      > "$work/$name.cases.json" || code=$?
    [ "$code" -eq 1 ] || { echo "$name: a must-reject case was accepted (exit $code)"; exit 1; }
    python3 - "$name" "$work/$name.cases.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[2]))
assert r["fail"] == r["total"], f"{sys.argv[1]}: a must-reject case passed"
print(f"{sys.argv[1]}: {r['total']} of {r['total']} must-reject cases rejected")
PY
  fi
done

echo "negative-tests: all contracts passed"
