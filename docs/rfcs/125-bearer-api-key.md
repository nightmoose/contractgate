# RFC-125: Accept API keys over Authorization: Bearer

**Status:** Shipped
**Date:** 2026-12-30
**Depends on:** RFC-066 (DB-backed API keys, no env-var master key)

## Problem

`x-api-key` is the only header `require_api_key` accepts for a DB-backed API
key. A `cg_live_…` / `cg_test_…` key sent as `Authorization: Bearer` was
deliberately rejected with 401, on the theory that Bearer belongs to the
dashboard's Supabase session JWTs. Some HTTP clients and agent frameworks
default to `Authorization: Bearer` for every credential and have no easy way
to add a second header, so this was a needless integration failure. Activation
scope item D (`/workspace/nmb-dcg-lead/scopes/2026-12-30-activation-fixes.md`)
tracks it as small and self-contained.

## Decision

`require_api_key` (`src/main.rs`) now treats a Bearer value shaped like a
DataContractGate key (`cg_live_…` / `cg_test_…`, same prefix check as
`api_key_auth::looks_like_api_key`) as the same credential as `x-api-key`,
merged before any validation runs. Everything downstream — the key cache,
expiry, the sandbox route allowlist, per-key rate limits,
`allowed_contract_ids`, and the per-IP auth-failure budget — is the single
existing branch; neither header gets its own code path.

- **Both headers present, same key:** accepted once, normally.
- **Both headers present, different keys:** 400 (`BadRequest`), not a silent
  pick of one. Matches the existing convention for other header/query pairs
  that must agree (`X-On-Fail` vs `on_fail`, `X-Batch-Id` vs `batch_id`).
- **Bearer key present, fails validation (unknown, revoked, expired,
  malformed):** 401, exactly like a bad `x-api-key` — same negative-cache and
  per-IP failure-limit behavior. It never falls through to JWT verification
  or to the `CONTRACTGATE_DEV_NO_AUTH` bypass.
- **Bearer value not key-shaped:** unchanged — verified as a Supabase session
  JWT, the dashboard's existing path.

`AppError::ApiKeyInBearer` is removed: the message it carried ("send API keys
in the x-api-key header, not Authorization: Bearer") is no longer true, and a
non-key-shaped Bearer value that also fails JWT verification already returns
a plain 401 through the existing JWT error path.

`request_log::key_prefix_from_headers` gains the same Bearer check so
`api_request_log` and the structured request-log line record the identical
12-character key prefix no matter which header carried the key. It still
never reads past 12 characters and never logs a JWT (a JWT never matches the
`cg_live_`/`cg_test_` shape).

## Files

- `src/main.rs` (`require_api_key`)
- `src/api_key_auth.rs` (new shared `looks_like_api_key`)
- `src/request_log.rs` (`key_prefix_from_headers`)
- `src/error.rs` (`ApiKeyInBearer` removed)
- `src/v1_ingest.rs` (OpenAPI: `ApiKeyAuth` scheme description, ingest/egress
  `X-Api-Key` parameter descriptions)
- `docs/auth-reference.md`, `docs/llms.txt`

## Out of scope

Dashboard Supabase JWT handling is unchanged. No database migration. No
change to `aischemagate-www` or any other repository.
