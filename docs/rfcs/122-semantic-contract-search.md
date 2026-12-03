# RFC-122: Semantic contract search (prototype)

**Status:** Enabled on staging and prod (paid plans); phases 1-4 implemented on branch
**Date:** 2026-11-30 (updated 2026-12-02)

## Problem

An org with dozens of contracts has no way to find related contracts, spot likely duplicates, or catch a new contract that conflicts with an existing one on overlapping fields. Someone inferring a contract from a sample event also has no signal that a close match already exists.

## Decision

Add an opt-in vector search prototype, off everywhere by default and enabled on staging and prod (paid plans).

- Runtime flag `CONTRACT_SEARCH_ENABLED` (same pattern as `KAFKA_ENABLED` in `src/kafka_ingress.rs`): on only for `1` or `true`. Both `fly.staging.toml` and `fly.toml` (production) set it. When the flag is off every route under `/contracts/search/*` returns 404 before touching the database.
- Embeddings default to vendored **potion-base-8M** (Model2Vec, MIT, 256 dims) loaded with `include_bytes!` from `models/potion-base-8M/` (`embedding_algo = potion-base-8m-v1`). No network at runtime. The hashed-trigram embedder remains as a fail-open fallback if the model fails to load (`hashed-trigram-v1`). Queries filter `embedding_algo` so staging and production rows never mix. Stale rows rebuild lazily per org on search or manual reindex.
- Vectors are stored in Postgres with pgvector (migration `055_contract_search.sql`). The `vector` extension is available but was not installed on the shared Supabase project before this migration. The migration installs it and creates `contract_search_embeddings` only if the extension can actually be created; a Postgres image without the pgvector contrib module (the CI `postgres:16` service, and the self-host/compose `postgres:16-alpine` image) skips the table with a notice and the migration still exits 0. Gateway routes answer 503 when the table is absent, even with the flag on, the same pattern `src/impact.rs` uses for an unapplied migration 054.
- `contract_search_embeddings` is org-scoped, one row per contract, built from its latest *stable* version only. A drafts-only contract (no stable version) is skipped by reindex, since there is no stable shape yet to compare against. RLS is enabled with no anon/authenticated policy, matching `contract_families` (migration 050): only the service-role gateway connection reads or writes it, and every query in `src/contract_search.rs` filters by the caller's `org_id`.
- Similarity ranking runs in Postgres via pgvector's `<=>` (cosine distance) operator; the Rust side never pulls full vectors back just to rank them.
- Duplicate/conflict heuristics (`src/contract_search.rs`) run on the authoritative field definitions read fresh from `contract_versions.parsed_json` at query time. Field-name overlap uses normalized tokens (`cust_id` matches `customer_id`). Thresholds: similarity 0.85, Jaccard overlap 0.5 (calibrated on `tests/fixtures/contract_search_eval`).
- `POST /contracts/search/suggest` returns `close_match: false` when the best neighbor is below the similarity floor (0.40). Sample count and byte caps apply.
- Hosted **Free** plans get `402 plan_limit` (`resource: contract_search`). Paid plans and self-host are allowed. Manual reindex is rate-limited to once per minute per org (`429`). Auto-index runs inline on promote and removes the row on contract delete (fail-open).
- OpenAPI omits search routes when `CONTRACT_SEARCH_ENABLED` is off.

## API

- `GET /contracts/search/related?contract_id=...&limit=`: nearest indexed contracts by embedding similarity.
- `GET /contracts/search/duplicates?contract_id=...`: likely duplicates and likely conflicts.
- `POST /contracts/search/suggest`: body is `{ name?, notes?, samples: [...] }`; returns a YAML sketch and the nearest existing contracts.
- `POST /contracts/search/reindex`: rebuilds the caller org's embedding index; used by the demo script.

All four require the existing API key and are scoped to the caller's org. Soft-deleted contracts (`contracts.deleted_at IS NOT NULL`) never appear in results.

## Dropped from scope

A separate model-serving process, any paid embedding API, and persisting duplicate/conflict pairs as their own table (they are computed on demand from the embeddings table and current field definitions).

## Demo

`scripts/semantic-search-demo.sh` reindexes an org, then walks related, duplicates/conflicts, and suggest-from-sample against real staging contracts. It requires `CONTRACTGATE_API_KEY`, defaults `CONTRACTGATE_BASE_URL` to `https://contractgate-api-staging.fly.dev`, and never prints the key.
