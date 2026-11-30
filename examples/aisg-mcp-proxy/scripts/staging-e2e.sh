#!/usr/bin/env bash
# Staging end-to-end check, the way a real user would run this example
# against a live gateway. Not run by `npm test`, `demo:fail`, or `demo:pass`,
# and not run by CI (no staging secret is wired into
# .github/workflows/aisg-mcp-proxy.yml on purpose). Run this by hand with the
# NightMoose test-org key, never a customer org key.
#
#   export CONTRACTGATE_API_KEY=cg_live_...   # test-org key only
#   export CONTRACTGATE_BASE_URL=https://contractgate-api-staging.fly.dev
#   export GATE_DRY_RUN=1                     # every egress call stays a dry run
#   ./scripts/staging-e2e.sh
#
# Every egress call is dry_run=1 (checks the value, writes no audit or
# quarantine row). POST /route-check stores nothing regardless. Contract
# deploy is additive: existing contracts are left alone, and a 409 (already
# deployed at this name+version) is treated as success.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

: "${CONTRACTGATE_API_KEY:?export the NightMoose test-org key first, never a customer org key}"
export CONTRACTGATE_BASE_URL="${CONTRACTGATE_BASE_URL:-https://contractgate-api-staging.fly.dev}"
export GATE_DRY_RUN="${GATE_DRY_RUN:-1}"
if [ "$GATE_DRY_RUN" != "1" ]; then
  echo "error: staging-e2e.sh only runs with GATE_DRY_RUN=1" >&2
  exit 1
fi

echo "== deploying the four demo contracts (idempotent) =="
npx tsx src/deploy-contracts.ts

echo
echo "== demo:fail:live (flaky scripted client, real gateway) =="
set +e
npx tsx src/scripted-client.ts --mode flaky --out traces-fail-live.json --live
npx tsx src/submit-route-check.ts --traces traces-fail-live.json
fail_exit=$?
set -e
if [ "$fail_exit" -ne 1 ]; then
  echo "error: expected the flaky run to FAIL (exit 1), got $fail_exit" >&2
  exit 1
fi

echo
echo "== demo:pass:live (fixed scripted client, real gateway) =="
npx tsx src/scripted-client.ts --mode fixed --out traces-pass-live.json --live
npx tsx src/submit-route-check.ts --traces traces-pass-live.json

echo
echo "staging-e2e: FAIL then PASS confirmed against $CONTRACTGATE_BASE_URL"
