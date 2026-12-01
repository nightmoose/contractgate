# RFC-122: Semantic contract search (prototype)

**Status:** Draft, staging only
**Date:** 2026-11-30

## Problem

An org with dozens of contracts has no way to find related contracts, spot likely duplicates, or catch a new contract that conflicts with an existing one on overlapping fields. Someone inferring a contract from a sample event also has no signal that a close match already exists.

## Decision

Add an opt-in vector search prototype, off everywhere by default and enabled only on staging.

- Runtime flag `CONTRACT_SEARCH_ENABLED` (same pattern as `KAFKA_ENABLED` in `src/kafka_ingress.rs`): on only for `1` or `true`. `fly.staging.toml` sets it; `fly.toml` (production) does not. When the flag is off every route under `/contracts/search/*` returns 404 before touching the database.
- Embeddings are a deterministic hashed-character-trigram vector (`src/contract_search_embed.rs`): lowercase, split into character trigrams, hash each into one of 256 signed buckets, L2-normalize. No network call, no paid API (OpenAI, Anthropic, Voyage, Cohere, etc. are out of scope for this change), no model download. The same text always produces the same vector. This measures lexical overlap, not learned semantics. It is a prototype signal for finding related/duplicate/conflicting contracts, not a trained sentence-embedding model. A real embedding model (e.g. all-MiniLM-L6-v2) stayed out of this change: pulling in a local-inference crate and model weights is a larger, separate decision about binary size and build time, and the hashed vector is good enough to demo related/duplicate/conflict/suggest against real contracts.
- Vectors are stored in Postgres with pgvector (migration `055_contract_search.sql`). The `vector` extension is available but was not installed on the shared Supabase project before this migration. The migration installs it and creates `contract_search_embeddings` only if the extension can actually be created; a Postgres image without the pgvector contrib module (the CI `postgres:16` service, and the self-host/compose `postgres:16-alpine` image) skips the table with a notice and the migration still exits 0. Gateway routes answer 503 when the table is absent, even with the flag on, the same pattern `src/impact.rs` uses for an unapplied migration 054.
- `contract_search_embeddings` is org-scoped, one row per contract, built from its latest *stable* version only. A drafts-only contract (no stable version) is skipped by reindex, since there is no stable shape yet to compare against. RLS is enabled with no anon/authenticated policy, matching `contract_families` (migration 050): only the service-role gateway connection reads or writes it, and every query in `src/contract_search.rs` filters by the caller's `org_id`.
- Similarity ranking runs in Postgres via pgvector's `<=>` (cosine distance) operator; the Rust side never pulls full vectors back just to rank them.
- Duplicate/conflict heuristics (`src/contract_search.rs`) run on the authoritative field definitions read fresh from `contract_versions.parsed_json` at query time, not on data cached in the embeddings table. A candidate is flagged only above a high similarity bar (0.85) and a high field-name-overlap bar (Jaccard 0.5). Above that bar: agreement on every overlapping field's type, required flag, pattern, and enum is a likely duplicate; disagreement on any of those is a likely conflict.
- `POST /contracts/search/suggest` reuses the existing CSV/JSON inference engine (`infer::infer_fields_from_objects_pub`) to build the field list and YAML sketch from the sample, then embeds the inferred name/fields and returns the closest indexed contracts. It does not rebuild inference or merge neighbor fields into the sketch; the sketch is the sample's own shape.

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
