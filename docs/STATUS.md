# RFC Status Index

All RFCs in `docs/rfcs/`. Status derived from each RFC's frontmatter. **Shipped** = code merged to main; **Accepted** = design
signed off (may be planning docs or UI-only); **Draft** = under review;
**Superseded** = replaced by a later RFC.

Internal tooling (the admin app and its RFC-088), maintenance logs and review
worklists are kept outside this public repository; RFCs that cite them refer to
them by name only.

> RFC-001 was used for two separate topics; see rows 001a–001c.

| RFC | Title | Status |
|---|---|---|
| 001a | [Batch Ingest](rfcs/001-batch-ingest.md) | Accepted |
| 001b | [Org-Scoped Tenancy](rfcs/001-org-scoped-tenancy.md) | Accepted |
| 001c | [Org Isolation Verification Runbook](rfcs/001-org-scoped-tenancy-verification.md) | Accepted |
| 002 | [Contract Versioning](rfcs/002-versioning.md) | Accepted |
| 003 | [Manual Replay Quarantine](rfcs/003-auto-retry.md) | Accepted |
| 004 | [PII Masking at Ingest](rfcs/004-pii-masking.md) | Accepted |
| 005 | [Python SDK](rfcs/005-python-sdk.md) | Accepted |
| 006 | [Multi-Format Contract Inference](rfcs/006-inference-formats.md) | Accepted |
| 007 | [CLI + GitOps Core](rfcs/007-cli-gitops-core.md) | Superseded by RFC-014 |
| 008 | [Breaking-Change Story](rfcs/008-breaking-change-story.md) | Superseded by RFC-015 |
| 009 | [Observability Quick Wins](rfcs/009-observability-quick-wins.md) | Superseded by RFC-016 |
| 010 | [Self-Hosted Basics](rfcs/010-self-hosted-basics.md) | Superseded by RFC-017 |
| 011 | [SDK Rollout (TS, Go, Java)](rfcs/011-sdk-rollout.md) | Superseded by RFC-018 |
| 012 | [Templates + Marketplace](rfcs/012-templates-marketplace.md) | Superseded by RFC-017 |
| 013 | [Multi-Tenant SaaS](rfcs/013-multitenant-saas.md) | Superseded (deferred) |
| 014 | [CLI Core + GitHub Actions Workflow](rfcs/014-cli-core.md) | Accepted |
| 015 | [Breaking-Change Demo Arc](rfcs/015-breaking-change-demo.md) | Draft |
| 016 | [Observability v1 (Metrics Only)](rfcs/016-observability-v1.md) | Shipped |
| 017 | [Onboarding Stack (Compose + Demo Seeder)](rfcs/017-onboarding-stack.md) | Accepted |
| 018 | [TypeScript SDK](rfcs/018-typescript-sdk.md) | Shipped (v0.2.0) |
| 019 | [CI + Release Pipeline](rfcs/019-ci-release-pipeline.md) | Accepted |
| 020 | [Dashboard Polish](rfcs/020-dashboard-polish.md) | Accepted |
| 021 | [REST/HTTP Bulk Ingest](rfcs/021-bulk-ingest-http.md) | Accepted |
| 022 | [Axum 0.7 → 0.8 Upgrade](rfcs/022-axum-0.8-upgrade.md) | Shipped |
| 023 | [Demo Mode: Zero-Auth Local Experience](rfcs/023-demo-mode.md) | Shipped |
| 024 | [Brownfield Contract Scaffolder](rfcs/024-brownfield-scaffolder.md) | Shipped |
| 025 | [Kafka Ingress for Hosted DataContractGate](rfcs/025-kafka-ingress.md) | Shipped |
| 026 | [AWS Kinesis Ingress](rfcs/026-kinesis-ingress.md) | Shipped |
| 027 | [Disclosed Reddit Bot](rfcs/027-reddit-bot.md) | Accepted |
| 028 | [Contract Queryability](rfcs/028-contract-queryability.md) | Accepted |
| 029 | [Egress Validation](rfcs/029-egress-validation.md) | Shipped |
| 030 | [Egress PII & Leakage Guard](rfcs/030-egress-pii-leakage-guard.md) | Shipped |
| 031 | [Provider Data-Quality Scorecard](rfcs/031-provider-data-quality-scorecard.md) | Shipped |
| 032 | [Contract Sharing & Publication](rfcs/032-contract-sharing-publication.md) | Shipped |
| 033 | [Provider-Consumer Collaboration](rfcs/033-provider-consumer-collaboration.md) | Shipped |
| 034 | [Public Data Source Contracts + Forking](rfcs/034-public-data-source-contracts.md) | Shipped |
| 035 | [CSV Contract Inference](rfcs/035-csv-contract-inference.md) | Shipped |
| 036 | [Source-First New Contract Flow](rfcs/036-source-first-contract-creation.md) | Draft |
| 037 | [API Endpoint as Contract Source (URL Inference)](rfcs/037-api-source-contract-creation.md) | Shipped |
| 038 | MRI API Contracts / envelope stanza (document removed) | Draft |
| 039 | [Supabase-JWT Dashboard Auth](rfcs/039-supabase-jwt-auth.md) | Accepted |
| 040 | [Fix RLS on contract_versions + quarantine_events](rfcs/040-rls-contract-versions-quarantine.md) | Accepted |
| 041 | [API Key Hash Algorithm Docs](rfcs/041-api-key-hash-algorithm-docs.md) | Accepted |
| 042 | [P1 Abuse-Prevention Bundle](rfcs/042-p1-abuse-prevention.md) | Accepted |
| 043 | [RFC-042 Follow-up Fixes + P0-3 Loose Ends](rfcs/043-rfc042-followup-fixes.md) | Accepted |
| 044 | [Native `date` Field Type](rfcs/044-date-type.md) | Accepted |
| 045 | [Plan-Based Feature Gating](rfcs/045-plan-gating.md) | Accepted |
| 046 | [API Workbench](rfcs/046-api-workbench.md) | Shipped |
| 047 | [Backend Org Scoping (IDOR fix)](rfcs/047-backend-org-scoping.md) | Accepted |
| 048 | [Remove Trusted x-org-id Header](rfcs/048-drop-x-org-id-header-trust.md) | Accepted |
| 049 | [SSRF Redirect Hardening](rfcs/049-ssrf-redirect-hardening.md) | Accepted |
| 050 | [CORS Origin Allowlist](rfcs/050-cors-origin-allowlist.md) | Accepted |
| 051 | [API-Key Cache Hardening](rfcs/051-api-key-cache-hardening.md) | Accepted |
| 052 | [Periodic Supabase JWKS Refresh](rfcs/052-jwks-refresh.md) | Accepted |
| 053 | [Real `/health` with DB Probe](rfcs/053-health-check-db-probe.md) | Accepted |
| 054 | [Lock-Poison Recovery](rfcs/054-lock-poison-recovery.md) | Accepted |
| 055 | [Fix CI sqlx-cli Version Drift](rfcs/055-ci-sqlx-toolchain-fix.md) | Accepted |
| 056 | [Server-Side API Key Issuance](rfcs/056-server-side-api-key-issuance.md) | Accepted |
| 057 | [Documentation Completeness for Public Launch](rfcs/057-launch-documentation-completeness.md) | Accepted |
| 058 | [12-Month Product Roadmap (2026 H2 – 2027 H1)](rfcs/058-twelve-month-roadmap.md) | Draft |
| 059 | [Open-Core Split: Architecture & Licensing](rfcs/059-open-core-split.md) | Draft (shelf) |
| 060 | [LicenseManager Protocol + SaaS Validation](rfcs/060-license-manager-protocol.md) | Draft (shelf) |
| 061 | [Rust `enterprise` Cargo Feature Flag](rfcs/061-rust-enterprise-feature-flag.md) | Deferred |
| 062 | [Rust Enterprise: SSO/SAML + Audit Export](rfcs/062-rust-enterprise-sso-saml-audit-export.md) | Deferred |
| 063 | [Maven Multi-Module Restructure of `connect/`](rfcs/063-maven-multimodule-connect.md) | Deferred |
| 064 | [Kafka Connect SMT: Dynamic Reload + DLQ Routing](rfcs/064-java-enterprise-smt-features.md) | Accepted |
| 065 | [Ingest/Egress Contract-Scope Enforcement](rfcs/065-ingest-egress-contract-scope.md) | Accepted |
| 066 | [Remove Legacy env-var `API_KEY` Master Key](rfcs/066-remove-legacy-api-key.md) | Implemented |
| 067 | [Request-Path Panic Hardening](rfcs/067-request-path-panic-hardening.md) | Implemented |
| 068 | [Run Org-Isolation DB Tests in CI](rfcs/068-org-isolation-tests-in-ci.md) | Implemented |
| 069 | [Unit Coverage for Untested Pure Functions](rfcs/069-pure-fn-unit-coverage.md) | Implemented |
| 070 | [Org-Scope Tests for Version-Mutating Storage Fns](rfcs/070-version-mutation-org-scope-tests.md) | Implemented |
| 071 | [Coverage Ratchet Gate](rfcs/071-coverage-ratchet-gate.md) | Implemented |
| 072 | [Quarantine→Replay Race-Guard Test](rfcs/072-quarantine-replay-race-guard-test.md) | Implemented |
| 073 | [Org-Isolation Test in Compose-Smoke](rfcs/073-org-isolation-test-in-compose-smoke.md) | Implemented |
| 074 | [Org-Ownership Enforcement on Data Plane (latent P0-class)](rfcs/074-org-ownership-enforcement-data-plane.md) | Implemented |
| 075 | [Auth-On Isolation Test Lane](rfcs/075-auth-on-isolation-test-lane.md) | Shipped |
| 076 | [`contractgate test`: Local Contract Dry-Run](rfcs/076-contract-test-dry-run.md) | Implemented |
| 077 | [RAG-Ingestion Contract Profile](rfcs/077-rag-ingestion-contract-profile.md) | Accepted (examples shipped, engine-validated; GA promotion deferred) |
| 078 | [Cross-Surface Pipeline Walkthrough Template](rfcs/078-pipeline-walkthrough-template.md) | Shipped |
| 079 | [Unify Inference on the Rust Engine](rfcs/079-unify-inference-on-rust-engine.md) | Shipped |
| 080 | [Visual Builder Nested-Object Support](rfcs/080-visual-builder-object-support.md) | Shipped |
| 081 | [Quarantine List + Replay Reconciliation](rfcs/081-quarantine-list-and-replay-reconciliation.md) | Shipped |
| 082 | [Exportable Pilot Report](rfcs/082-exportable-pilot-report.md) | Shipped |
| 083 | [Event Metering + Usage API](rfcs/083-event-metering-and-usage.md) | Shipped (Phases 1–3) |
| 084 | [Slack Lead-Intake Bot](rfcs/084-slack-lead-bot.md) | Shipped |
| 085 | [Org Admin / Team Management](rfcs/085-org-admin-team-management.md) | Shipped |
| 089 | [LLM-Pasteable Onboarding (`/llms.txt` + agent playbook)](rfcs/089-llm-agent-onboarding.md) | Shipped |
| 090 | [Official MCP Server (stdio)](rfcs/090-mcp-server.md) | Shipped (v0.2.0) |
| 091 | [Help Catalog + “What’s this?” Inspect Mode](rfcs/091-whats-this-help-mode.md) | Accepted |
| 092 | [Ralph-native demo stack (Kafi / Driftless / DataContractGate)](rfcs/092-ralph-native-demo.md) | Accepted, partner-ready |
| 093 | [Egress as a first-class door](rfcs/093-egress-first-class.md) | Shipped |
| 105 | [ODCS v3.2 property enums, dual-brand MCP metadata, AISchemaGate guardrails](rfcs/105-odcs-v32-and-guardrail-recipes.md) | Shipped |
| 106 | [Streaming chunk validation](rfcs/106-streaming-chunk-validation.md) | Draft |
| 107 | [Python framework adapters](rfcs/107-python-framework-adapters.md) | Shipped |
| 108 | [MIT-only dependency policy](rfcs/108-mit-only-dependencies.md) | Superseded by RFC-111 |
| 109 | [Drop mode for failing records](rfcs/109-drop-mode.md) | Accepted |
| 110 | [Quarantine by plan](rfcs/110-quarantine-plan-split.md) | Accepted |
| 111 | [Remove the dependency license CI gate](rfcs/111-remove-dependency-license-ci.md) | Accepted |
| 112 | [Per-run quarantine](rfcs/112-quarantine-batch-id.md) | Accepted |
| 113 | [Contract families](rfcs/113-contract-families.md) | Accepted |
| 114 | [Launch: public catalog cache, cheap bad keys, SSR bypass](rfcs/114-launch-catalog-cache-and-auth.md) | Accepted |
| 115 | [Anonymous playground](rfcs/115-anonymous-playground.md) | Accepted |
| 116 | [Downstream impact analysis](rfcs/116-lineage-impact.md) | Accepted |
| 117 | [Synthetic data from a contract](rfcs/117-synthetic-data.md) | Accepted |
| 118 | [Synthetic data v1.1 and cross-field rules](rfcs/118-synthetic-data-v1-1.md) | Accepted |
| 119 | [Batch SQL: dbt test export and check-table](rfcs/119-batch-sql-contracts.md) | Accepted |
| 120 | [dbt YAML import and export](rfcs/120-dbt-yaml-converter.md) | Accepted |
| 121 | [AISchemaGate MCP proxy demo](rfcs/121-aisg-mcp-proxy-demo.md) | Shipped (example) |
| 122 | [Semantic contract search (prototype)](rfcs/122-semantic-contract-search.md) | Enabled on staging and prod (paid plans) |
| 123 | [AISchemaGate streaming validation](rfcs/123-aisg-streaming-validation.md) | Accepted |
| 124 | [Signup key bootstrap](rfcs/124-signup-key-bootstrap.md) | Shipped |
| 125 | [Bearer API key](rfcs/125-bearer-api-key.md) | Shipped |

---

## Status key

| Status | Meaning |
|---|---|
| **Shipped** | Code merged to main; feature is live. RFC frontmatter says "Implemented". |
| **Accepted** | Design signed off, code shipped or in progress. RFC frontmatter says "Accepted". |
| **Shipped (RFC Draft)** | Code shipped and in production, but the RFC document was never formally accepted (frontmatter still says "Draft"). To be rectified in a follow-up. |
| **Draft** | Under review; no code shipped. |
| **Draft (shelf)** | Design is finished and on the shelf, but implementation is intentionally not scheduled: see the RFC's "Build trigger" section for what fires it. |
| **Deferred** | Design exists but implementation is intentionally postponed (typically waiting on an upstream "shelf" RFC to fire, or on validated customer demand). |
| **Superseded** | Replaced by a later RFC listed in the notes column; kept for design context. |

---

*2026-12-30: RFC-125: `require_api_key` now accepts a `cg_live_…` / `cg_test_…` API key sent as `Authorization: Bearer <key>`, merged with `x-api-key` before validation so both spellings share the same cache, expiry, sandbox allowlist, rate limit, `allowed_contract_ids` restriction and auth-failure limiting. Both headers present with different keys return 400; a Bearer key that fails validation returns 401 like a bad `x-api-key`, never falling through to JWT verification or the dev-mode no-auth bypass. `request_log::key_prefix_from_headers` logs the same 12-character prefix regardless of which header carried the key. `AppError::ApiKeyInBearer` is removed (no longer accurate). Dashboard Supabase JWT handling is unchanged. No migration. See `docs/rfcs/125-bearer-api-key.md`.*

*2026-12-30: RFC-124: a new user's first authenticated dashboard view auto-issues a permanent API key (one per org, owners only, orgs created on or after `2026-12-31T00:00:00Z`, skipping sandbox orgs and any org with an existing key) and shows it once with a copyable terminal script that deploys a starter contract and makes one `dry_run=true` call to `/v1/ingest` (DataContractGate) or `/egress` (AISchemaGate) against the dashboard's own `NEXT_PUBLIC_API_URL`. `public.bootstrap_signup_key()` (migration `064_signup_key_bootstrap.sql`) issues or, on explicit request, replaces the key atomically under an advisory lock; a missing migration degrades to `{ issued: false }` rather than breaking sign-in. Kill switch `AUTO_SIGNUP_KEY_ENABLED=false`, default on. See `docs/rfcs/124-signup-key-bootstrap.md`.*

*2026-12-22: `POST /v1/sandbox/key`, unauthenticated: mints an ephemeral `sandbox`-plan org plus one `cg_live_` key good for 48h, so a coding agent can deploy -> ingest -> egress with zero human signup. Capped at 3 mints per IP per rolling 24h (`sandbox_key_mints` table), 2 req/s burst 5 per key, 500 events/day (a daily variant of the RFC-083 monthly counter), 3 contracts (the existing Free cap), and a deny-by-default route allowlist enforced in `require_api_key` (`src/sandbox.rs::sandbox_route_allowed`). `api_keys.user_id` is now nullable (sandbox keys have no human owner) rather than a fabricated `auth.users` row; `orgs.expires_at` / `api_keys.expires_at` are additive NULL-default columns. A 15-minute background task (plus an optional pg_cron hook) hard-deletes expired sandbox orgs. Migration `062_sandbox_keys.sql`. No new RFC. See `docs/sandbox-key-reference.md`.*

*2026-12-22: Fixed `cleanup_expired_sandbox_orgs()` aborting entirely (live on staging) when an expired sandbox org had deployed a contract: `POST /contracts/deploy` inserts `contract_versions` as `state = 'stable'` directly, and the `contract_versions_deletable_draft_only` trigger raised `P0001` on the resulting `ON DELETE CASCADE` from `contracts`, which the cleanup function's exception handler (only catching `foreign_key_violation`) didn't catch — so no expired sandbox org, not just the one that deployed, ever got cleaned up. `contract_versions_delete_guard()` now additionally allows deleting a non-draft version when it resolves (via `contract_id` -> `contracts.org_id` -> `orgs.plan`) to a `sandbox`-plan org; every other org keeps the original draft-only protection unchanged. `cleanup_expired_sandbox_orgs()` now deletes a sandbox org's `contract_versions` explicitly before its `contracts` rows (so that join still resolves), and wraps each org's cleanup in its own sub-transaction so one org's failure (`RAISE WARNING`, logged) can't block the rest of the batch. Migration `063_sandbox_cleanup_stable_versions.sql`, additive only (`CREATE OR REPLACE` on both functions). No new RFC.*

*2026-12-02: RFC-122: `CONTRACT_SEARCH_ENABLED` flag turned on in production `fly.toml` (paid plans; Free gets 402 plan_limit). Model potion-base-8M loads lazily on first use (about 70 MB). Rollback: set the flag to `false` or remove it from `fly.toml`. See `docs/rfcs/122-semantic-contract-search.md`.*

*2026-12-02: RFC-122 phases 5 and 6: dashboard Related tab, promote and wizard similar-contract hints, shared `dashboard/lib/contract-search` client with plan and disable handling; MCP `find_similar_contracts` and `similar_contracts` on `infer_contract`; Python and TypeScript SDK search methods; `docs/contract-search-reference.md` and llms index entry. Backend flag and plan gate ship separately.*

*2026-12-02: RFC-122 phases 1-4 (staging branch): vendored potion-base-8M embeddings (`potion-base-8m-v1`, trigram fallback), eval fixture under `tests/fixtures/contract_search_eval`, plan gate (`contract_search`, paid/self-host), auto-index on promote, reindex hygiene (stale row delete, 1/min rate limit, `embedding_algo` filter), suggest `close_match` floor 0.40. No migration change. Demo: `scripts/semantic-search-demo.sh`. See `docs/rfcs/122-semantic-contract-search.md`.*

*2026-12-14: Agent self-check gates. `examples/agent-gates/` checks an AI agent's status report, done claim, or outgoing post against three contracts before the claim goes any further. `agent_gate.py status` reads a STATE.md block whose heading is `END STATE (YYYY-MM-DD, H:MM AM/PM ET): UNFINISHED`, and `done --verify` checks a github.com evidence URL through the GitHub API. Other evidence URLs stay https-only, with private and shared addresses refused, including across redirects; `198.18.0.0/15` is accepted only when an HTTP proxy carries the request. The same schema checks run with no account at `/try/agent-gates`. No migration. See `docs/agent-self-check-gates.md`.*

*2026-11-30: RFC-122 (Draft, staging only): semantic contract search prototype. `GET /contracts/search/related`, `GET /contracts/search/duplicates`, `POST /contracts/search/suggest`, and `POST /contracts/search/reindex` are org-scoped and gated by `CONTRACT_SEARCH_ENABLED` (off everywhere by default, on only in `fly.staging.toml`); the flag off returns 404 before any database work. Stored in pgvector; migration `055_contract_search.sql` installs the extension and the org-scoped `contract_search_embeddings` table only when the extension is available. Demo: `scripts/semantic-search-demo.sh`. See `docs/rfcs/122-semantic-contract-search.md`.*

*2026-11-30: RFC-121: `examples/aisg-mcp-proxy`, a documented example (not a hosted service) that puts the existing AISchemaGate tool gate at the protocol layer: a local proxy that is the only MCP server an agent host sees, gating every `tools/call`'s arguments and result against a contract before forwarding either direction, and writing a trace in the exact `POST /route-check` schema. Stdio only in v1, `tmcp` stack pinned to the same versions `mcp/` already uses, no `@modelcontextprotocol/*`. No engine, SDK, or official-MCP-server change. See `docs/integrations/mcp-proxy.md`.*

*2026-11-27: ODCS property names are literal columns. `contractgate synth` on a contract whose fields are `Amount [A]`, `Rate.x`, and `plain` writes those three columns. A dotted name is no longer split into a nested object, so a number field is never emitted as `{}`. Native nested paths such as `customer.address.city` are unchanged. `--schema-object` no longer repeats the note about the other schema objects. `contractgate --version` is the crate version, now 0.4.3. `contractgate synth --synth-config FILE` reads per-field generation hints (distribution, and for strings prefix, suffix, and pattern) that override in-contract hints. Contract min, max, enum, format, and pattern rules still win. No migration. See `docs/synthetic-data-reference.md` and `docs/odcs/using-odcs-directly.md`.*

*2026-11-25: RFC-120, dbt YAML converter. `contractgate export dbt` / `import dbt` and `GET /contracts/{id}/versions/{version}/export/dbt` / `POST /contracts/import/dbt` convert between dbt model contracts (`schema.yml` with `config.contract.enforced`) and DataContractGate contracts. `import dbt --check-against` and `.github/actions/dbt-contract-check` fail a PR on drift. Rules dbt model contracts cannot express travel in `meta.contractgate` for a lossless round-trip. No migration. See `docs/datacontractgate-and-dbt-contracts.md`.*

*2026-11-25: Readiness Review. `contractgate review <file.csv>` infers a draft contract from a CSV, validates every row, and writes contract.yaml, a self-contained DataContractGate-branded report.html (counts, top failing rules, PII flagged and masked, sample rejected rows with reasons), and rejected.csv. `contractgate-py review` wraps the Rust CLI when it is on PATH. Sample CSVs and a sub-10-minute script are in `examples/readiness-review/`. No migration. See `docs/readiness-review-reference.md`.*

*2026-11-25: RFC-119, batch SQL. `contractgate export dbt-tests` and `GET /contracts/{id}/versions/{version}/export/dbt-tests` write dbt `schema.yml` generic tests (`not_null`, `unique`, `accepted_values`) plus singular SQL tests for patterns, formats, ranges, lengths, freshness, and cross-field rules. `contractgate check-table` compiles the same rules into one violation-report query for Postgres, DuckDB, Snowflake, or Databricks; `--execute` runs it against Postgres only. Golden files pin generated SQL. No migration. See `docs/batch-snowflake-databricks-reference.md`.*

*2026-11-26: RFC-116 follow-up: interactive lineage graph. The contract Versions tab's Downstream impact section has a Graph / List toggle. The graph (React Flow + dagre, both MIT) renders every lineage asset and edge for the org, scoped by default to the contract's connected component, colors nodes by the selected version's breaking/safe field changes, shows an edge's field scope on hover, and opens a details panel on click. `GET /contracts/{id}/lineage/graph` returns the org's assets and edges plus `focus_keys` for the contract; `affected[].severity` and `affected[].changes` are new, additive fields on the existing impact response. See `docs/impact-analysis-reference.md`.*

*2026-11-25: synthetic data polish. Free-form string fields get realistic values from their names (email, names, phone, URL, country, ids) when every declared rule still passes; seeded output still repeats. The response adds `generation_ms`. Browsers cache the CORS preflight for 10 minutes. The dashboard tab wakes the API on open, shows a spinner with elapsed time, explains a missing envelope inline, and shows the server's rows-limit error as a form hint. No migration.*

*2026-11-25: RFC-118 v1.2. The validator now enforces patterns inside array items (stricter: such events used to pass) and accepts RFC 3339 strings and float epochs for freshness. Cross-field rules can address array items with `[]` (`lines[].qty lte max_line_qty`). The Python local validator enforces `cross_field`, completeness, freshness, item patterns and `null_as_absent`, checked against Rust on a shared fixture set. Invalid mode repairs other fields to break more rules alone; the rest are skipped with a reason. Gateway, MCP and Python SDK at 0.4.2 (not tagged). Python CLI renamed `contractgate-py`. Dashboard on Next.js 16.4.6. No migration.*

*2026-11-25: RFC-118, synthetic data v1.1. Contracts gain an optional top-level `cross_field:` list (comparisons `lt`/`lte`/`gt`/`gte`/`eq`/`ne` between two fields, and `required_if`), enforced by the validator as `cross_field_violation`. Existing contracts are unchanged. The generator follows and breaks cross-field rules, breaks rules inside array items in invalid mode, wraps rows in the contract envelope on request, and takes an `anchor_time` so freshness repeats with a seed. New dashboard tab and Python `contractgate synth` (SDK 0.4.2, unpublished). No migration. See `docs/cross-field-rules-reference.md`.*

*2026-11-25: RFC-117, synthetic data. `POST /contracts/synth` and `contractgate synth` generate up to 10,000 rows from a contract's rules only (types, required, enum, ranges, lengths, patterns, formats, quality rules, metrics, compliance mode). No stored events are read. Valid rows pass the validator. Invalid rows each break exactly one rule and carry a `broken_rule` label. A rule that cannot be met returns an error naming it. Deterministic for a seed. No migration. See `docs/synthetic-data-reference.md`.*

*2026-11-19: RFC-116: downstream impact analysis. An org registers lineage (dbt `manifest.json` or an edge list). Proposing or publishing a contract version stores which downstream assets are affected and which field changes are breaking, with a plain-English sentence per asset. The graph is Postgres. Free orgs get HTTP 402 and no asset data. Pro + Impact (`orgs.plan = impact`) has every Pro gate plus impact analysis. Enterprise is entitled too. Pro is not. The lists and caps are constants in `src/plan.rs`. Migration `054_lineage_impact.sql` must be applied before the feature serves data. The gateway still boots without it. See `docs/impact-analysis-reference.md`.*

*2026-11-14: RFC-115: logged-out visitors can run the playground. `POST /public/playground/validate` compiles the posted YAML, validates one event, and writes nothing. It is limited to 1 request/second per client IP with a burst of 8 and a 64 KiB body. The dashboard playground no longer shows the sample preview to anonymous visitors. See `docs/public-playground-reference.md`.*

*2026-11-14: RFC-113 follow-up: `POST /public-contract-families/{id}/fork` copies a public family into the caller's org in one transaction (one private contract per link, `parent_public_contract_id` set, private family with the same chain). Hosted Free that would pass the 3-contract cap gets `402 plan_limit` and no rows. The catalog family page has Fork this pipeline (signed-out visitors go to sign-up). The dashboard lists private families, shows the chain, and can add the next contract. Migration `052_shopify_and_ga4_contract_families.sql` seeds `shopify-orders-pipeline` and `ga4-events-pipeline`. 050 is unchanged. See `docs/contract-families-reference.md`.*

*2026-11-11: RFC-114 follow-up: `GET /published/{ref}` uses the same 60-second anonymous cache as the other public reads. The link token stays in the cache key. Publish, deprecation, and revoke drop cached published and catalog entries. `GET /public-contracts/{slug}` and its `/yaml` and `/odcs` variants use the public per-IP limiter (429 with `Retry-After`, `X-DCG-SSR-Token` bypass). The Python local validator accepts `type: date` and `type: timestamp` with the Rust engine's calendar and RFC 3339 rules.*

*2026-11-10: RFC-114: anonymous public catalog GETs are cached in the API process for 60 seconds and send `Cache-Control: public, max-age=60, s-maxage=300, stale-while-revalidate=600`. Credentialed requests are not cached. A rejected API key is remembered for 60 seconds under its SHA-256 (a key created after that rejection works once the entry expires). Each client IP may fail authentication 30 times a minute; the next failure is HTTP 429. `CONTRACTGATE_TRUSTED_SSR_TOKEN`, when set on the API and the dashboard, lets server-side catalog fetches skip the public per-IP limit. The Python local validator enforces `format: email`, `uuid`, and `uri`/`url`. See `docs/ops/runbook-production.md`.*

*2026-11-09: RFC-113: contract families. A family is a chain of contracts for one dataset as it changes shape. Each link stores `derived_from` and a boundary of `ingest`, `stage` (between stages), or `egress`. Private families are org-scoped like contract identity. The public catalog seeds the Stripe charges chain (`stripe-charges-pipeline`) and the catalog contract page shows the chain. Migration `050_contract_families.sql`. See `docs/contract-families-reference.md`.*

*2026-11-09: RFC-112: optional `X-Batch-Id` (alias `run_id`) on ingest and egress is stored on `quarantine_events.batch_id`. `GET /quarantine/summary?contract_id=&batch_id=` returns counts by status and direction so dbt (`invocation_id`) and Airflow (`run_id`) can fail a run when `pending` is above zero. The time window remains the fallback for rows with a null `batch_id`. Migration `049_quarantine_batch_id.sql`. See `docs/quarantine-batch-reference.md`.*

*2026-11-05: RFC-111: the dependency license CI gate is removed. The Licenses workflow, the npm and Python license checkers, `docs/LICENSE-EXCEPTIONS.md`, and the `deny.toml` `[licenses]` section are removed. `cargo deny` in CI checks advisories, bans, and sources. The project license stays MIT. Typecheck and build of the TypeScript SDK and the AISchemaGate alias run in the main CI workflow. See `docs/rfcs/111-remove-dependency-license-ci.md`.*

*2026-11-02: Demo improvements: the hosted live stream demo is retired in favour of a self-contained local Docker demo. The gateway drops the five public `/demo/*` SSE routes, the in-process `stream_demo` module, and its request-timeout exemption, so every route now sits inside the one 30s budget. The dashboard `/stream-demo` page is gone and `/stream-demo` 307s to `/playground`. "See it run" now points at the local throughput demo (`docker compose -f docker-compose.kafka-demo.yml up -d` + `cargo run --features demo --bin demo`, dashboard on `localhost:8088`) and the full zero-auth stack (`make demo`). The gateway image publishes to `ghcr.io/contractgate/gateway` on `main` and version tags for a one-line `docker run` quickstart. See `README.md` → "Run the demo locally" and `demo/README.md`.*

*2026-11-14: Agent discovery: `/llms.txt` and `/llms-full.txt` lead with the anonymous playground (`POST /public/playground/validate`) and the curated catalog (`GET /public-contracts`, `GET /public-contract-families`). `GET /catalog` is documented as the org-publication list (empty on the hosted API). The app sitemap lists `/playground`, `/docs`, catalog family pages, and the markdown docs. `/.well-known/security.txt` publishes security@datacontractgate.com (RFC 9116, expires 2027-11-14). The Claude/Cursor plugin runs unpinned `npx -y @nightmoose/contractgate-mcp-server` against `https://api.datacontractgate.com`. No new RFC.*

*2026-10-30: RFC-110: Free quarantine caps (50,000 per organization and 10,000 per contract, shared by DataContractGate and AISchemaGate) live in `src/plan.rs`. A full cap counts new failures under Drops. Hosted Kafka and Kinesis consumers use that decision and do not publish a counted drop to the quarantine topic. Replay and bulk replay return 403 `plan_required`. Migration 046 redacts leftover Free bodies and keeps the rows. A downgrade waits 30 days. See `docs/quarantine-plan-reference.md`.*

*2026-10-30: RFC-109: failing records can be counted and not stored (`on_fail: drop`). Quarantine stays the default for DataContractGate and AISchemaGate. The safety cap is watch-only until enforcement is enabled. Drop counts are minute buckets kept 30 days. See `docs/drop-mode-reference.md`.*

*2026-10-30: RFC-108: dependency licenses allow MIT, ISC, BSD-2-Clause, BSD-3-Clause, and 0BSD. The MCP server uses `tmcp` (MIT) with `@tmcp/transport-stdio` and `@tmcp/adapter-zod`. `cargo deny` uses that allow list, and a `MIT OR …` crate still passes because MIT can be selected. npm and Python use the same licenses. Python names them with the pip-licenses classifier strings. Everything else is listed in `docs/LICENSE-EXCEPTIONS.md`. A pull request that changes a manifest or lockfile runs the check, and so does a weekly schedule.*

*2026-10-28: RFC-107: PyPI `aischemagate` 0.5.0 adds optional LangChain and LlamaIndex output parsers and an Instructor hook. Each calls the existing egress helper (`POST /egress/{contract_id}`, contract names via `GET /contracts`). The Instructor hook runs that structural check before Pydantic field validation. Streaming chunk validation stays RFC-106 (Draft) and is not implemented.*

*2026-10-27: RFC-106 (Draft): streaming chunk validation for AISchemaGate. A gate session appends each chunk (not the accumulated payload) and/or the same parser ships as WASM/FFI. `AISchemaGate.wrapStream` on `@nightmoose/aischemagate`, and `AISchemaGate.wrap_stream` on PyPI `aischemagate`, wrap an OpenAI `stream=True` iterator or Anthropic `messages.stream()` with `onValidationError` of `drop`, `throw`, or `repair`. Unrepairable chunks stop the provider after a caller-set budget. A speculative snapshot auto-closes brackets so a UI can parse the partial object. No code. Implementation waits on a UI mockup and owner approval.*

*2026-10-23: RFC-105: ODCS import accepts `apiVersion` v3.1.0 and v3.2.0 and maps a property-level `enum` (scalar list or `{value}` objects, including an empty list and mixed or duplicate entries) onto the field constraint. `x-cg-enum` still wins over the property `enum` and over `invalidValues` / `validValues`. Export stays v3.1.0. The MCP registry listing names DataContractGate and AISchemaGate, and Smithery's default gateway is `https://api.datacontractgate.com`. `@nightmoose/aischemagate` gains `aischemagateGuardrail` (`wrapGenerate`) and `validateStructuredOutput`. Guides cover the Vercel AI SDK, Pydantic / Instructor, and LangGraph. Recipes cover a webhook quarantine firewall, a Dagster / Prefect gate, and quarantine replay.*

*2026-10-07: v0.2.0 released (2026-10-01) to every channel: GitHub Release (CLI for 4 targets), PyPI `contractgate`, npm `@nightmoose/contractgate-sdk` (RFC-018) and `@nightmoose/contractgate-mcp-server` (RFC-090; the old `@contractgate/mcp-server` is deprecated), and the MCP Registry as `io.github.nightmoose/contractgate`. RFC-093 (egress as a first-class door) is on main. Release pipeline is idempotent and retryable; see the header of `.github/workflows/release.yml`.*

*2026-11-26: `contractgate diff` added (RFC-015 drift half): compares local contract YAML with the latest stable version on the gateway, changes nothing, exits 0 (no drift), 1 (drift or not deployed) or 2 (check could not run). Field-level changes reuse the `POST /contracts/diff` logic, now in `src/contract_diff.rs`. Tests in `tests/cli_diff.rs`; reference at `docs/cg-diff-reference.md`. The severity taxonomy and `--strict` flag of RFC-015 are not part of this change.*

*2026-08-23: RFC-090: official stdio MCP server at `mcp/` (`npx -y @contractgate/mcp-server`). Tools wrap existing gateway routes (infer, dry-run ingest / playground, deploy, quarantine, list). No engine changes. Reference: `docs/mcp-reference.md`, served raw at `/mcp-reference.md`.

*2026-09-11: RFC-091: dashboard “What’s this?” inspect mode. Help catalog + `HelpTarget` on sidebar/page headers/dense controls; `?` / Esc; empty-state first-run on Dashboard / Contracts / Audit. No engine changes. Reference: `docs/help-mode-reference.md`.

*2026-08-13: RFC-089 shipped: `docs/llm-integration.md` (agent-executable integration playbook) and `docs/llms.txt`, copied into `dashboard/public/` by a prebuild step and served raw at `app.datacontractgate.com/llm-integration.md` + `/llms.txt`; `datacontractgate.com` 307s to both, and the marketing site carries a copy-the-prompt block. Drift gate `tests/llm_docs_test.rs` asserts every endpoint the playbook cites exists in the router and that its example contract compiles. Same branch also replaced the CI migration file-count sentinel with a filename-contract check (contiguous NNN_ prefixes, no duplicates) plus `.github/workflows/migration-drift.yml`, which compares the prod ledger to `supabase/migrations/` daily: the check that would have caught 033/034 being applied-but-untracked. Migration 035 is held (listed in `supabase/unapplied-migrations.txt`) pending a re-audit against current signups.*

*Last updated: 2026-07-16: RFC-078/079/080 implemented on `feature-RFCs_deferred`: RFC-079 unifies contract inference on the Rust engine (Generate-from-Sample now routes through `POST /contracts/infer`, nested objects infer correctly, JS inferrer removed); RFC-080 adds Visual Builder nested-object support; RFC-078 adds the cross-surface walkthrough spine + API/CSV/Kafka/Kinesis walkthroughs with cg-validated runnable examples. RFC-077 RAG profile moved to Accepted: contract, examples, and reference doc are shipped and engine-validated, but GA promotion is deferred until a RAG prospect is active.*

*2026-06-01: RFC-076 adds `contractgate test --contract <FILE> --data <FILE>`: a zero-dependency local dry-run CLI over the existing `validate()` engine; accepts NDJSON, JSON array, or single object; exit 0/1/2; `--format json`, `--fail-fast`, `--quiet`; integration tests in `tests/cli_test_dryrun.rs`; reference doc at `docs/cg-test-reference.md`.*

*2026-05-28: RFC-065 closes the ingest/egress cross-tenant authz gap (per-key `allowed_contract_ids` now enforced on all hot paths); RFC-066 removes the legacy env-var `API_KEY` master key (dev no-auth now gated on explicit `CONTRACTGATE_DEV_NO_AUTH=1`); RFC-067 converts six latent request-path panics (collaboration `expect`, replay `unwrap`) to clean 401 / graceful skip; RFC-068 wires the self-contained org-isolation DB tests into CI (`migrations-check`) so cross-tenant scoping is enforced on every PR; RFC-069 adds unit coverage for the previously-untested pure auth helper `jwks_url_from_database_url` (both Supabase connection-string formats + `None` fallbacks), `PublicationRow::is_revoked`, and `JwtAuthError` Display; RFC-070 extends the org-isolation DB test to the write-side version-mutation BOLA surface (`patch_version_yaml`/`deprecate_version`/`delete_version` wrong-org → `VersionNotFound`); RFC-071 adds a `cargo-llvm-cov` ratchet coverage gate to CI (fails only on a drop beyond tolerance vs a committed baseline; non-blocking for deploy while it beds in); RFC-072 adds a self-seeding DB test for the quarantine→replay race guard (`mark_quarantine_replayed_batch` stamps a source row at most once; the loser links to neither audit id), wired into the `migrations-check` named-test list; RFC-073 wired the cross-tenant isolation integration test (`cross_org_ingest_is_rejected`) into the compose-smoke lane against a fixed-UUID two-org seed, but that wiring proved to be a false signal: the compose stack runs `CONTRACTGATE_DEV_NO_AUTH=1`, so the gateway never validates keys and the test returns 200 with or without org scoping (the smoke step is now disabled pending a fix); RFC-074 fixes a latent P0-class cross-tenant write found by code inspection (the ingest/egress/v1-ingest handlers resolved the caller's `org_id` from the key but passed `None` to the storage lookup, so under production auth any unrestricted key could write to another org's contract); the fix threads `org_id` through and is verified by code inspection + `cargo test`, not by the smoke lane; RFC-075 (Draft) specifies the auth-on (`DEV_NO_AUTH=0`) test lane needed to actually prove isolation end-to-end, with a no-key→401 sanity gate so the lane can't silently mislead again.*
