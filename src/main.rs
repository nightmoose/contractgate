//! DataContractGate — Real-time semantic contract enforcement gateway.
//!
//! Starts an Axum HTTP server with routes for:
//!   - Contract identity CRUD (`/contracts`)
//!   - Contract version CRUD (`/contracts/:id/versions/...`)
//!   - Version state transitions (promote / deprecate)
//!   - Name-change history
//!   - Ingestion API (`POST /ingest/{contract_id}[@version]`)
//!   - Audit log queries
//!   - Health check
//!
//! Version resolution + fallback semantics live in `ingest.rs`; this module
//! is just wiring.

use arc_swap::ArcSwap;
use axum::extract::Request;
use axum::{
    extract::{FromRequest, Path, Query, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Json},
    routing::{get, post},
    Router,
};
use jsonwebtoken::jwk::JwkSet;
use sqlx::PgPool;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, RwLock, RwLockReadGuard, RwLockWriteGuard,
    },
};
use tower_http::{
    cors::{AllowOrigin, Any, CorsLayer},
    trace::TraceLayer,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use uuid::Uuid;

// Pure validation logic lives in the library crate (src/lib.rs) so it can be
// shared with other binaries (e.g. src/bin/demo.rs).  We re-export it here so
// existing submodules that refer to `crate::contract` / `crate::validation`
// continue to resolve unchanged.
pub use contractgate::{
    contract, contract_diff, dbt_export, dbt_yaml, drop_mode, payload_redaction, route_check,
    sql_dialect, transform, validation,
};

mod api_key_auth;
mod auth_fail_limit;
mod batch_id;
mod collaboration;
mod conformance;
mod contract_families;
mod contract_search;
mod contract_search_autotest;
mod contract_search_embed;
mod contract_search_eval;
mod contract_search_index;
mod contract_search_normalize;
mod egress;
mod egress_cache;
mod error;
mod fail_policy;
mod fivetran;
mod fork_filter;
mod idempotency;
mod impact;
mod infer;
mod infer_avro;
mod infer_csv;
mod infer_diff;
mod infer_openapi;
mod infer_proto;
mod infer_url;
mod ingest;
mod jwt_auth;
mod kafka_consumer;
mod kafka_ingress;
mod kinesis_consumer;
mod kinesis_ingress;
mod me;
mod metering;
pub mod observability;
use contractgate::json_schema;
use contractgate::odcs;
mod passed_events;
mod plan;
mod public_catalog;
mod public_read_cache;
mod publication;
mod quarantine;
mod quarantine_actions;
mod quarantine_cap;
#[cfg(test)]
mod rag_contract_tests;
mod stream_fail;
use contractgate::rate_limit;
mod openapi_schemas;
mod replay;
mod report;
mod request_limits;
mod request_log;
mod sandbox;
mod scaffold_handler;
mod scorecard;
mod security_headers;
mod settings;
mod storage;
mod synth_handler;
#[cfg(test)]
mod tests;
mod usage;
mod v1_ingest;
mod version_pin;
mod write_queue;

use contract::{
    Contract, ContractIdentity, ContractResponse, ContractSummary, ContractVersion,
    CreateContractRequest, CreateVersionRequest, DeployContractRequest, DeployContractResponse,
    NameHistoryEntry, PatchContractRequest, PatchVersionRequest, VersionResponse, VersionSummary,
};
use error::{AppError, AppResult};
use sha2::{Digest, Sha256};
use validation::CompiledContract;

// ---------------------------------------------------------------------------
// Application state
// ---------------------------------------------------------------------------

/// Shared application state passed to every Axum handler.
///
/// The compiled-contract cache is **keyed by (contract_id, version)** — every
/// live version has at most one compiled form in memory.  The cache is
/// warmed on boot with every stable + deprecated version; drafts load lazily
/// the first time they're pinned.
pub struct AppState {
    pub db: PgPool,
    /// (contract_id, version) → compiled contract.
    contract_cache: RwLock<HashMap<(Uuid, String), Arc<CompiledContract>>>,
    /// RFC-066: explicit local-dev escape hatch. `true` ⇒ the authenticated
    /// surface accepts unauthenticated requests (and trusts `x-org-id`) for
    /// local/compose/demo use only. Driven by `CONTRACTGATE_DEV_NO_AUTH=1`;
    /// defaults to `false` so production can never silently run open. There is
    /// no longer any env-var master key — auth is JWT or a DB-backed key.
    pub dev_no_auth: bool,
    /// Explicit `CONTRACTGATE_SELF_HOSTED` opt-in. Passed-event export,
    /// Connect Fivetran, and payload storage treat the org as paid. Hosted
    /// production and staging leave this false.
    pub self_hosted: bool,
    /// DB-backed API key cache with 60-second TTL.
    pub key_cache: Arc<api_key_auth::ApiKeyCache>,
    /// Per-API-key token-bucket rate limiter (RFC-021).
    pub rate_limiter: Arc<rate_limit::RateLimitState>,
    /// Anonymous public catalog GETs. See `public_read_cache`.
    pub public_read_cache: public_read_cache::PublicReadCache,
    /// Per-IP counter of rejected credentials. Valid keys are not counted.
    pub auth_fail_limiter: auth_fail_limit::AuthFailLimiter,
    /// `CONTRACTGATE_TRUSTED_SSR_TOKEN`, trimmed. `None` when unset or empty.
    /// A matching `X-DCG-SSR-Token` skips the public per-IP limiter only.
    trusted_ssr_token: Option<String>,
    /// RFC-025: platform-side Kafka consumer pool (one task per enabled contract).
    pub kafka_consumers: kafka_consumer::ConsumerPool,
    /// RFC-026: platform-side Kinesis consumer pool (one task per enabled contract).
    pub kinesis_consumers: kinesis_consumer::ConsumerPool,
    // RFC-052: live-swappable JWKS — replaced by the background refresh task
    // every ~10 min and on unknown-kid hits.  Inner Option is None when JWT
    // auth is disabled (no Supabase URL configured or initial fetch failed).
    pub supabase_jwks: Arc<ArcSwap<Option<JwkSet>>>,
    /// JWKS URL for the background refresh task and on-demand kid-refresh.
    /// None = no Supabase URL derived at startup.
    pub supabase_jwks_url: Option<String>,
    /// HS256 secret for a self-hosted GoTrue that signs session tokens with
    /// `SUPABASE_JWT_SECRET`. Unset on hosted projects, which use JWKS.
    pub jwt_hs256_secret: Option<Vec<u8>>,
    /// Unix-epoch-seconds of the last out-of-band kid-refresh attempt.
    /// Used to debounce refresh-on-unknown-kid to at most once per 60 s.
    pub jwks_last_kid_refresh: Arc<AtomicU64>,
    /// Bounded, batched background-write queue for the ingest hot path.
    /// Replaces the previous per-request `tokio::spawn` fan-out.
    pub write_queue: write_queue::WriteQueue,
    /// Short-TTL caches for the egress hot-path DB lookups.
    pub egress_cache: egress_cache::EgressCache,
}

impl AppState {
    pub fn new(
        db: PgPool,
        dev_no_auth: bool,
        supabase_jwks: Option<JwkSet>,
        supabase_jwks_url: Option<String>,
    ) -> Self {
        // Spawn the background-write worker from the pool before `db` is moved
        // into the struct.  Requires a Tokio runtime (always present here).
        let write_queue = write_queue::WriteQueue::new(db.clone());
        AppState {
            db,
            write_queue,
            egress_cache: egress_cache::EgressCache::default(),
            contract_cache: RwLock::new(HashMap::new()),
            dev_no_auth,
            self_hosted: crate::plan::self_hosted_flag(
                std::env::var(crate::plan::SELF_HOSTED_ENV).ok().as_deref(),
            ),
            key_cache: Arc::new(api_key_auth::ApiKeyCache::default()),
            rate_limiter: Arc::new(rate_limit::RateLimitState::default()),
            public_read_cache: public_read_cache::PublicReadCache::default(),
            auth_fail_limiter: auth_fail_limit::AuthFailLimiter::default(),
            trusted_ssr_token: std::env::var("CONTRACTGATE_TRUSTED_SSR_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            kafka_consumers: kafka_consumer::ConsumerPool::new(),
            kinesis_consumers: kinesis_consumer::ConsumerPool::new(),
            supabase_jwks: Arc::new(ArcSwap::from_pointee(supabase_jwks)),
            supabase_jwks_url,
            jwt_hs256_secret: std::env::var("SUPABASE_JWT_SECRET")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(String::into_bytes),
            jwks_last_kid_refresh: Arc::new(AtomicU64::new(0)),
        }
    }

    // ---- contract_cache lock helpers -------------------------------------
    //
    // The cache is wrapped in `RwLock`, which can be poisoned if a holder
    // panics.  We've never seen this in practice (the hot paths are tiny
    // map ops with no allocation between the lock guard and the return), but
    // calling `.unwrap()` everywhere obscures that invariant.  These helpers
    // centralize the assumption — and the panic message identifies the cache
    // by name if the contract ever does break — so future call sites stay
    // one-liners and the rationale lives in exactly one place.

    fn cache_read(&self) -> RwLockReadGuard<'_, HashMap<(Uuid, String), Arc<CompiledContract>>> {
        // RFC-054: recover from poison instead of re-panicking.  A poisoned
        // RwLock means a prior holder panicked; the inner value is intact.
        self.contract_cache.read().unwrap_or_else(|e| {
            tracing::error!("contract cache RwLock was poisoned — recovering inner value");
            e.into_inner()
        })
    }

    fn cache_write(&self) -> RwLockWriteGuard<'_, HashMap<(Uuid, String), Arc<CompiledContract>>> {
        self.contract_cache.write().unwrap_or_else(|e| {
            tracing::error!("contract cache RwLock was poisoned — recovering inner value");
            e.into_inner()
        })
    }

    /// Load every stable + deprecated version into the cache.  Drafts are
    /// loaded lazily — they're rare, mutable, and not usually pinned.
    ///
    /// Also loads every contract's `pii_salt` in a single round-trip so
    /// each compiled contract is seeded with the correct HMAC key for
    /// `kind: hash` and `format_preserving` transforms (RFC-004).
    pub async fn warm_cache(&self) -> AppResult<()> {
        let versions = storage::load_all_non_draft_versions(&self.db).await?;
        let salts = storage::load_all_pii_salts(&self.db).await?;
        let mut cache = self.cache_write();
        for v in versions {
            // Missing salt would only happen if a contract row vanished
            // between the two queries.  Fall back to an empty salt and
            // log — a follow-up cache miss will re-fetch cleanly.
            let salt = salts.get(&v.contract_id).cloned().unwrap_or_default();
            match compile_version(&v, salt) {
                Ok(compiled) => {
                    cache.insert((v.contract_id, v.version.clone()), Arc::new(compiled));
                }
                Err(e) => {
                    // A single malformed contract must not prevent the
                    // server from booting — log it and move on.
                    tracing::warn!(
                        contract_id = %v.contract_id,
                        version = %v.version,
                        "skipping cache warmup for bad contract: {}",
                        e
                    );
                }
            }
        }
        Ok(())
    }

    /// Look up the compiled contract for (contract_id, version), loading from
    /// DB + compiling on a cache miss.  Returns a clone of the shared `Arc`
    /// so validation can run without holding the lock.
    pub async fn get_compiled(
        &self,
        contract_id: Uuid,
        version: &str,
    ) -> AppResult<Arc<CompiledContract>> {
        // Fast path: read lock
        {
            let cache = self.cache_read();
            if let Some(cc) = cache.get(&(contract_id, version.to_string())) {
                return Ok(Arc::clone(cc));
            }
        }

        // Slow path: fetch + compile + insert.  We load the identity so
        // we can seed the compiled contract with the correct `pii_salt`
        // (RFC-004).  Cost is one extra round-trip on cache miss —
        // acceptable because misses are rare (boot + draft pins).
        // Cache compilation — contract already auth-verified by handler; pass None.
        let row = storage::get_version(&self.db, contract_id, version, None).await?;
        let identity = storage::get_contract_identity(&self.db, contract_id, None).await?;
        let compiled = compile_version(&row, identity.pii_salt).map_err(|e| {
            AppError::InvalidContractYaml(format!(
                "could not compile contract {}@{}: {}",
                contract_id, version, e
            ))
        })?;
        let arc = Arc::new(compiled);

        {
            let mut cache = self.cache_write();
            cache.insert((contract_id, version.to_string()), Arc::clone(&arc));
        }

        Ok(arc)
    }

    /// Drop a single (contract_id, version) entry from the cache.  Call on
    /// draft edits — the YAML has changed, so the compiled form is stale.
    pub fn invalidate_version(&self, contract_id: Uuid, version: &str) {
        let mut cache = self.cache_write();
        cache.remove(&(contract_id, version.to_string()));
        drop(cache);
        // Keep the egress hot-path caches in step with contract edits.
        self.egress_cache.invalidate_version(contract_id, version);
    }

    /// Drop every cached version for a contract.  Call on delete.
    pub fn invalidate_contract_all(&self, contract_id: Uuid) {
        let mut cache = self.cache_write();
        cache.retain(|(cid, _), _| *cid != contract_id);
        drop(cache);
        self.egress_cache.invalidate_contract_all(contract_id);
    }

    /// Returns true when auth is required (the normal case). Used by org-scoped
    /// handlers to decide whether a missing `org_id` is dev-mode unscoped
    /// (false) or an unauthenticated request to reject with 401 (true).
    ///
    /// RFC-066: auth is always required unless the explicit `dev_no_auth`
    /// escape hatch is set, so this is simply `!dev_no_auth`. (Previously this
    /// also keyed off the env-var master key, which has been removed.)
    pub fn auth_configured(&self) -> bool {
        !self.dev_no_auth
    }
}

/// Parse + compile a `ContractVersion` row into a `CompiledContract`,
/// seeded with the contract's per-contract `pii_salt` for RFC-004
/// transforms (`kind: hash`, `mask:format_preserving`).
fn compile_version(v: &ContractVersion, salt: Vec<u8>) -> Result<CompiledContract, String> {
    let parsed: Contract = serde_yaml::from_str(&v.yaml_content).map_err(|e| e.to_string())?;
    CompiledContract::compile_with_salt(parsed, salt).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Response shaping helpers
// ---------------------------------------------------------------------------

/// Merge an identity row with aggregated version info into a response.
async fn identity_to_response(
    db: &PgPool,
    id: ContractIdentity,
    store_event_payloads: bool,
) -> AppResult<ContractResponse> {
    // identity was already org-verified before this helper is called — pass None.
    let summaries = storage::list_versions(db, id.id, None).await?;
    let version_count = summaries.len() as i64;
    let latest_stable_version = storage::get_latest_stable_version(db, id.id)
        .await?
        .map(|v| v.version);
    Ok(ContractResponse {
        id: id.id,
        name: id.name,
        description: id.description,
        multi_stable_resolution: id.multi_stable_resolution,
        created_at: id.created_at,
        updated_at: id.updated_at,
        version_count,
        latest_stable_version,
        store_event_payloads,
    })
}

/// `(plan, org master switch)` for an org, or `None` when the request has no
/// org (self-host / dev). A present org with no row fail-closes to an empty
/// plan and the switch off — the same lookup [`list_contracts_handler`] and
/// `GET /contracts/{id}` share before [`plan::effective_store_event_payloads`].
async fn payload_decision(db: &PgPool, org_id: Option<Uuid>) -> AppResult<Option<(String, bool)>> {
    let Some(oid) = org_id else {
        return Ok(None);
    };
    Ok(Some(
        storage::get_org_payload_policy(db, oid)
            .await?
            .unwrap_or_else(|| (String::new(), false)),
    ))
}

/// Apply [`plan::effective_store_event_payloads`] to one stored override.
fn effective_payload_flag(
    self_hosted: bool,
    decision: Option<&(String, bool)>,
    stored: bool,
) -> bool {
    match decision {
        None => plan::effective_store_event_payloads_for(self_hosted, None, false, stored),
        Some((plan, org_switch)) => {
            plan::effective_store_event_payloads_for(self_hosted, Some(plan), *org_switch, stored)
        }
    }
}

// ---------------------------------------------------------------------------
// Helper: extract org_id from request extensions.
//
// RFC-048: only `ValidatedKey` (DB-backed key or verified JWT) is trusted.
// The `x-org-id` header fallback has been removed — it was spoofable by any
// caller holding the legacy env-var key and allowed full tenant impersonation.
//
// Returns `None` only in dev mode (`CONTRACTGATE_DEV_NO_AUTH`), where no
// ValidatedKey is injected.  In production every authenticated request carries
// a ValidatedKey, so callers still check `state.auth_configured()` and return
// 401 if this is None (defense in depth).
// ---------------------------------------------------------------------------

pub(crate) fn org_id_from_req(req: &axum::extract::Request) -> Option<uuid::Uuid> {
    req.extensions()
        .get::<api_key_auth::ValidatedKey>()
        .map(|k| k.org_id)
}

/// Dev/no-auth only: trust `x-org-id` when no `ValidatedKey` is present.
///
/// `contracts.org_id` is NOT NULL, so creating a contract identity with no
/// org fails at the DB.  When auth is not configured (compose smoke, local
/// dev) the `x-org-id` header is accepted as a convenience; without it the
/// request is rejected with a 400 naming the header instead of a 500.
/// Never runs when auth is configured, so RFC-048's spoofing protection holds.
pub(crate) fn dev_org_fallback(
    state: &AppState,
    req: &axum::extract::Request,
    org_id: Option<Uuid>,
) -> AppResult<Option<Uuid>> {
    if org_id.is_some() || state.auth_configured() {
        return Ok(org_id);
    }
    req.headers()
        .get("x-org-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
        .map(Some)
        .ok_or_else(|| {
            AppError::BadRequest(
                "no org context: auth is disabled (CONTRACTGATE_DEV_NO_AUTH), so send an \
                 `x-org-id` header with an existing org id"
                    .into(),
            )
        })
}

// ---------------------------------------------------------------------------
// OrgId extractor — pulls org_id from request extensions for handlers that
// also need to extract Path<T> or Json<T> as separate parameters.
//
// Implements `FromRequestParts` so it can coexist with any other extractor.
// Always succeeds (never 400/401 on its own); the 401 check is in handlers.
// ---------------------------------------------------------------------------

pub(crate) struct OrgId(pub(crate) Option<Uuid>);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for OrgId {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let org_id = parts
            .extensions
            .get::<api_key_auth::ValidatedKey>()
            .map(|k| k.org_id);
        Ok(OrgId(org_id))
    }
}

// ---------------------------------------------------------------------------
// Contract identity handlers
// ---------------------------------------------------------------------------

async fn create_contract_handler(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> AppResult<(StatusCode, Json<ContractResponse>)> {
    let org_id = org_id_from_req(&req);

    // RFC-048 removed the x-org-id header fallback from org_id_from_req to
    // prevent tenant impersonation in production.  However, contracts.org_id
    // is NOT NULL, so an INSERT with org_id = None crashes with a DB error in
    // dev / compose mode where no ValidatedKey is injected.
    //
    // Fix: when auth is not configured (compose smoke, local dev) trust the
    // x-org-id header as a convenience so the smoke tests and demo seeder can
    // operate without a full auth setup.  This branch is gated on
    // !auth_configured() — it never executes in production, so RFC-048's
    // spoofability protection is fully preserved for all real deployments.
    let org_id = dev_org_fallback(&state, &req, org_id)?;

    // Extract JSON body after reading extensions (req move must come after
    // the header read above, which is a borrow — order is safe).
    let Json(body_req): Json<CreateContractRequest> =
        axum::Json::from_request(req, &state)
            .await
            .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let (identity, _first_version) = storage::create_contract_in(
        &state.db,
        &body_req.name,
        body_req.description.as_deref(),
        &body_req.yaml_content,
        body_req.multi_stable_resolution.unwrap_or_default(),
        org_id,
        state.self_hosted,
    )
    .await?;

    let stored = identity.store_event_payloads;
    let decision = payload_decision(&state.db, org_id).await?;
    let resp = identity_to_response(
        &state.db,
        identity,
        effective_payload_flag(state.self_hosted, decision.as_ref(), stored),
    )
    .await?;
    impact::record_version_impact(&state, org_id, resp.id, "1.0.0", "version_created").await;
    Ok((StatusCode::CREATED, Json(resp)))
}

async fn get_contract_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ContractResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let scope = read_scope(&state, id, org_id).await?;
    let identity = storage::get_contract_identity(&state.db, id, scope).await?;
    // Same effective flag as the list: the owning org's plan, its master
    // switch, and this contract's override. `scope` is that owning org
    // (the caller when they own it, the owner when they hold a grant).
    let stored = identity.store_event_payloads;
    let decision = payload_decision(&state.db, scope).await?;
    Ok(Json(
        identity_to_response(
            &state.db,
            identity,
            effective_payload_flag(state.self_hosted, decision.as_ref(), stored),
        )
        .await?,
    ))
}

/// Org scope for a by-id request needing `min_role` (C3 reads, N2 writes).
///
/// The caller's own org if it owns the live contract; otherwise the owner's
/// org when the caller holds an active grant on this contract id with at
/// least `min_role`.  No access → 404 (same as a missing contract); a grant
/// below `min_role` → 403 naming the role.  `None` in dev mode.
async fn scope_for(
    state: &AppState,
    contract_id: Uuid,
    org_id: Option<Uuid>,
    min_role: collaboration::CallerRole,
) -> AppResult<Option<Uuid>> {
    let Some(org) = org_id else {
        return Ok(None);
    };
    if storage::org_owns_contract_id(&state.db, contract_id, org).await? {
        return Ok(Some(org));
    }
    let grant = storage::collaborator_grant_by_id(&state.db, contract_id, org).await?;
    let role = grant
        .as_ref()
        .and_then(|(_, r)| collaboration::CallerRole::from_str(r));
    collaboration::decide_id_access(role, min_role, contract_id)?;
    Ok(grant.map(|(owner, _)| owner))
}

async fn read_scope(
    state: &AppState,
    contract_id: Uuid,
    org_id: Option<Uuid>,
) -> AppResult<Option<Uuid>> {
    scope_for(
        state,
        contract_id,
        org_id,
        collaboration::CallerRole::Viewer,
    )
    .await
}

/// Owner-only by-id routes: grantees get 403, strangers keep the 404.
pub(crate) async fn require_owner(
    state: &AppState,
    contract_id: Uuid,
    org_id: Option<Uuid>,
) -> AppResult<()> {
    scope_for(state, contract_id, org_id, collaboration::CallerRole::Owner)
        .await
        .map(|_| ())
}

async fn list_contracts_handler(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> AppResult<Json<Vec<ContractSummary>>> {
    let org_id = org_id_from_req(&req);
    let mut contracts = storage::list_contracts(&state.db, org_id).await?;
    // Report the effective flag: the same `payloads_stored` decision ingest
    // uses (paid plan AND org master switch AND per-contract override). Free
    // and aisg_free never store. A paid plan with the org switch still off
    // reports false — the column defaults to true and must not claim a body
    // ingest will redact. No org on the request is self-host: leave the
    // column. A present org with no row fail-closes to false.
    // `GET /contracts/{id}` uses the same `payload_decision` + helper.
    let decision = payload_decision(&state.db, org_id).await?;
    for contract in &mut contracts {
        contract.store_event_payloads = effective_payload_flag(
            state.self_hosted,
            decision.as_ref(),
            contract.store_event_payloads,
        );
    }
    Ok(Json(contracts))
}

async fn patch_contract_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(id): Path<Uuid>,
    Json(req): Json<PatchContractRequest>,
) -> AppResult<Json<ContractResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    require_owner(&state, id, org_id).await?;
    let identity = storage::patch_contract_identity(
        &state.db,
        id,
        req.name.as_deref(),
        req.description.as_deref(),
        req.multi_stable_resolution,
        org_id,
    )
    .await?;
    // Identity-only patch doesn't touch yaml, so the compiled cache is still
    // valid.  It can change `multi_stable_resolution`, which the egress default
    // pin resolves against, and the egress identity cache holds a copy of this
    // row — evict the contract's egress entries so the edit is visible at once.
    state.egress_cache.invalidate_contract_all(id);
    let stored = identity.store_event_payloads;
    let decision = payload_decision(&state.db, org_id).await?;
    Ok(Json(
        identity_to_response(
            &state.db,
            identity,
            effective_payload_flag(state.self_hosted, decision.as_ref(), stored),
        )
        .await?,
    ))
}

async fn delete_contract_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    require_owner(&state, id, org_id).await?;
    storage::delete_contract(&state.db, id, org_id).await?;
    state.invalidate_contract_all(id);
    if contract_search::contract_search_enabled() {
        let schema_ok = contract_search::schema_ready(&state.db)
            .await
            .unwrap_or(false);
        contract_search_index::auto_index_delete(&state.db, true, schema_ok, id).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Version handlers
// ---------------------------------------------------------------------------

async fn create_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(contract_id): Path<Uuid>,
    Json(req): Json<CreateVersionRequest>,
) -> AppResult<(StatusCode, Json<VersionResponse>)> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    // N2: editors (and above) may add draft versions via the contract id.
    let scope = scope_for(
        &state,
        contract_id,
        org_id,
        collaboration::CallerRole::Editor,
    )
    .await?;
    let v = storage::create_version_in(
        &state.db,
        contract_id,
        &req.version,
        &req.yaml_content,
        scope,
        state.self_hosted,
    )
    .await?;
    impact::record_version_impact(&state, org_id, contract_id, &req.version, "version_created")
        .await;
    // Drafts are cached lazily on first pin — no eager insert.
    Ok((StatusCode::CREATED, Json(VersionResponse::from(&v))))
}

async fn list_versions_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(contract_id): Path<Uuid>,
) -> AppResult<Json<Vec<VersionSummary>>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let scope = read_scope(&state, contract_id, org_id).await?;
    let versions = storage::list_versions(&state.db, contract_id, scope).await?;
    Ok(Json(versions))
}

async fn get_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<Json<VersionResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let scope = read_scope(&state, contract_id, org_id).await?;
    let v = storage::get_version(&state.db, contract_id, &version, scope).await?;
    Ok(Json(VersionResponse::from(&v)))
}

async fn get_latest_stable_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(contract_id): Path<Uuid>,
) -> AppResult<Json<VersionResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    // Org-scoped existence check (RFC-047); stable lookup unscoped — same contract_id.
    let _ = read_scope(&state, contract_id, org_id).await?;
    let v = storage::get_latest_stable_version(&state.db, contract_id)
        .await?
        .ok_or(AppError::NoStableVersion { contract_id })?;
    Ok(Json(VersionResponse::from(&v)))
}

async fn patch_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
    Json(req): Json<PatchVersionRequest>,
) -> AppResult<Json<VersionResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let v = storage::patch_version_yaml(
        &state.db,
        contract_id,
        &version,
        &req.yaml_content,
        scope_for(
            &state,
            contract_id,
            org_id,
            collaboration::CallerRole::Editor,
        )
        .await?,
    )
    .await?;
    impact::record_version_impact(&state, org_id, contract_id, &version, "version_created").await;
    // Evict: a draft edit changes its compiled form.
    state.invalidate_version(contract_id, &version);
    Ok(Json(VersionResponse::from(&v)))
}

async fn promote_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<Json<VersionResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    require_owner(&state, contract_id, org_id).await?;
    let v = storage::promote_version(&state.db, contract_id, &version, org_id).await?;
    impact::record_version_impact(&state, org_id, contract_id, &version, "version_published").await;
    if contract_search::contract_search_enabled() {
        if let Some(oid) = org_id {
            let identity = storage::get_contract_identity(&state.db, contract_id, Some(oid))
                .await
                .ok();
            let schema_ok = contract_search::schema_ready(&state.db)
                .await
                .unwrap_or(false);
            contract_search_index::auto_index_promoted(
                &state.db,
                true,
                schema_ok,
                oid,
                contract_id,
                v.id,
                identity
                    .as_ref()
                    .map(|i| i.name.as_str())
                    .unwrap_or("contract"),
                identity.as_ref().and_then(|i| i.description.as_deref()),
                None,
                &v.yaml_content,
            )
            .await;
        }
    }
    // Version is now stable and frozen.  Pre-warm the cache so the first
    // ingest request doesn't take the slow path.
    let _ = state.get_compiled(contract_id, &version).await;
    // The egress default pin caches the latest-stable answer (including the
    // negative "no stable version"); evict so the freshly promoted version is
    // served immediately rather than after the TTL.
    state.egress_cache.invalidate_contract_all(contract_id);
    Ok(Json(VersionResponse::from(&v)))
}

async fn deprecate_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<Json<VersionResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    require_owner(&state, contract_id, org_id).await?;
    let v = storage::deprecate_version(&state.db, contract_id, &version, org_id).await?;
    // Cached compiled form is still correct (YAML didn't change); the ingest
    // deprecated-pin short-circuit reads the DB row's state, not that cache.
    // The egress hot path, however, now caches the version *row* it fetched, so
    // without eviction a just-deprecated pin would keep certifying egress
    // output until the TTL expired.  Drop the contract's egress cache entries.
    state.egress_cache.invalidate_contract_all(contract_id);
    // A cached GET /published/{ref} for this version would keep serving the
    // pre-deprecation document for the rest of the TTL.
    state.public_read_cache.invalidate_publication_views();
    Ok(Json(VersionResponse::from(&v)))
}

async fn delete_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<StatusCode> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    require_owner(&state, contract_id, org_id).await?;
    storage::delete_version(&state.db, contract_id, &version, org_id).await?;
    state.invalidate_version(contract_id, &version);
    Ok(StatusCode::NO_CONTENT)
}

async fn list_name_history_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(contract_id): Path<Uuid>,
) -> AppResult<Json<Vec<NameHistoryEntry>>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    // list_name_history verifies ownership internally (RFC-047).
    let rows = storage::list_name_history(&state.db, contract_id, org_id).await?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------
// Deploy handler (RFC-028)
// ---------------------------------------------------------------------------

/// `POST /contracts/deploy` — atomically deploy a contract version as stable.
///
/// Admin-only: requires a service-role or admin API key (validated by the
/// standard auth middleware; no additional role check is needed here because
/// only service-role keys bypass org-scoped RLS).
///
/// Steps (delegated to `storage::deploy_contract_version`):
///   1. Find-or-create the contract identity by name.
///   2. Reject if pending quarantine events exist for this contract.
///   3. Insert the version as `stable` with parsed_json/source/deployed_by/deployed_at.
///   4. Deprecate all previously-stable versions.
async fn deploy_contract_handler(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> AppResult<(StatusCode, Json<DeployContractResponse>)> {
    let org_id = org_id_from_req(&req);
    // Same dev-gated x-org-id fallback as create_contract_handler: contracts.org_id
    // is NOT NULL, so deploy with org_id=None 500s in compose/dev-no-auth. Only when
    // !auth_configured() — never in prod (RFC-048: x-org-id not trusted).
    let org_id = if org_id.is_none() && !state.auth_configured() {
        req.headers()
            .get("x-org-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| Uuid::parse_str(s).ok())
    } else {
        org_id
    };
    let Json(body): Json<DeployContractRequest> = axum::Json::from_request(req, &state)
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;

    let (yaml_content, mut warnings) = yaml_from_request_fields(
        body.yaml_content.clone(),
        body.json_schema.clone(),
        &body.name,
        body.version.as_deref().unwrap_or("1.0"),
    )?;

    let (version, deprecated_count, conversion_warnings) = storage::deploy_contract_version_in(
        &state.db,
        &body.name,
        &yaml_content,
        body.source.as_deref(),
        body.deployed_by.as_deref(),
        org_id,
        state.self_hosted,
    )
    .await?;
    warnings.extend(conversion_warnings);

    // Warm the cache for the new stable version so the first ingest is fast.
    let _ = state
        .get_compiled(version.contract_id, &version.version)
        .await;

    // Deploy deprecates every previously stable version. Drop published
    // views so a cached GET /published/{ref} does not outlive that change.
    state.public_read_cache.invalidate_publication_views();

    impact::record_version_impact(
        &state,
        org_id,
        version.contract_id,
        &version.version,
        "version_published",
    )
    .await;
    let deployed_at = version.promoted_at.unwrap_or_else(chrono::Utc::now);
    let resp = DeployContractResponse {
        contract_id: version.contract_id,
        version_id: version.id,
        name: body.name,
        version: version.version,
        source: body.source,
        deployed_by: body.deployed_by,
        deployed_at,
        deprecated_count,
        warnings,
    };

    Ok((StatusCode::CREATED, Json(resp)))
}

// ---------------------------------------------------------------------------
// ODCS import / export / approve-import handlers
// ---------------------------------------------------------------------------

/// `POST /contracts/import` — accept an ODCS v3.1.0 document, create a new
/// contract identity + draft version.
///
/// Mode A (lossless): document carries `x-contractgate-*` extensions.
/// Mode B (stripped): best-effort reconstruction; `requires_review = true`.
///
/// Flow:
///   1. Parse ODCS → `ImportResult { version, yaml_content, import_source }`
///   2. Create identity + a throwaway v1.0.0 native draft via `create_contract`
///      (the only transactional identity-create helper we have).
///   3. Delete the throwaway draft.
///   4. Create the real versioned draft with correct import provenance.
async fn import_odcs_handler(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> AppResult<(StatusCode, Json<VersionResponse>)> {
    let raw_org = org_id_from_req(&req);
    // Dev/no-auth: a header org (if any) scopes the import; a new identity
    // still needs one (contracts.org_id is NOT NULL), checked below.
    let dev_org = dev_org_fallback(&state, &req, raw_org);
    let org_id = dev_org.as_ref().ok().copied().flatten();
    let Json(body): Json<odcs::ImportOdcsRequest> = axum::Json::from_request(req, &state)
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;

    let result = odcs::import_odcs_with(&body.odcs_yaml, body.schema_object.as_deref())
        .map_err(AppError::BadRequest)?;

    // Name override from request body wins over the ODCS-parsed name.
    let name_in_yaml: Contract = serde_yaml::from_str(&result.yaml_content)
        .map_err(|e| AppError::InvalidContractYaml(e.to_string()))?;
    let name = body
        .name_override
        .as_deref()
        .unwrap_or(&name_in_yaml.name)
        .to_string();

    // Explicit target: import as a new version on that contract (owner only).
    let target = match (body.target_contract_id, body.contract_id) {
        (Some(a), Some(b)) if a != b => {
            return Err(AppError::BadRequest(
                "target_contract_id and contract_id disagree; pass one".into(),
            ))
        }
        (a, b) => a.or(b),
    };
    if let Some(contract_id) = target {
        if state.auth_configured() && org_id.is_none() {
            return Err(AppError::Unauthorized);
        }
        // 404 if missing or another org's; 403 for a collaborator grant.
        require_owner(&state, contract_id, org_id).await?;
        // Dev/no-auth has no org to scope by: still 404 a missing contract.
        let target = storage::get_contract_identity(&state.db, contract_id, org_id).await?;
        // The stored YAML names the target contract, not the ODCS table name.
        let yaml = crate::version_pin::set_yaml_name(&result.yaml_content, &target.name);
        // Equivalent-version 409 is enforced inside create_version_from_import.
        let cv = storage::create_version_from_import(
            &state.db,
            contract_id,
            &result.version,
            &yaml,
            result.import_source,
            org_id,
            state.self_hosted,
        )
        .await?;
        let mut resp = VersionResponse::from(&cv);
        resp.notes = result.warnings;
        return Ok((StatusCode::CREATED, Json(resp)));
    }

    // No target: a new identity needs an org (NOT NULL column).
    let org_id = dev_org?;

    // No target: refuse to pile up a second live contract with this name.
    if let Some(org) = org_id {
        let existing = storage::owned_contract_ids_by_name(&state.db, &name, org).await?;
        if let Some(id) = existing.first() {
            return Err(AppError::Conflict(format!(
                "a contract named '{name}' already exists in your org (id {id}); \
                 pass target_contract_id to import as a new version"
            )));
        }
    }

    // The stored YAML's `name:` matches the contract identity (name_override).
    let yaml_named = crate::version_pin::set_yaml_name(&result.yaml_content, &name);

    // Step 2: create identity + throwaway v1.0.0 draft.
    let (identity, _) = storage::create_contract_in(
        &state.db,
        &name,
        name_in_yaml.description.as_deref(),
        &yaml_named,
        Default::default(),
        org_id,
        state.self_hosted,
    )
    .await?;

    // Step 3: remove the throwaway native draft.
    // Contract was just created in this request so org is already verified.
    storage::delete_version(&state.db, identity.id, "1.0.0", org_id).await?;

    // Step 4: create the real versioned draft with correct import provenance.
    let cv = storage::create_version_from_import(
        &state.db,
        identity.id,
        &result.version,
        &yaml_named,
        result.import_source,
        org_id,
        state.self_hosted,
    )
    .await?;

    let mut resp = VersionResponse::from(&cv);
    resp.notes = result.warnings;
    Ok((StatusCode::CREATED, Json(resp)))
}

/// `GET /contracts/:id/versions/:version/export` — return the contract version
/// serialized as ODCS v3.1.0 YAML.
async fn export_odcs_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<axum::response::Response> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let identity = storage::get_contract_identity(&state.db, contract_id, org_id).await?;
    // Version scoped through the same contract — identity already org-verified.
    let cv = storage::get_version(&state.db, contract_id, &version, org_id).await?;
    let contract: Contract = serde_yaml::from_str(&cv.yaml_content)
        .map_err(|e| AppError::InvalidContractYaml(e.to_string()))?;

    let odcs_yaml = odcs::export_odcs(odcs::OdcsExportInput {
        identity: &identity,
        version: &cv,
        contract: &contract,
    })
    .map_err(AppError::Internal)?;

    Ok((
        StatusCode::OK,
        [("content-type", "application/yaml")],
        odcs_yaml,
    )
        .into_response())
}

/// `GET /contracts/:id/versions/:version/export/dbt-tests` — generate dbt
/// tests (schema.yml + singular SQL tests) from the contract version
/// (RFC-119). Query params: `model` (dbt model name, defaults to the
/// contract's name) and `dialect` (`postgres` | `duckdb` | `snowflake` |
/// `databricks`, defaults to `postgres`; only affects the singular tests'
/// regex/format predicates).
async fn export_dbt_tests_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<DbtTestsExportResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let identity = storage::get_contract_identity(&state.db, contract_id, org_id).await?;
    let cv = storage::get_version(&state.db, contract_id, &version, org_id).await?;
    let contract: Contract = serde_yaml::from_str(&cv.yaml_content)
        .map_err(|e| AppError::InvalidContractYaml(e.to_string()))?;

    let dialect = params
        .get("dialect")
        .map(String::as_str)
        .unwrap_or("postgres")
        .parse::<sql_dialect::SqlDialect>()
        .map_err(AppError::BadRequest)?;
    let model = params.get("model").cloned().unwrap_or(identity.name);

    let export = dbt_export::generate_dbt_tests(&contract, &model, dialect);

    Ok(Json(DbtTestsExportResponse {
        model,
        dialect: dialect.to_string(),
        schema_yml: export.schema_yml,
        tests: export
            .singular_tests
            .into_iter()
            .map(|t| GeneratedSqlTestResponse {
                filename: t.filename,
                sql: t.sql,
            })
            .collect(),
        skipped: export
            .skipped
            .into_iter()
            .map(|s| SkippedRuleResponse {
                field: s.field,
                reason: s.reason,
            })
            .collect(),
    }))
}

#[derive(serde::Serialize)]
struct DbtTestsExportResponse {
    model: String,
    dialect: String,
    schema_yml: String,
    tests: Vec<GeneratedSqlTestResponse>,
    skipped: Vec<SkippedRuleResponse>,
}

#[derive(serde::Serialize)]
struct GeneratedSqlTestResponse {
    filename: String,
    sql: String,
}

#[derive(serde::Serialize)]
struct SkippedRuleResponse {
    field: String,
    reason: String,
}

/// `POST /contracts/import/dbt` - convert a dbt model contract (`schema.yml`)
/// and create a native draft, following the same persist flow as ODCS import
/// (RFC-120). v1 stores `import_source = native` (no new DB enum value).
async fn import_dbt_handler(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> AppResult<(StatusCode, Json<VersionResponse>)> {
    let raw_org = org_id_from_req(&req);
    let dev_org = dev_org_fallback(&state, &req, raw_org);
    let org_id = dev_org.as_ref().ok().copied().flatten();
    let Json(body): Json<dbt_yaml::ImportDbtRequest> = axum::Json::from_request(req, &state)
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;

    let result = dbt_yaml::import_dbt(&body.dbt_yaml, body.model.as_deref())
        .map_err(AppError::BadRequest)?;

    let name_in_yaml: Contract = serde_yaml::from_str(&result.yaml_content)
        .map_err(|e| AppError::InvalidContractYaml(e.to_string()))?;
    let name = body
        .name_override
        .as_deref()
        .unwrap_or(&name_in_yaml.name)
        .to_string();

    let target = match (body.target_contract_id, body.contract_id) {
        (Some(a), Some(b)) if a != b => {
            return Err(AppError::BadRequest(
                "target_contract_id and contract_id disagree; pass one".into(),
            ))
        }
        (a, b) => a.or(b),
    };
    if let Some(contract_id) = target {
        if state.auth_configured() && org_id.is_none() {
            return Err(AppError::Unauthorized);
        }
        require_owner(&state, contract_id, org_id).await?;
        let target = storage::get_contract_identity(&state.db, contract_id, org_id).await?;
        let yaml = crate::version_pin::set_yaml_name(&result.yaml_content, &target.name);
        let cv = storage::create_version_from_import(
            &state.db,
            contract_id,
            &result.version,
            &yaml,
            contract::ImportSource::Native,
            org_id,
            state.self_hosted,
        )
        .await?;
        return Ok((StatusCode::CREATED, Json(VersionResponse::from(&cv))));
    }

    let org_id = dev_org?;
    if let Some(org) = org_id {
        let existing = storage::owned_contract_ids_by_name(&state.db, &name, org).await?;
        if let Some(id) = existing.first() {
            return Err(AppError::Conflict(format!(
                "a contract named '{name}' already exists in your org (id {id}); \
                 pass target_contract_id to import as a new version"
            )));
        }
    }
    let yaml_named = crate::version_pin::set_yaml_name(&result.yaml_content, &name);
    let (identity, _) = storage::create_contract_in(
        &state.db,
        &name,
        name_in_yaml.description.as_deref(),
        &yaml_named,
        Default::default(),
        org_id,
        state.self_hosted,
    )
    .await?;
    storage::delete_version(&state.db, identity.id, "1.0.0", org_id).await?;
    let cv = storage::create_version_from_import(
        &state.db,
        identity.id,
        &result.version,
        &yaml_named,
        contract::ImportSource::Native,
        org_id,
        state.self_hosted,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(VersionResponse::from(&cv))))
}

/// `GET /contracts/:id/versions/:version/export/dbt` - dbt model contract
/// YAML (RFC-120). Query param `model` defaults to the contract's name.
async fn export_dbt_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<axum::response::Response> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let identity = storage::get_contract_identity(&state.db, contract_id, org_id).await?;
    let cv = storage::get_version(&state.db, contract_id, &version, org_id).await?;
    let contract: Contract = serde_yaml::from_str(&cv.yaml_content)
        .map_err(|e| AppError::InvalidContractYaml(e.to_string()))?;
    let model = params.get("model").cloned().unwrap_or(identity.name);
    let (yaml, _warnings) =
        dbt_yaml::export_dbt(&contract, Some(&model)).map_err(AppError::Internal)?;
    Ok((StatusCode::OK, [("content-type", "application/yaml")], yaml).into_response())
}

/// `POST /contracts/:id/versions/:version/approve-import` — clear the
/// `requires_review` flag set on a stripped ODCS import (D-002).  Only legal
/// on draft versions.
async fn approve_import_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<Json<VersionResponse>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let cv = storage::clear_requires_review(&state.db, contract_id, &version, org_id).await?;
    Ok(Json(VersionResponse::from(&cv)))
}

// ---------------------------------------------------------------------------
// Conformance report handler
// ---------------------------------------------------------------------------

/// `GET /contracts/:id/versions/:version/odcs-conformance`
///
/// Returns a `ConformanceReport` with four ODCS v3.1.0 dimension scores.
async fn odcs_conformance_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path((contract_id, version)): Path<(Uuid, String)>,
) -> AppResult<Json<conformance::ConformanceReport>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(error::AppError::Unauthorized);
    }
    let identity = storage::get_contract_identity(&state.db, contract_id, org_id).await?;
    let cv = storage::get_version(&state.db, contract_id, &version, org_id).await?;
    let contract: Contract = serde_yaml::from_str(&cv.yaml_content)
        .map_err(|e| AppError::BadRequest(format!("stored yaml_content is invalid: {e}")))?;
    let report = conformance::compute_conformance(&identity, &cv, &contract);
    Ok(Json(report))
}

// ---------------------------------------------------------------------------
// Audit log handler
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct AuditQuery {
    contract_id: Option<Uuid>,
    #[serde(default = "default_limit")]
    limit: i64,
    #[serde(default)]
    offset: i64,
}

fn default_limit() -> i64 {
    50
}

async fn audit_log_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<AuditQuery>,
    req: axum::extract::Request,
) -> AppResult<Json<Vec<storage::AuditEntry>>> {
    let org_id = org_id_from_req(&req);
    let entries =
        storage::recent_audit_entries(&state.db, org_id, q.contract_id, q.limit.min(500), q.offset)
            .await?;
    Ok(Json(entries))
}

async fn global_stats_handler(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> AppResult<Json<storage::IngestionStats>> {
    let org_id = org_id_from_req(&req);
    let stats = storage::ingestion_stats(&state.db, org_id, None).await?;
    Ok(Json(stats))
}

// ---------------------------------------------------------------------------
// Repeat-run route check (AISchemaGate)
// ---------------------------------------------------------------------------

/// `POST /route-check`: evaluate a recorded agent route against a policy
/// across N repeated runs. Pure: no DB reads or writes, nothing stored,
/// nothing metered as an ingestion or egress event. The request body carries
/// everything the check needs; `route_check::route_check` is the single
/// source of truth for the evaluation. See `docs/integrations/route-check.md`.
async fn route_check_handler(
    Json(body): Json<route_check::RouteCheckRequest>,
) -> AppResult<Json<route_check::RouteCheckResult>> {
    let result = route_check::route_check(&body).map_err(AppError::BadRequest)?;
    Ok(Json(result))
}

// ---------------------------------------------------------------------------
// Health / readiness probes
// ---------------------------------------------------------------------------

/// `GET /health` — liveness probe.
///
/// Cheap, no DB.  Returns 200 as long as the process is up.  Used by Fly /
/// orchestrators to decide whether to restart the pod.  Must NOT depend on
/// the database — a DB outage should not cause the orchestrator to kill an
/// otherwise-live process.
async fn health_handler() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "build": build_id(),
        "service": "contractgate"
    }))
}

/// Short commit SHA of the running image (`GIT_SHA`, set by the Dockerfile
/// from CI's `--build-arg`), or `null` for local / untagged builds.
fn build_id() -> Option<String> {
    std::env::var("GIT_SHA")
        .ok()
        .filter(|s| !s.is_empty() && s != "unknown")
        .map(|s| s.chars().take(12).collect())
}

/// `GET /ready` — readiness probe (RFC-053).
///
/// Runs `SELECT 1` against the DB pool with a 2-second timeout.
/// - `200 {"status":"ready","db":"ok"}` — pool is healthy.
/// - `503 {"status":"degraded","db":"error"}` — pool exhausted or Supabase down.
///
/// Platform health checks (Fly, docker-compose) should point at `/ready`;
/// `/health` is the liveness probe and intentionally never touches the DB.
/// One 503 does not restart the machine. After three consecutive failures
/// the process exits so Fly's `on-failure` restart policy can replace a
/// machine whose pool never recovered.
async fn ready_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let db = &state.db;
    let probe = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(db),
    )
    .await;

    let size = db.size();
    let idle = db.num_idle();

    match probe {
        Ok(Ok(_)) => {
            record_readiness(true);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "status": "ready",
                    "db": "ok",
                    "version": env!("CARGO_PKG_VERSION"),
                    "pool": { "size": size, "idle": idle },
                })),
            )
                .into_response()
        }
        Ok(Err(e)) => {
            tracing::warn!("readiness probe DB error: {e}");
            record_readiness(false);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "status": "degraded", "db": "error" })),
            )
                .into_response()
        }
        Err(_elapsed) => {
            tracing::warn!("readiness probe timed out after 2s");
            record_readiness(false);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "status": "degraded", "db": "error" })),
            )
                .into_response()
        }
    }
}

static CONSECUTIVE_READY_FAILURES: AtomicU32 = AtomicU32::new(0);

fn record_readiness(ok: bool) {
    let failures = if ok {
        CONSECUTIVE_READY_FAILURES.store(0, Ordering::Relaxed);
        0
    } else {
        CONSECUTIVE_READY_FAILURES
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1)
    };
    if !request_limits::readiness_failure_should_exit(failures) {
        return;
    }
    tracing::error!(
        consecutive_failures = failures,
        "readiness probe stayed failing; exiting so Fly can restart the machine"
    );
    // The test binary calls this handler with a closed pool. Exiting there
    // would kill `cargo test`. Production releases do not set `cfg(test)`.
    if cfg!(test) {
        return;
    }
    // Let the 503 flush, then a non-zero status trips [[restart]] on-failure.
    let _exit = tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        std::process::exit(1);
    });
}

// ---------------------------------------------------------------------------
// Startup schema guard (dogfood finding 2026-07-20: a deploy ahead of its
// migration returned user-facing 500s — "column ... does not exist" — instead
// of failing the release). Verify the columns this binary depends on exist at
// boot; if any are missing, refuse to start so the broken release is not
// promoted and the previous version keeps serving.
// ---------------------------------------------------------------------------

/// (table, column) pairs the current binary's queries assume exist. Append the
/// newest schema-critical column here whenever a migration introduces one the
/// code reads or writes unconditionally on the hot paths.
const REQUIRED_SCHEMA: &[(&str, &str)] = &[
    ("orgs", "plan"),
    ("orgs", "store_event_payloads"),      // migration 034 (RFC-086)
    ("contracts", "store_event_payloads"), // migration 034 (RFC-086)
    ("quarantine_events", "payload_redacted"), // migration 034 (RFC-086)
    ("quarantine_events", "reviewed_at"),  // migration 051 (review UPDATE)
    ("audit_log", "raw_event_redacted"),   // migration 034 (RFC-086)
];

/// Pure: turn a list of missing `table.column` names into a fatal message, or
/// `None` when nothing is missing. Split out so it is unit-testable without a DB.
fn schema_lag_message(missing: &[String]) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "schema lag detected — the database is missing required columns: {}. \
         Apply the pending migrations in supabase/migrations/ before deploying this \
         binary. Refusing to boot so a broken release is not promoted.",
        missing.join(", ")
    ))
}

/// Boot-time check: fail fast (non-zero exit) if any `REQUIRED_SCHEMA` column is
/// absent. A handful of indexed `information_schema` lookups — negligible cost,
/// runs once at startup.
async fn verify_required_schema(pool: &sqlx::PgPool) -> anyhow::Result<()> {
    let mut missing = Vec::new();
    for (table, column) in REQUIRED_SCHEMA {
        let present: Option<(i32,)> = sqlx::query_as(
            "SELECT 1 FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_optional(pool)
        .await?;
        if present.is_none() {
            missing.push(format!("{table}.{column}"));
        }
    }

    if let Some(msg) = schema_lag_message(&missing) {
        anyhow::bail!(msg);
    }
    tracing::info!(
        "Schema check passed — all {} required columns present",
        REQUIRED_SCHEMA.len()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Playground — validate a YAML + event without persisting anything
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct PlaygroundRequest {
    #[serde(default)]
    yaml_content: Option<String>,
    /// Optional JSON Schema, mutually exclusive with `yaml_content`. A
    /// plain JSON Schema pasted into `yaml_content` itself is also
    /// detected and converted — this field exists for callers that already
    /// have a parsed schema object on hand (e.g. the dashboard wizard).
    #[serde(default)]
    json_schema: Option<serde_json::Value>,
    event: serde_json::Value,
}

/// Resolve the `yaml_content` / `json_schema` pair shared by
/// `POST /contracts/deploy` and the playground routes: exactly one of the
/// two must be set. `json_schema` is converted here (reporting any
/// unsupported construct as 400 with its JSON Pointer); a plain JSON
/// Schema pasted into `yaml_content` instead is detected and converted
/// further down the normal YAML parse path
/// (`odcs::normalize_contract_yaml_with`), which reports 422 on the same
/// problems — consistent with every other `yaml_content` parse failure.
fn yaml_from_request_fields(
    yaml_content: Option<String>,
    json_schema: Option<serde_json::Value>,
    default_name: &str,
    version: &str,
) -> AppResult<(String, Vec<String>)> {
    match (yaml_content, json_schema) {
        (Some(_), Some(_)) => Err(AppError::BadRequest(
            "provide either `yaml_content` or `json_schema`, not both".into(),
        )),
        (None, None) => Err(AppError::BadRequest(
            "provide `yaml_content` or `json_schema`".into(),
        )),
        (Some(y), None) => Ok((y, Vec::new())),
        (None, Some(schema)) => {
            let unwrapped = json_schema::unwrap_llm_schema_wrapper(&schema);
            let result = json_schema::convert(default_name, version, unwrapped)
                .map_err(|e| AppError::BadRequest(e.to_message()))?;
            Ok((result.yaml_content, result.warnings))
        }
    }
}

/// Playground response — the unsaved-contract counterpart to
/// `BatchIngestResponse`.  Carries the validation verdict plus the
/// post-transform payload the backend *would* persist, so the dashboard
/// can render the "what we stored" diff (RFC-004) without requiring the
/// user to save the contract first.
///
/// `transformed_event` is produced by [`transform::apply_transforms`] on
/// the compiled contract regardless of whether validation passed — if the
/// contract declares no transforms it is byte-for-byte identical to the
/// request body.  The salt used here is empty (the Playground has no row
/// in `contracts`), so hash + format-preserving outputs are *illustrative*
/// only — they will not match what ingest produces under the real
/// per-contract salt.
#[derive(Debug, serde::Serialize)]
struct PlaygroundResponse {
    #[serde(flatten)]
    validation: validation::ValidationResult,
    /// Echo of the post-transform payload.  `null` is possible only if
    /// the request body was literal JSON `null`; every other shape round-
    /// trips through `apply_transforms`.
    transformed_event: serde_json::Value,
    /// What ingest would do with this event. `pass` when validation
    /// succeeds. Otherwise the contract's `on_fail` (`quarantine` or `drop`).
    /// Nothing is written either way: this handler has no database handle.
    disposition: &'static str,
    /// Non-fatal notes from converting `yaml_content`/`json_schema` into a
    /// native contract (ODCS fields that didn't map, JSON Schema `format`s
    /// that aren't enforced, ...). Empty for a plain native YAML contract.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

fn playground_disposition(passed: bool, on_fail: contract::OnFailMode) -> &'static str {
    if passed {
        "pass"
    } else {
        on_fail.as_str()
    }
}

/// Minimal valid contract, shown in playground rejection messages so the
/// caller has something to copy instead of guessing the shape.
const PLAYGROUND_YAML_EXAMPLE: &str = "version: \"1.0\"\nname: \"my_contract\"\nontology:\n  entities:\n    - name: user_id\n      type: string\n      required: true\n";

/// True when a successfully parsed contract carries no actual content: no
/// ontology fields, quality rules, glossary entries, metrics, or cross-field
/// rules. `Contract` deliberately defaults every one of these to empty so
/// that e.g. a quality-only contract (no ontology) still parses — so this
/// check only rejects a contract where *all* of them are empty at once,
/// which is never a useful contract to validate an event against.
fn playground_contract_has_no_fields(contract: &contract::Contract) -> bool {
    contract.ontology.entities.is_empty()
        && contract.quality.is_empty()
        && contract.glossary.is_empty()
        && contract.metrics.is_empty()
        && contract.cross_field.is_empty()
}

fn playground_yaml_error(detail: &str) -> AppError {
    AppError::InvalidContractYaml(format!(
        "The playground expects a DataContractGate YAML contract{detail}. Minimal example:\n\n{PLAYGROUND_YAML_EXAMPLE}"
    ))
}

/// Compile the posted YAML and validate one event. No `State`, no pool, no
/// audit or quarantine write. The authenticated route and the anonymous
/// route both call this.
///
/// Accepts either `yaml_content` (native YAML, ODCS, or a plain JSON Schema
/// — auto-detected the same way storage writes detect one) or the explicit
/// `json_schema` field. Any conversion warnings (e.g. an unenforced
/// `format`) are returned alongside the validation result rather than
/// silently dropped.
fn run_playground(req: PlaygroundRequest) -> AppResult<PlaygroundResponse> {
    let (yaml_content, mut warnings) =
        yaml_from_request_fields(req.yaml_content, req.json_schema, "playground", "1.0")?;

    let (contract, notes): (contract::Contract, Vec<String>) =
        odcs::parse_contract_yaml_with_notes(&yaml_content)
            .map_err(AppError::InvalidContractYaml)?;
    warnings.extend(notes);

    if playground_contract_has_no_fields(&contract) {
        return Err(playground_yaml_error(
            " with at least one ontology field, quality rule, glossary entry, or metric; this one has none",
        ));
    }

    // Copied before `compile` moves the contract. `OnFailMode` is `Copy`.
    let on_fail = contract.on_fail;

    let compiled = CompiledContract::compile(contract)
        .map_err(|e| AppError::InvalidContractYaml(e.to_string()))?;

    let validation = validation::validate(&compiled, &req.event);
    // RFC-004: always run transforms so the dashboard can surface the
    // diff — even failing events are informative ("look what we were
    // about to write to quarantine").
    let transformed_event = transform::apply_transforms(&compiled, req.event.clone()).into_inner();

    Ok(PlaygroundResponse {
        disposition: playground_disposition(validation.passed, on_fail),
        validation,
        transformed_event,
        warnings,
    })
}

async fn playground_handler(
    Json(req): Json<PlaygroundRequest>,
) -> AppResult<Json<PlaygroundResponse>> {
    Ok(Json(run_playground(req)?))
}

// ---------------------------------------------------------------------------
// POST /contracts/infer/json-schema — preview a JSON Schema conversion
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct InferJsonSchemaRequest {
    /// Used as the previewed contract's `name`. A JSON Schema root has no
    /// name of its own; defaults to the schema's `title`, then `"schema"`.
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    json_schema: serde_json::Value,
}

#[derive(Debug, serde::Serialize)]
struct InferJsonSchemaResponse {
    yaml_content: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

/// Convert a JSON Schema into native YAML without saving it — modeled on
/// `POST /contracts/infer/openapi`'s response shape. No `State`, no pool:
/// a pure function of the request body, same as the playground.
async fn infer_json_schema_handler(
    Json(req): Json<InferJsonSchemaRequest>,
) -> AppResult<Json<InferJsonSchemaResponse>> {
    let unwrapped = json_schema::unwrap_llm_schema_wrapper(&req.json_schema);
    let name = req.name.as_deref().unwrap_or_else(|| {
        unwrapped
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("schema")
    });
    let version = req.version.as_deref().unwrap_or("1.0");
    let result = json_schema::convert(name, version, unwrapped)
        .map_err(|e| AppError::BadRequest(e.to_message()))?;
    Ok(Json(InferJsonSchemaResponse {
        yaml_content: result.yaml_content,
        warnings: result.warnings,
    }))
}

// ---------------------------------------------------------------------------
// RFC-052: out-of-band JWKS kid-refresh helper
// ---------------------------------------------------------------------------

/// Attempt an out-of-band JWKS refresh when a token's kid is not in the
/// cached set.  Debounced to at most one network fetch per 60 seconds to
/// avoid hammering the Supabase JWKS endpoint under a sustained rotation.
///
/// Returns `true` if a refresh was attempted AND succeeded (the store has
/// been updated).  Returns `false` on debounce hit or fetch failure
/// (previous keys are preserved either way).
async fn maybe_refresh_jwks_on_unknown_kid(state: &AppState) -> bool {
    let Some(url) = &state.supabase_jwks_url else {
        return false;
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let last = state.jwks_last_kid_refresh.load(Ordering::Relaxed);
    if now.saturating_sub(last) < 60 {
        tracing::debug!(
            secs_since_last = now.saturating_sub(last),
            "JWKS kid-refresh debounced"
        );
        return false;
    }

    // CAS to claim the refresh slot — prevents concurrent duplicate fetches.
    if state
        .jwks_last_kid_refresh
        .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return false; // another task won the race
    }

    tracing::info!("Triggering out-of-band JWKS refresh (unknown kid)");
    match jwt_auth::fetch_jwks(url).await {
        Ok(new_jwks) => {
            tracing::info!(keys = new_jwks.keys.len(), "JWKS refreshed on unknown kid");
            state.supabase_jwks.store(Arc::new(Some(new_jwks)));
            true
        }
        Err(e) => {
            tracing::warn!("JWKS kid-refresh fetch failed: {e}");
            // Leave jwks_last_kid_refresh at `now` (already written by the
            // CAS above).  Failures are debounced to at most once per 60 s —
            // same as successes — so a down JWKS endpoint cannot cause a
            // thundering herd of concurrent re-fetches.
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Auth middleware
// ---------------------------------------------------------------------------

/// Add the `X-RateLimit-*` headers to an authenticated response unless the
/// handler already set them (v1 ingest does). Before this only /v1/ingest
/// carried them; /egress and the rest sent none (2026-10-14 E2E: L4).
/// `Retry-After` is left to 429s.
fn with_rate_limit_headers(
    mut resp: axum::response::Response,
    outcome: &rate_limit::RateLimitOutcome,
) -> axum::response::Response {
    let headers = resp.headers_mut();
    for (name, value) in outcome.headers() {
        if name == "Retry-After" || headers.contains_key(name) {
            continue;
        }
        if let Ok(v) = axum::http::HeaderValue::from_str(&value) {
            headers.insert(name, v);
        }
    }
    resp
}

async fn require_api_key(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Result<axum::response::Response, error::AppError> {
    let bearer = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned);

    let x_api_key = request
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);

    // RFC-125: a `cg_live_…` / `cg_test_…` key sent as `Authorization: Bearer`
    // is the same credential as `x-api-key` — merge them here so every
    // downstream check (cache, expiry, sandbox allowlist, rate limit,
    // contract restrictions, failure limiting, request logging) sees one
    // value and treats both spellings identically. A Bearer value that is
    // not API-key-shaped is left alone for the JWT path below, unchanged.
    let bearer_api_key = bearer
        .as_deref()
        .filter(|b| api_key_auth::looks_like_api_key(b))
        .map(str::to_owned);

    // RFC-039: any Bearer value that isn't API-key-shaped (a dashboard JWT,
    // or garbage that merely starts with "cg_") takes precedence over
    // x-api-key exactly as it did before RFC-125 — verified (or rejected)
    // here, regardless of whether x-api-key is also present, and never
    // falls through to the x-api-key path below. Hard-reject on a bad
    // token so clients see the real error (expired, invalid signature)
    // rather than silently falling through to a 401 about x-api-key.
    if bearer_api_key.is_none() {
        if let Some(bearer) = bearer {
            // RFC-052: load the live JWKS snapshot (lock-free ArcSwap read).
            let jwks_guard = state.supabase_jwks.load();
            let hs256 = state.jwt_hs256_secret.as_deref();
            if jwks_guard.as_ref().is_some() || hs256.is_some() {
                let empty = jsonwebtoken::jwk::JwkSet { keys: vec![] };
                let jwks = jwks_guard.as_ref().as_ref().unwrap_or(&empty);
                // First verification attempt with the current key set.
                let result = jwt_auth::verify_supabase_jwt(&bearer, jwks, hs256, &state.db).await;

                // On NoMatchingKey, attempt a debounced out-of-band refresh and
                // retry once.  This makes key rotation near-instant instead of
                // waiting up to 10 min for the next periodic tick.
                let result = match result {
                    Err(jwt_auth::JwtAuthError::NoMatchingKey) => {
                        if maybe_refresh_jwks_on_unknown_kid(&state).await {
                            let new_guard = state.supabase_jwks.load();
                            if let Some(new_jwks) = new_guard.as_ref() {
                                jwt_auth::verify_supabase_jwt(&bearer, new_jwks, hs256, &state.db)
                                    .await
                            } else {
                                Err(jwt_auth::JwtAuthError::NoMatchingKey)
                            }
                        } else {
                            Err(jwt_auth::JwtAuthError::NoMatchingKey)
                        }
                    }
                    other => other,
                };

                match result {
                    Ok(validated) => {
                        // RFC-043 fix-1: key by user_id, not api_key_id (nil UUID).
                        // api_key_id = Uuid::nil() is the "JWT session" sentinel used
                        // in audit logs — it must not double as a rate-limit key or
                        // every dashboard user shares one global bucket.
                        let outcome = state.rate_limiter.check(
                            // real Supabase user UUID; jwt_auth always sets this for a
                            // session key, so the fallback is unreachable in practice.
                            validated.user_id.unwrap_or(validated.api_key_id),
                            Some(500),
                            Some(2_000),
                        );
                        if !outcome.allowed {
                            return Err(error::AppError::RateLimitExceeded(outcome));
                        }
                        // Same reuse as the API-key path below.
                        let org_id = validated.org_id;
                        request.extensions_mut().insert(outcome.clone());
                        request.extensions_mut().insert(validated);
                        request_log::record_resolved_org(&request, org_id);
                        return Ok(with_rate_limit_headers(next.run(request).await, &outcome));
                    }
                    Err(e) => {
                        tracing::debug!("JWT verification failed: {e}");
                        if let Some(blocked) = auth_failure_block(&state, request.headers()) {
                            return Err(blocked);
                        }
                        return Err(error::AppError::Unauthorized);
                    }
                }
            } else {
                tracing::debug!("Bearer token received but JWKS not loaded — rejecting");
                if let Some(blocked) = auth_failure_block(&state, request.headers()) {
                    return Err(blocked);
                }
                return Err(error::AppError::Unauthorized);
            }
        }
    }

    let provided_api_key = match (x_api_key.as_deref(), bearer_api_key.as_deref()) {
        (Some(x), Some(b)) if x != b => {
            return Err(error::AppError::BadRequest(
                "x-api-key and the Authorization Bearer API key disagree; send the same key once"
                    .into(),
            ));
        }
        (Some(x), _) => Some(x.to_owned()),
        (None, Some(b)) => Some(b.to_owned()),
        (None, None) => None,
    };

    let provided = provided_api_key.unwrap_or_default();

    // RFC-066: explicit local-dev escape hatch — pass through unauthenticated.
    // Never set in production (defaults off).
    if state.dev_no_auth {
        return Ok(next.run(request).await);
    }

    // DB-backed key: validate via cache (60-second TTL). This is now the only
    // `x-api-key` credential path — the legacy env-var master key was removed
    // in RFC-066.
    // Definitive rejections are negative-cached inside `validate` for 60s
    // (keyed by SHA-256, not the raw key). Do not evict: the next repeat
    // must skip the database. A key created after that rejection works once
    // the entry expires, within 60s at worst. Transient database errors are
    // not cached.
    if !provided.is_empty() {
        if let Ok(validated) = state
            .key_cache
            .validate(&provided, &state.db, state.self_hosted)
            .await
        {
            // Sandbox keys (migration 062) carry an expiry; every other key's
            // `expires_at` is None and this is always false for them.
            if validated.is_expired() {
                tracing::debug!(api_key_id = %validated.api_key_id, "sandbox key expired");
                return Err(error::AppError::SandboxKeyExpired);
            }
            // Deny-by-default route allowlist for sandbox keys only — every
            // other key (and every JWT session) is unaffected.
            if validated.is_sandbox()
                && !sandbox::sandbox_route_allowed(request.method(), request.uri().path())
            {
                return Err(error::AppError::SandboxRouteForbidden(format!(
                    "Sandbox keys may only call a small allowlist of endpoints; {} {} is not \
                     included. Sign up for a free permanent key at \
                     https://app.datacontractgate.com/auth/signup.",
                    request.method(),
                    request.uri().path()
                )));
            }
            // P1-1: rate-limit DB-backed keys using per-key overrides.
            let outcome = state.rate_limiter.check(
                validated.api_key_id,
                validated.rate_limit_rps,
                validated.rate_limit_burst,
            );
            if !outcome.allowed {
                return Err(error::AppError::RateLimitExceeded(outcome));
            }
            // Handlers that report rate-limit headers (v1 ingest) reuse
            // this outcome; checking again would spend a second token
            // and halve the key's effective rate.
            let org_id = validated.org_id;
            request.extensions_mut().insert(outcome.clone());
            // Inject the validated key into request extensions so
            // downstream handlers can scope queries to the correct org.
            request.extensions_mut().insert(validated);
            request_log::record_resolved_org(&request, org_id);
            return Ok(with_rate_limit_headers(next.run(request).await, &outcome));
        }
    }

    tracing::debug!("rejected request: missing or invalid x-api-key");
    if let Some(blocked) = auth_failure_block(&state, request.headers()) {
        return Err(blocked);
    }
    Err(error::AppError::Unauthorized)
}

/// Count a rejected credential. `Some` means the per-IP failure budget is
/// spent and the caller must return 429. A credential that already validated
/// never reaches here, so a valid key is not delayed by other clients' failures
/// from the same address.
fn auth_failure_block(
    state: &AppState,
    headers: &axum::http::HeaderMap,
) -> Option<error::AppError> {
    let decision = state.auth_fail_limiter.record(client_ip_bucket(headers));
    if decision.warn {
        tracing::warn!(
            "rejected credentials exceeded the per-IP failure limit; further failures from this client return 429 until the window resets"
        );
    }
    decision.outcome.map(error::AppError::RateLimitExceeded)
}

// ---------------------------------------------------------------------------
// Per-IP rate limit for the unauthenticated public read routes
// ---------------------------------------------------------------------------

/// Sustained per-IP rate (req/sec) for `/published/{ref}`, `/public-contracts`
/// and `/catalog`. These carry no API key, so one client can only be told
/// apart by its address. Catalog GETs are also served from a 60s in-process
/// cache; the ceiling still applies so one scraper cannot monopolise the
/// public surface.
const PUBLIC_IP_RATE_LIMIT_RPS: u32 = 30;
/// Burst capacity (back-to-back requests) for the same per-IP bucket.
const PUBLIC_IP_RATE_LIMIT_BURST: u32 = 60;

/// Anonymous playground ceiling. Validation compiles the posted contract, so
/// this is tighter than the catalog reads: eight back-to-back checks, then
/// one per second. The bucket is namespaced so it does not share tokens with
/// those reads, and the SSR token does not skip it.
const PUBLIC_PLAYGROUND_RATE_LIMIT_RPS: u32 = 1;
const PUBLIC_PLAYGROUND_RATE_LIMIT_BURST: u32 = 8;
/// A sample contract plus one event. The authenticated playground stays on
/// the 1 MB protected limit.
const PUBLIC_PLAYGROUND_MAX_BODY: usize = 64 * 1024;

/// Client address used as a rate-limit key. See [`client_ip_bucket`].
fn client_ip_label(headers: &axum::http::HeaderMap) -> String {
    headers
        .get("fly-client-ip")
        .or_else(|| headers.get("x-forwarded-for"))
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Token-bucket key for an unauthenticated caller: a stable v5 UUID derived
/// from the client IP.
///
/// The address MUST come from a hop the client cannot forge, or the limiter is
/// pointless: a scraper that controls its own source IP string lands in a fresh
/// bucket on every request and never hits the ceiling. In production we run
/// behind Fly, whose edge sets `Fly-Client-IP` to the real peer address and
/// overwrites any client-supplied value — that is the only trustworthy source,
/// so we read it first. `X-Forwarded-For` (first hop) / `X-Real-IP` are only a
/// fallback for non-Fly or local deployments that sit behind a trusted reverse
/// proxy; on Fly they are attacker-controlled and deliberately ignored while
/// `Fly-Client-IP` is present. Requests with none of these headers share one
/// `"unknown"` bucket. The derived UUID lets these routes reuse the RFC-021
/// `RateLimitState` unchanged.
fn client_ip_bucket(headers: &axum::http::HeaderMap) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, client_ip_label(headers).as_bytes())
}

/// Separate bucket from catalog reads. Same address, different UUID, so a
/// scrape of `/catalog` cannot drain the playground allowance (or the reverse).
fn public_playground_ip_bucket(headers: &axum::http::HeaderMap) -> Uuid {
    let key = format!("public-playground:{}", client_ip_label(headers));
    Uuid::new_v5(&Uuid::NAMESPACE_OID, key.as_bytes())
}

/// Per-IP token-bucket guard for the public, unauthenticated read routes.
///
/// On exhaustion it returns the standard 429 (with `X-RateLimit-*` +
/// `Retry-After`). On success the response is returned untouched — in
/// particular it adds no headers, so `/catalog` keeps the cache headers the
/// public-read cache sets and stays CDN-cacheable.
///
/// When `CONTRACTGATE_TRUSTED_SSR_TOKEN` is set and `X-DCG-SSR-Token` matches
/// it (constant-time), this per-IP bucket is skipped. There is no other
/// limiter on these routes. An unset token leaves the check unchanged.
async fn public_ip_rate_limit(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Result<axum::response::Response, error::AppError> {
    if ssr_token_matches(state.trusted_ssr_token.as_deref(), request.headers()) {
        return Ok(next.run(request).await);
    }
    let bucket = client_ip_bucket(request.headers());
    let outcome = state.rate_limiter.check(
        bucket,
        Some(PUBLIC_IP_RATE_LIMIT_RPS),
        Some(PUBLIC_IP_RATE_LIMIT_BURST),
    );
    if !outcome.allowed {
        return Err(error::AppError::RateLimitExceeded(outcome));
    }
    Ok(next.run(request).await)
}

/// Per-IP ceiling for `POST /public/playground/validate`.
///
/// Unlike [`public_ip_rate_limit`], a matching `X-DCG-SSR-Token` does not
/// skip this check. The route compiles caller-supplied YAML. The dashboard
/// calls it from the browser, so the visitor's own address is the key.
async fn public_playground_rate_limit(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Result<axum::response::Response, error::AppError> {
    let bucket = public_playground_ip_bucket(request.headers());
    let outcome = state.rate_limiter.check(
        bucket,
        Some(PUBLIC_PLAYGROUND_RATE_LIMIT_RPS),
        Some(PUBLIC_PLAYGROUND_RATE_LIMIT_BURST),
    );
    if !outcome.allowed {
        return Err(error::AppError::RateLimitExceeded(outcome));
    }
    Ok(with_rate_limit_headers(next.run(request).await, &outcome))
}

/// True when the server has a trusted SSR token and the request presents it.
/// The comparison does not short-circuit on the first differing byte.
fn ssr_token_matches(expected: Option<&str>, headers: &axum::http::HeaderMap) -> bool {
    let Some(expected) = expected.filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(presented) = headers
        .get("x-dcg-ssr-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    publication::constant_time_eq(presented.as_bytes(), expected.as_bytes())
}

async fn public_catalog_cache(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> axum::response::Response {
    public_read_cache::handle(&state.public_read_cache, request, next).await
}

// ---------------------------------------------------------------------------
// RFC-064: SMT version probe
// ---------------------------------------------------------------------------

/// Response body for `GET /v1/contracts/{contract_id}/version`.
#[derive(serde::Serialize)]
struct ContractVersionProbe {
    /// Semver string of the latest stable version.
    version: String,
    /// SHA-256 hex digest of the YAML content.  The SMT polls this and swaps
    /// its cached contract only when the hash changes — avoids a full body
    /// fetch on every poll interval.
    hash: String,
}

/// `GET /v1/contracts/{contract_id}/version` — cheap version probe for the
/// Kafka Connect SMT (RFC-064 dynamic contract reload).
///
/// Returns the latest stable version string and a SHA-256 hash of its YAML
/// content.  The SMT polls this endpoint and triggers a reload only when the
/// hash changes, keeping the hot-path cost to a single small JSON GET per
/// `contractgate.reload.poll.ms`.
///
/// Auth: same `x-api-key` / Bearer JWT as all other protected routes.
async fn v1_contract_version_handler(
    State(state): State<Arc<AppState>>,
    OrgId(org_id): OrgId,
    Path(contract_id): Path<Uuid>,
) -> AppResult<Json<ContractVersionProbe>> {
    if state.auth_configured() && org_id.is_none() {
        return Err(AppError::Unauthorized);
    }
    // Verify the caller can see this contract (org-scoped check).
    let _ = storage::get_contract_identity(&state.db, contract_id, org_id).await?;

    let v = storage::get_latest_stable_version(&state.db, contract_id)
        .await?
        .ok_or(AppError::NoStableVersion { contract_id })?;

    let hash = hex::encode(Sha256::digest(v.yaml_content.as_bytes()));

    Ok(Json(ContractVersionProbe {
        version: v.version,
        hash,
    }))
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

fn build_router(state: Arc<AppState>) -> Router {
    // RFC-050: two CORS layers with different scopes.
    //
    // `protected_cors` — authenticated surface (protected, infer, v1 routers).
    // Origins come from DASHBOARD_ORIGIN (comma-separated).  Unset → warn +
    // fall back to http://localhost:3000 for local dev.
    let allowed_origins: Vec<axum::http::HeaderValue> = std::env::var("DASHBOARD_ORIGIN")
        .unwrap_or_else(|_| {
            tracing::warn!(
                "DASHBOARD_ORIGIN is not set — CORS restricted to http://localhost:3000. \
                 Set DASHBOARD_ORIGIN in production."
            );
            "http://localhost:3000".to_string()
        })
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<axum::http::HeaderValue>().ok())
        .collect();

    let protected_cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed_origins))
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PATCH,
            axum::http::Method::DELETE,
            axum::http::Method::OPTIONS,
        ])
        // authorization — dashboard Bearer JWT (RFC-039)
        // content-type — JSON bodies
        // x-api-key — CLI/SDK and dashboard fallback when no session (api.ts)
        // Accept is sometimes listed by browsers on preflight; allow it so
        // preflight does not fail on a harmless header.
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
            axum::http::header::ACCEPT,
            axum::http::HeaderName::from_static("x-api-key"),
        ])
        // Let browsers cache the preflight for 10 minutes, so each dashboard
        // POST is one round trip instead of two (and cannot wake a second
        // stopped staging machine just for the OPTIONS).
        .max_age(std::time::Duration::from_secs(600));

    // `public_cors` — genuinely public endpoints (no tenant data, no bearer
    // tokens).  Permissive so browsers and third-party tools can embed them.
    let public_cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    // Public read routes that are unauthenticated and cheap but open to the
    // internet. A per-IP token bucket (reusing the RFC-021 limiter) caps any
    // single address so a scraper can't monopolise them. The guard only reads
    // headers and 429s; it never rewrites a 2xx, so `/catalog` keeps the
    // cache headers applied by the inner public-read cache.
    //
    // Cache is inside the limiter: a cache hit still spends a per-IP token.
    // The SSR-token bypass (in the limiter) is what lets the dashboard's
    // server render through when many distinct paths miss at once.
    let public_rate_limited = Router::new()
        // RFC-032: public-fetch for published contracts (visibility checked inside handler).
        // Cached like the other anonymous GETs. The link token is a query
        // parameter, so it is part of the cache key; non-200s are not stored.
        .route(
            "/published/{publication_ref}",
            get(publication::fetch_published_handler),
        )
        // Curated open-data public contracts (no auth — the dashboard catalog).
        .route(
            "/public-contracts",
            get(public_catalog::list_public_contracts_handler),
        )
        .route(
            "/public-contract-families",
            get(contract_families::list_public_families_handler),
        )
        // Org publications with visibility public. Empty on the hosted API.
        // The curated catalog is /public-contracts.
        .route("/catalog", get(publication::catalog_handler))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            public_catalog_cache,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            public_ip_rate_limit,
        ));

    // Slug, YAML, and ODCS share one router. They get the same per-IP
    // limiter as the list routes (429 + Retry-After, X-DCG-SSR-Token bypass)
    // and the anonymous response cache inside it, so a cache hit still spends
    // a token. Family reads stay cached and are not on this limiter.
    let catalog_details = Router::new()
        .route(
            "/public-contracts/{id}",
            get(public_catalog::get_public_contract_handler),
        )
        .route(
            "/public-contracts/{id}/yaml",
            get(public_catalog::get_public_contract_yaml_handler),
        )
        .route(
            "/public-contracts/{id}/odcs",
            get(public_catalog::get_public_contract_odcs_handler),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            public_catalog_cache,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            public_ip_rate_limit,
        ));

    let family_details = Router::new()
        .route(
            "/public-contracts/{id}/family",
            get(contract_families::get_public_contract_family_handler),
        )
        .route(
            "/public-contract-families/{id}",
            get(contract_families::get_public_family_handler),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            public_catalog_cache,
        ));

    // Public routes — no auth required
    let public = Router::new()
        .route("/health", get(health_handler))
        // RFC-053: readiness probe — SELECT 1 with 2s timeout.
        // Platform health checks should point here; /health is liveness only.
        .route("/ready", get(ready_handler))
        .route("/openapi.json", get(v1_ingest::openapi_handler))
        // Prometheus metrics scrape endpoint (RFC-016).
        // Open by default; Bearer-auth gated when METRICS_AUTH_TOKEN is set.
        // Mounted as public so Prometheus can scrape without an x-api-key.
        .route("/metrics", get(observability::metrics_handler))
        .merge(catalog_details)
        .merge(family_details)
        .merge(public_rate_limited);

    // Anonymous playground. No API key and no database. The body cap and the
    // per-IP limiter are on this router only; the handler does not take State.
    let public_playground = Router::new()
        .route("/public/playground/validate", post(playground_handler))
        .layer(tower_http::limit::RequestBodyLimitLayer::new(
            PUBLIC_PLAYGROUND_MAX_BODY,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            public_playground_rate_limit,
        ));

    // The public router is assembled above. Merge the playground after so the
    // route table in this function stays the source the OpenAPI check reads.
    let public = public.merge(public_playground);

    // POST /v1/sandbox/key — zero-signup trial key (migration 062). No API
    // key. The DB-backed per-IP mint cap in src/sandbox.rs is the abuse
    // guard, not an in-memory limiter; body cap is small since the only
    // accepted field is an optional label.
    let sandbox_key_mint = Router::new()
        .route("/v1/sandbox/key", post(sandbox::mint_sandbox_key_handler))
        .layer(tower_http::limit::RequestBodyLimitLayer::new(4 * 1024));
    let public = public.merge(sandbox_key_mint);

    // Protected routes — require x-api-key header
    let protected = Router::new()
        // Deploy — RFC-028: atomically push a version straight to stable
        .route("/contracts/deploy", post(deploy_contract_handler))
        // ODCS import / export / approve-import
        .route("/contracts/import", post(import_odcs_handler))
        .route(
            "/contracts/{id}/versions/{version}/export",
            get(export_odcs_handler),
        )
        // dbt test export (RFC-119) — schema.yml + singular SQL tests.
        .route(
            "/contracts/{id}/versions/{version}/export/dbt-tests",
            get(export_dbt_tests_handler),
        )
        // dbt model-contract import / export (RFC-120)
        .route("/contracts/import/dbt", post(import_dbt_handler))
        .route(
            "/contracts/{id}/versions/{version}/export/dbt",
            get(export_dbt_handler),
        )
        .route(
            "/contracts/{id}/versions/{version}/approve-import",
            post(approve_import_handler),
        )
        .route(
            "/contracts/{id}/versions/{version}/odcs-conformance",
            get(odcs_conformance_handler),
        )
        // Evolution diff summarizer (RFC-006)
        .route("/contracts/diff", post(infer_diff::diff_handler))
        // Downstream impact analysis. `/lineage` import has its own router
        // below (10 MB), because dbt manifest.json files often exceed 1 MB.
        .route(
            "/contracts/{id}/versions/{version}/impact",
            get(impact::impact_get_handler).post(impact::impact_recompute_handler),
        )
        .route(
            "/contracts/{id}/lineage/graph",
            get(impact::lineage_graph_handler),
        )
        // Brownfield contract scaffolder (RFC-024)
        .route(
            "/contracts/scaffold",
            post(scaffold_handler::scaffold_handler),
        )
        // Synthetic rows from a contract's rules (RFC-117)
        .route("/contracts/synth", post(synth_handler::synth_handler))
        // Contract identity CRUD
        .route(
            "/contracts",
            get(list_contracts_handler).post(create_contract_handler),
        )
        .route(
            "/contract-families",
            get(contract_families::list_families_handler)
                .post(contract_families::create_family_handler),
        )
        .route(
            "/contract-families/{id}",
            get(contract_families::get_family_handler),
        )
        .route(
            "/contract-families/{id}/links",
            post(contract_families::add_family_link_handler),
        )
        .route(
            "/contracts/{id}/family",
            get(contract_families::get_contract_family_handler),
        )
        .route(
            "/contracts/{id}",
            get(get_contract_handler)
                .patch(patch_contract_handler)
                .delete(delete_contract_handler),
        )
        .route(
            "/contracts/{id}/name-history",
            get(list_name_history_handler),
        )
        // Versions
        .route(
            "/contracts/{id}/versions",
            get(list_versions_handler).post(create_version_handler),
        )
        .route(
            "/contracts/{id}/versions/latest-stable",
            get(get_latest_stable_handler),
        )
        .route(
            "/contracts/{id}/versions/{version}",
            get(get_version_handler)
                .patch(patch_version_handler)
                .delete(delete_version_handler),
        )
        .route(
            "/contracts/{id}/versions/{version}/promote",
            post(promote_version_handler),
        )
        .route(
            "/contracts/{id}/versions/{version}/deprecate",
            post(deprecate_version_handler),
        )
        // Ingestion — the path is String so we can accept `@version` suffix.
        .route("/ingest/{raw_id}", post(ingest::ingest_handler))
        .route(
            "/ingest/{contract_id}/stats",
            get(ingest::ingest_stats_handler),
        )
        // Egress validation (RFC-029) — same @version suffix convention.
        // User-facing path: "/egress/{contract_id}" (Axum parameter is raw_id).
        .route("/egress/{raw_id}", post(egress::egress_handler))
        // Repeat-run route check: evaluate a recorded agent route across N
        // runs. Pure evaluation, no contract lookup, same auth as egress.
        .route("/route-check", post(route_check_handler))
        // Provider scorecard (RFC-031) — keyed by provider source name.
        .route("/scorecard/{source}", get(scorecard::scorecard_handler))
        .route("/scorecard/{source}/drift", get(scorecard::drift_handler))
        .route("/scorecard/{source}/export", get(scorecard::export_handler))
        // Replay Quarantine (RFC-003)
        .route(
            "/contracts/{id}/quarantine/replay",
            post(replay::replay_handler),
        )
        .route(
            "/contracts/{id}/quarantine/export",
            get(quarantine_actions::export_quarantine_csv),
        )
        .route(
            "/contracts/{id}/quarantine/review",
            post(quarantine_actions::review_quarantine_handler),
        )
        .route(
            "/contracts/{id}/quarantine/summary",
            get(quarantine_actions::quarantine_summary_handler),
        )
        .route(
            "/contracts/{id}/quarantine/replay-bulk",
            post(quarantine_actions::replay_bulk_handler),
        )
        .route(
            "/contracts/{id}/quarantine/replay-jobs/{job_id}",
            get(quarantine_actions::replay_job_handler),
        )
        .route(
            "/contracts/{id}/quarantine/{quar_id}/replay-history",
            get(replay::replay_history_handler),
        )
        // Exportable pilot report (RFC-082) — JSON or CSV, org-scoped.
        .route("/contracts/{id}/report", get(report::report_handler))
        // Per-org event usage vs plan limit (RFC-083 Phase 1).
        .route("/usage", get(usage::usage_handler))
        // Caller identity: org id/name + plan (no emails).
        .route("/me", get(me::me_handler))
        .route("/v1/me", get(me::me_handler))
        .route(
            "/v1/integrations/fivetran/connect",
            post(fivetran::connect_fivetran_handler),
        )
        // Org-scoped top-level quarantine API (RFC-081) — backs the dashboard
        // Quarantine tab: list, replay-by-event-id, and per-event history.
        .route("/quarantine", get(quarantine::list_quarantine_handler))
        .route("/quarantine/summary", get(quarantine::run_summary_handler))
        .route("/quarantine/replay", post(quarantine::replay_all_handler))
        .route(
            "/quarantine/replay-history",
            get(quarantine::replay_history_all_handler),
        )
        // RFC-086: event-payload storage settings + purge.
        .route(
            "/settings/payload-storage",
            get(settings::get_payload_storage_handler).put(settings::set_payload_storage_handler),
        )
        .route(
            "/contracts/{id}/payload-storage",
            axum::routing::patch(settings::set_contract_payload_storage_handler),
        )
        .route(
            "/contracts/{id}/fail-policy",
            get(fail_policy::get_fail_policy_handler).patch(fail_policy::set_fail_policy_handler),
        )
        .route(
            "/contracts/{id}/drop-counts",
            get(fail_policy::drop_counts_handler),
        )
        .route(
            "/contracts/{id}/quarantine-guard/reset",
            post(fail_policy::reset_contract_guard_handler),
        )
        .route(
            "/settings/quarantine-guard",
            get(fail_policy::get_account_guard_handler)
                .patch(fail_policy::set_account_guard_handler),
        )
        .route(
            "/settings/quarantine-guard/reset",
            post(fail_policy::reset_account_guard_handler),
        )
        .route(
            "/contracts/{id}/purge-bodies",
            post(settings::purge_contract_bodies_handler),
        )
        // Kafka Ingress (RFC-025)
        .route(
            "/contracts/{id}/kafka-ingress",
            get(kafka_ingress::get_kafka_ingress_handler),
        )
        .route(
            "/contracts/{id}/kafka-ingress/enable",
            post(kafka_ingress::enable_kafka_ingress_handler),
        )
        .route(
            "/contracts/{id}/kafka-ingress/disable",
            axum::routing::delete(kafka_ingress::disable_kafka_ingress_handler),
        )
        // Kinesis Ingress (RFC-026)
        .route(
            "/contracts/{id}/kinesis-ingress",
            get(kinesis_ingress::get_kinesis_ingress_handler),
        )
        .route(
            "/contracts/{id}/kinesis-ingress/enable",
            post(kinesis_ingress::enable_kinesis_ingress_handler),
        )
        .route(
            "/contracts/{id}/kinesis-ingress/disable",
            axum::routing::delete(kinesis_ingress::disable_kinesis_ingress_handler),
        )
        .route(
            "/contracts/{id}/kinesis-ingress/rotate-credentials",
            post(kinesis_ingress::rotate_kinesis_credentials_handler),
        )
        // RFC-032: Contract Sharing & Publication
        .route(
            "/contracts/{id}/versions/{version}/publish",
            post(publication::publish_handler),
        )
        .route(
            "/contracts/publications",
            get(publication::list_my_publications_handler),
        )
        .route(
            "/contracts/publications/{publication_ref}",
            axum::routing::delete(publication::revoke_handler),
        )
        .route(
            "/contracts/import-published",
            post(publication::import_published_handler),
        )
        .route(
            "/contracts/{id}/import-status",
            get(publication::import_status_handler),
        )
        // RFC-034: Public Catalog — fork + export (auth required)
        .route(
            "/contracts/{id}/fork",
            post(public_catalog::fork_public_contract_handler),
        )
        .route(
            "/public-contract-families/{id}/fork",
            post(contract_families::fork_public_family_handler),
        )
        .route(
            "/contracts/{id}/export",
            post(public_catalog::export_fork_handler),
        )
        // RFC-033: Provider-Consumer Collaboration
        // Collaborator grants — owner-only writes, viewer+ reads.
        .route(
            "/contracts/{name}/collaborators",
            get(collaboration::list_collaborators_handler)
                .post(collaboration::grant_collaborator_handler),
        )
        .route(
            "/contracts/{name}/collaborators/{org_id}",
            axum::routing::patch(collaboration::patch_collaborator_handler)
                .delete(collaboration::revoke_collaborator_handler),
        )
        // Comments — any collaborator/owner can read and write.
        .route(
            "/contracts/{name}/comments",
            get(collaboration::list_comments_handler).post(collaboration::add_comment_handler),
        )
        .route(
            "/contracts/{name}/comments/{id}",
            axum::routing::delete(collaboration::delete_comment_handler),
        )
        .route(
            "/contracts/{name}/comments/{id}/resolve",
            post(collaboration::resolve_comment_handler),
        )
        // Change proposals — editor+ creates, reviewer+ decides, owner applies.
        .route(
            "/contracts/{name}/proposals",
            get(collaboration::list_proposals_handler).post(collaboration::create_proposal_handler),
        )
        .route(
            "/contracts/{name}/proposals/{id}",
            axum::routing::delete(collaboration::delete_proposal_handler),
        )
        .route(
            "/contracts/{name}/proposals/{id}/decide",
            post(collaboration::decide_proposal_handler),
        )
        .route(
            "/contracts/{name}/proposals/{id}/apply",
            post(collaboration::apply_proposal_handler),
        )
        // Semantic contract search prototype (RFC-122). Off unless
        // CONTRACT_SEARCH_ENABLED=true; see src/contract_search.rs.
        .route(
            "/contracts/search/related",
            get(contract_search::related_handler),
        )
        .route(
            "/contracts/search/duplicates",
            get(contract_search::duplicates_handler),
        )
        .route(
            "/contracts/search/suggest",
            post(contract_search::suggest_handler),
        )
        .route(
            "/contracts/search/reindex",
            post(contract_search::reindex_handler),
        )
        // Audit + stats
        .route("/audit", get(audit_log_handler))
        .route("/stats", get(global_stats_handler))
        // Saved-account playground. The anonymous twin is
        // POST /public/playground/validate (no key, no database, tighter cap).
        .route("/playground/validate", post(playground_handler))
        // P1-2: 1 MB body limit on all protected routes.
        // /contracts/infer/* is carved out below with a 10 MB cap (RFC-043 fix-2).
        .layer(tower_http::limit::RequestBodyLimitLayer::new(
            1024 * 1024, // 1 MB
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_api_key,
        ));

    // RFC-043 fix-2: inference routes get 10 MB — real OpenAPI specs (e.g.
    // Stripe's) exceed 1 MB; capping them at 1 MB causes 413 on first real use.
    // Auth middleware applied here so both groups share the same auth path.
    let infer = Router::new()
        // Contract inference — JSON samples
        .route("/contracts/infer", post(infer::infer_handler))
        // Contract inference — format-specific routes (RFC-006, RFC-035)
        .route(
            "/contracts/infer/avro",
            post(infer_avro::infer_avro_handler),
        )
        .route(
            "/contracts/infer/proto",
            post(infer_proto::infer_proto_handler),
        )
        .route(
            "/contracts/infer/openapi",
            post(infer_openapi::infer_openapi_handler),
        )
        // JSON Schema → native YAML preview (RFC scope B.4): no save, no DB.
        .route(
            "/contracts/infer/json-schema",
            post(infer_json_schema_handler),
        )
        // CSV inference (RFC-035)
        .route("/contracts/infer/csv", post(infer_csv::infer_csv_handler))
        // URL inference (RFC-037)
        .route("/contracts/infer/url", post(infer_url::infer_url_handler))
        .layer(tower_http::limit::RequestBodyLimitLayer::new(
            10 * 1024 * 1024, // 10 MB — matches v1_ingest cap
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_api_key,
        ));

    // Lineage import: real dbt manifest.json files are often several MB.
    // The org's asset and edge caps still bound what is stored.
    let lineage = Router::new()
        .route(
            "/lineage",
            get(impact::list_lineage_handler).post(impact::import_lineage_handler),
        )
        .layer(tower_http::limit::RequestBodyLimitLayer::new(
            10 * 1024 * 1024, // 10 MB
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_api_key,
        ));

    // v1 ingest: own sub-router so the 10 MB RequestBodyLimitLayer is scoped
    // to this route only and does not affect other routes.  Auth middleware
    // must be applied here too (not just on `protected`) because Axum merges
    // routers at the path level, not at the layer level.
    let v1 = Router::new()
        .route(
            "/v1/ingest/{contract_id}",
            post(v1_ingest::v1_ingest_handler),
        )
        // RFC-064: SMT version probe — cheap GET for dynamic contract reload.
        // Placed in the v1 router so the SMT can use the same API key and
        // namespace as the ingest route.
        .route(
            "/v1/contracts/{contract_id}/version",
            get(v1_contract_version_handler),
        )
        .route(
            "/v1/contracts/{id}/passed",
            get(passed_events::list_passed_events),
        )
        .layer(tower_http::limit::RequestBodyLimitLayer::new(
            10 * 1024 * 1024, // 10 MB — RFC-021
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_api_key,
        ));

    // RFC-050: scoped CORS layers.
    // public routes get the permissive wildcard layer;
    // authenticated routers get the origin-allowlist layer.
    // Layer order matters in Axum: .layer() wraps from outermost in,
    // so we apply CORS after merging so it wraps the correct sub-tree.
    let public_router = public.layer(public_cors);
    let auth_router = Router::new()
        .merge(protected)
        .merge(infer)
        .merge(lineage)
        .merge(v1)
        .layer(protected_cors);

    Router::new()
        .merge(public_router)
        .merge(auth_router)
        // Every error response gets the {"error", "status"} JSON shape, including
        // body-limit 413s, extractor 400/415s and unmatched-route 404/405s.
        .layer(middleware::from_fn(error::json_error_bodies))
        .layer(middleware::from_fn(observability::track_requests))
        // Request visibility (RFC: v1 request visibility): structured INFO
        // log per non-/ready request, plus a fire-and-forget api_request_log
        // row per API call (every endpoint except health/readiness/metrics
        // probes and static assets — see
        // request_log::is_excluded_from_api_request_log). Needs `State` to
        // reach the write queue, so it is layered with its own
        // `from_fn_with_state` rather than folded into `track_requests`.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            request_log::request_visibility,
        ))
        .layer(TraceLayer::new_for_http())
        // 30s budget. Logs the route and the stage that was in progress
        // (`handler`, `pool_acquire`, `db_statement`) and returns 504. Every
        // route now sits inside this one budget; a wedged worker is still
        // logged by the deadline thread because that wait does not yield.
        .layer(middleware::from_fn(request_limits::request_timeout))
        // Retire the old contractgate-api.fly.dev host (opt-in via the
        // LEGACY_API_HOSTS secret). Outside CORS/auth so a legacy request is
        // redirected before anything else runs.
        .layer(middleware::from_fn(error::redirect_legacy_hosts))
        // RFC-100: outermost so headers land on every response — including
        // 404s, 429s, CORS pre-flights, and /metrics 401s.
        .layer(middleware::from_fn(security_headers::security_headers))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    // ── CLI subcommand: scorecard-rollup ──────────────────────────────────────
    // Run the daily baseline rollup job and exit.
    // Usage: cargo run -- scorecard-rollup
    if std::env::args().any(|a| a == "scorecard-rollup") {
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "contractgate=info".into()),
            )
            .with(tracing_subscriber::fmt::layer())
            .init();
        let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
        let pool = request_limits::connect_pool(&database_url).await?;
        scorecard::run_baseline_rollup(&pool).await?;
        tracing::info!("scorecard-rollup complete");
        return Ok(());
    }

    // ── CLI subcommand: usage-reconcile ───────────────────────────────────────
    // One-shot up-only reconcile of org_monthly_usage from audit_log (RFC-083).
    // Usage: cargo run --bin contractgate-server -- usage-reconcile
    if std::env::args().any(|a| a == "usage-reconcile") {
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "contractgate=info".into()),
            )
            .with(tracing_subscriber::fmt::layer())
            .init();
        let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
        let pool = request_limits::connect_pool(&database_url).await?;
        let n = metering::reconcile_current_period(&pool).await?;
        tracing::info!(rows_raised = n, "usage-reconcile complete");
        return Ok(());
    }

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "contractgate=debug,tower_http=info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    // Install the Prometheus recorder before any metrics macros fire.
    // Must happen before the first request and before warm_cache (which
    // could theoretically emit metrics in future).
    observability::install_recorder();
    tracing::info!("Prometheus metrics recorder installed");
    // RFC-100: surface which /metrics auth mode is active so a prod deploy
    // without METRICS_AUTH_TOKEN produces an obvious startup warning.
    observability::log_metrics_auth_mode();

    let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");

    let pool = request_limits::connect_pool(&database_url).await?;
    tracing::info!("Connected to database");

    // Fail fast if the DB is missing columns this binary depends on (deploy
    // ordering guard — see dogfood finding 2026-07-20-missing-migration-034).
    verify_required_schema(&pool).await?;

    // RFC-066: explicit local-dev escape hatch. Defaults off so production is
    // always authenticated (JWT or DB-backed key). The legacy env-var master
    // key was removed.
    let dev_no_auth = std::env::var("CONTRACTGATE_DEV_NO_AUTH")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
        .unwrap_or(false);
    if dev_no_auth {
        tracing::warn!(
            "CONTRACTGATE_DEV_NO_AUTH is set — authenticated surface is OPEN (local/dev only)"
        );
    } else {
        tracing::info!("Authentication required (JWT + DB-backed API keys)");
    }

    // RFC-039: fetch Supabase JWKS for RS256 dashboard session auth.
    // Resolution order:
    //   1. SUPABASE_URL env var (explicit override — set this on Fly if
    //      DATABASE_URL parsing doesn't yield the correct project URL)
    //   2. Derived from DATABASE_URL (handles direct + pooler formats)
    let jwks_url: Option<String> = std::env::var("SUPABASE_URL")
        .ok()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .map(|u| format!("{}/auth/v1/.well-known/jwks.json", u.trim_end_matches('/')))
        .or_else(|| jwt_auth::jwks_url_from_database_url(&database_url));

    // RFC-052: initial fetch does not wrap in Arc — AppState::new does that.
    // A fetch failure is non-fatal: the background task will recover once the
    // network is up (today a startup failure was permanent until restart).
    let supabase_jwks: Option<JwkSet> = match &jwks_url {
        Some(url) => match jwt_auth::fetch_jwks(url).await {
            Ok(jwks) => {
                tracing::info!("Supabase JWKS loaded from {url} — Bearer JWT auth enabled");
                Some(jwks)
            }
            Err(e) => {
                tracing::warn!(
                    "Failed to fetch Supabase JWKS from {url}: {e} — \
                     JWT auth disabled at startup; background task will retry"
                );
                None
            }
        },
        None => {
            tracing::warn!(
                "Could not derive Supabase URL from DATABASE_URL and SUPABASE_URL is \
                 not set — Bearer JWT auth disabled"
            );
            None
        }
    };

    let state = Arc::new(AppState::new(pool, dev_no_auth, supabase_jwks, jwks_url));
    if state.trusted_ssr_token.is_some() {
        tracing::info!(
            "CONTRACTGATE_TRUSTED_SSR_TOKEN is set; a matching X-DCG-SSR-Token skips the public per-IP limit"
        );
    }
    if state.self_hosted {
        tracing::info!(
            "CONTRACTGATE_SELF_HOSTED is set — every org has paid features, unlimited events, the paid rate limit, and Enterprise retention"
        );
    }

    // Warm the compiled-contract cache with every stable + deprecated
    // version.  Failure here is logged but does not block boot.
    match state.warm_cache().await {
        Ok(()) => tracing::info!("contract cache warmed"),
        Err(e) => tracing::warn!("failed to warm contract cache: {:?}", e),
    }

    // RFC-025: restore Kafka consumers for all currently-enabled contracts.
    // Runs in the background; boot is not blocked if Confluent is unavailable.
    // Off by default (KAFKA_ENABLED): the Confluent account is closed and
    // restored consumers only spun in reconnect loops.
    if kafka_ingress::kafka_enabled() {
        state.kafka_consumers.restore_all(Arc::clone(&state)).await;
        tracing::info!("kafka consumer pool restored");
    } else {
        tracing::info!("kafka ingress disabled (KAFKA_ENABLED not true); consumers not started");
    }
    state
        .kinesis_consumers
        .restore_all(Arc::clone(&state))
        .await;
    tracing::info!("kinesis consumer pool restored");

    // RFC-051: spawn the API-key cache sweeper — runs every 5 min, evicts
    // expired entries and enforces the MAX_CACHE_ENTRIES cap.
    api_key_auth::ApiKeyCache::spawn_sweeper(state.key_cache.clone());
    tracing::info!("api-key cache sweeper spawned");

    // RFC-052: spawn the JWKS background refresh task (every ~10 min).
    // No-op when supabase_jwks_url is None (no Supabase URL configured).
    jwt_auth::spawn_jwks_refresh_task(
        Arc::clone(&state.supabase_jwks),
        state.supabase_jwks_url.clone(),
    );
    tracing::info!("JWKS background refresh task spawned");

    // Spawn background gauge-refresh tasks (RFC-016 §Decisions Q5).
    // Must be spawned after the pool is created and the recorder is installed.
    observability::spawn_gauge_tasks(state.db.clone());
    tracing::info!("metrics gauge-refresh tasks spawned");

    // RFC-083: periodic up-only reconcile of org_monthly_usage vs audit_log
    // (repairs fire-and-forget under-count; never lowers a counter).
    metering::spawn_usage_reconcile_task(state.db.clone());
    tracing::info!("usage reconcile background task spawned");

    // Migration 062: hard-delete expired sandbox orgs (and purge old
    // sandbox_key_mints rows) every 15 minutes. Belt-and-braces with the
    // pg_cron hooks in that migration.
    sandbox::spawn_cleanup_task(state.db.clone());
    tracing::info!("sandbox cleanup background task spawned");

    let app = build_router(Arc::clone(&state));

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3001);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("DataContractGate listening on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    // Drain the background-write queue so an orderly restart does not lose
    // audit/quarantine/forward rows that were queued but not yet written.
    tracing::info!("draining background write queue");
    state
        .write_queue
        .shutdown(std::time::Duration::from_secs(10))
        .await;
    tracing::info!("shutdown complete");

    Ok(())
}

/// Resolve when the process receives SIGINT (Ctrl-C) or SIGTERM (container
/// stop). Triggers Axum's graceful shutdown so in-flight requests finish and
/// the background-write queue can drain.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl-C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
