#!/usr/bin/env bash
# semantic-search-demo.sh: demo the RFC-122 semantic contract search
# prototype against real contracts in a NightMoose test org.
#
# Usage:
#   CONTRACTGATE_API_KEY=cg_... bash scripts/semantic-search-demo.sh
#
# Env:
#   CONTRACTGATE_API_KEY   required. Never printed.
#   CONTRACTGATE_BASE_URL  defaults to https://contractgate-api-staging.fly.dev
#
# The feature is off everywhere except staging (CONTRACT_SEARCH_ENABLED).
# If it is off on the target deployment, this script says so and exits 0
# instead of failing.
set -euo pipefail

API_KEY="${CONTRACTGATE_API_KEY:-}"
BASE_URL="${CONTRACTGATE_BASE_URL:-https://contractgate-api-staging.fly.dev}"

if [[ -z "$API_KEY" ]]; then
  echo "ERROR: set CONTRACTGATE_API_KEY (a NightMoose test-org key)" >&2
  exit 1
fi

if ! command -v jq >/dev/null 2>&1; then
  echo "ERROR: jq is required" >&2
  exit 1
fi

H=(-H "x-api-key: $API_KEY" -H "Content-Type: application/json")

bold()  { printf '\e[1m%s\e[0m\n'  "$1"; }
green() { printf '\e[32m%s\e[0m\n' "$1"; }
red()   { printf '\e[31m%s\e[0m\n' "$1"; }

# Issues a request and leaves the HTTP status in $STATUS and the JSON body
# in $BODY, without ever echoing the request headers (which carry the key).
request() {
  local method="$1" path="$2" data="${3:-}"
  local resp
  if [[ -n "$data" ]]; then
    resp=$(curl -s -w '\n__STATUS__%{http_code}' -X "$method" "$BASE_URL$path" "${H[@]}" -d "$data")
  else
    resp=$(curl -s -w '\n__STATUS__%{http_code}' -X "$method" "$BASE_URL$path" "${H[@]}")
  fi
  STATUS="${resp##*__STATUS__}"
  BODY="${resp%__STATUS__*}"
}

bold "Semantic contract search demo: $BASE_URL"

# ── 0. Reindex the caller's org ──────────────────────────────────────────────

bold "Reindexing..."
request POST "/contracts/search/reindex"
if [[ "$STATUS" == "404" ]]; then
  green "Contract search is disabled on this deployment (CONTRACT_SEARCH_ENABLED is off). Nothing to demo."
  exit 0
fi
if [[ "$STATUS" == "503" ]]; then
  green "Contract search schema is not installed on this database yet (migration 055 pending). Nothing to demo."
  exit 0
fi
if [[ "$STATUS" != "200" ]]; then
  red "Reindex failed ($STATUS): $(echo "$BODY" | jq -c . 2>/dev/null || echo "$BODY")"
  exit 1
fi
echo "$BODY" | jq -r '"  indexed=\(.indexed) skipped_no_stable_version=\(.skipped_no_stable_version) total_contracts=\(.total_contracts)"'

# ── 1. Pick a sample contract from the org to anchor related/duplicates ─────

request GET "/contracts"
SAMPLE_ID=$(echo "$BODY" | jq -r '[.[] | select(.latest_stable_version != null)][0].id // empty')
SAMPLE_NAME=$(echo "$BODY" | jq -r '[.[] | select(.latest_stable_version != null)][0].name // empty')

if [[ -z "$SAMPLE_ID" ]]; then
  green "No contract with a stable version in this org, nothing to anchor related/duplicates on."
else
  bold "Related to '$SAMPLE_NAME' ($SAMPLE_ID)..."
  request GET "/contracts/search/related?contract_id=$SAMPLE_ID&limit=5"
  if [[ "$STATUS" == "200" ]]; then
    echo "$BODY" | jq -r '.results[] | "  \(.name)  id=\(.contract_id)  similarity=\(.similarity)"'
  else
    red "  related failed ($STATUS)"
  fi

  bold "Duplicates/conflicts for '$SAMPLE_NAME' ($SAMPLE_ID)..."
  request GET "/contracts/search/duplicates?contract_id=$SAMPLE_ID"
  if [[ "$STATUS" == "200" ]]; then
    echo "$BODY" | jq -r '
      (.likely_duplicates[]? | "  duplicate: \(.name)  id=\(.contract_id)  similarity=\(.similarity)  \(.reason)"),
      (.likely_conflicts[]?  | "  conflict:  \(.name)  id=\(.contract_id)  similarity=\(.similarity)  \(.reason)")
    '
    if [[ "$(echo "$BODY" | jq '(.likely_duplicates | length) + (.likely_conflicts | length)')" == "0" ]]; then
      echo "  none found above the similarity/overlap bar"
    fi
  else
    red "  duplicates failed ($STATUS)"
  fi
fi

# ── 2. Suggest a contract from a sample event ────────────────────────────────

bold "Suggest from a sample event..."
SAMPLE_EVENT='{"name":"user_signup_demo","samples":[{"user_id":"u_demo_001","email":"demo@example.com","plan":"pro","signed_up_at":"2026-11-30T00:00:00Z"}]}'
request POST "/contracts/search/suggest" "$SAMPLE_EVENT"
if [[ "$STATUS" == "200" ]]; then
  echo "$BODY" | jq -r '"  field_count=\(.field_count) sample_count=\(.sample_count) close_match=\(.close_match) floor=\(.similarity_floor)"'
  echo "$BODY" | jq -r '.nearest[] | "  nearest: \(.name)  id=\(.contract_id)  similarity=\(.similarity)  overlapping_fields=\(.overlapping_fields)"'
else
  red "  suggest failed ($STATUS)"
fi

green "Done."
