#!/usr/bin/env bash
# Fails if dashboard/package.json's version drifts from [package].version in
# Cargo.toml. The dashboard header and sidebar show NEXT_PUBLIC_APP_VERSION,
# which next.config.ts sets from package.json; the gateway's GET /health
# reports the Cargo.toml version. The two bumps were already missed once in
# the same release, so this check runs in CI rather than relying on review.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

CARGO_VERSION=$(grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')
DASHBOARD_VERSION=$(node -p "require('${REPO_ROOT}/dashboard/package.json').version")

echo "Cargo.toml version         : ${CARGO_VERSION}"
echo "dashboard/package.json     : ${DASHBOARD_VERSION}"

if [[ "${CARGO_VERSION}" != "${DASHBOARD_VERSION}" ]]; then
  echo "::error::dashboard/package.json version ${DASHBOARD_VERSION} != Cargo.toml version ${CARGO_VERSION}."
  echo "Bump dashboard/package.json (and the two version fields at the top of dashboard/package-lock.json) to match."
  exit 1
fi
