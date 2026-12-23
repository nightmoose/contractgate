//! `POST /v1/sandbox/key` — zero-signup trial key (migration 062).
//!
//! Unauthenticated. Mints an ephemeral `sandbox`-plan org plus one `cg_live_`
//! API key, good for [`crate::plan::SANDBOX_KEY_TTL_HOURS`] hours, so a coding
//! agent can deploy -> ingest -> egress without a human signing up first.
//!
//! Guardrails (all enforced server-side, see `src/plan.rs`):
//!   - DB-backed per-IP mint cap: [`crate::plan::SANDBOX_MAX_MINTS_PER_IP_PER_DAY`]
//!     keys / 24h, against `sandbox_key_mints` (migration 062).
//!   - Per-key rate limit: [`crate::plan::SANDBOX_RATE_LIMIT_RPS`] req/s, burst
//!     [`crate::plan::SANDBOX_RATE_LIMIT_BURST`] (existing RFC-021 per-key
//!     override columns — no new mechanism).
//!   - [`crate::plan::SANDBOX_DAILY_EVENT_LIMIT`] events/day
//!     (`metering::enforce_plan_limit`).
//!   - Max contracts: same as Free, via the existing unknown-plan fallback in
//!     `plan::free_resource_limit` — no new mechanism.
//!   - Expiry + route allowlist: enforced in `main.rs`'s `require_api_key`
//!     (`ValidatedKey::is_expired` / [`sandbox_route_allowed`]).
//!   - Periodic cleanup of expired sandbox orgs: [`spawn_cleanup_task`].

use axum::{
    extract::State,
    http::{HeaderMap, Method, StatusCode},
    response::IntoResponse,
    Json,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use crate::error::{AppResult, DbOpContext};
use crate::AppState;

const CLAIM_URL: &str = "https://app.datacontractgate.com/auth/signup";

/// Endpoints a sandbox key may call. Mirrors [`sandbox_route_allowed`] for
/// display in the mint response — kept as plain strings since the allowlist
/// itself is matched structurally, not against this list.
const ALLOWED_ENDPOINTS: &[&str] = &[
    "POST /contracts/deploy",
    "GET /contracts",
    "GET /contracts/{id}",
    "GET /contracts/{id}/versions",
    "GET /contracts/{id}/versions/{version}",
    "POST /v1/ingest/{contract_id}",
    "GET /v1/contracts/{contract_id}/version",
    "POST /egress/{contract_id}",
    "POST /public/playground/validate",
    "GET /quarantine",
    "GET /quarantine/summary",
    "GET /quarantine/replay-history",
    "GET /me",
];

/// Optional request body. Every field is optional, and an empty body (or one
/// with no `Content-Type`) is fine — `label` only affects the org's display
/// name.
#[derive(Debug, Default, Deserialize)]
struct MintRequest {
    #[serde(default)]
    #[allow(dead_code)] // accepted, not currently surfaced back to the caller
    label: Option<String>,
}

#[derive(Debug, Serialize)]
struct SandboxLimits {
    requests_per_second: u32,
    burst: u32,
    events_per_day: i64,
    max_contracts: i64,
}

#[derive(Debug, Serialize)]
struct MintResponse {
    api_key: String,
    org_id: Uuid,
    plan: &'static str,
    expires_at: chrono::DateTime<chrono::Utc>,
    limits: SandboxLimits,
    allowed_endpoints: Vec<&'static str>,
    claim_url: &'static str,
    note: String,
}

/// 24-hex-char CSPRNG-derived raw key: `cg_live_` + 48 lowercase hex chars,
/// same shape as `dashboard/app/api/keys/route.ts` and `fivetran.rs::mint_raw_key`.
fn mint_raw_key() -> String {
    let mut bytes = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
    format!("cg_live_{}", hex::encode(bytes))
}

/// Optional server-side pepper so the stored `ip_hash` isn't a bare
/// `SHA-256(ip)` rainbow-table target. Unset is fine — the raw IP still never
/// touches the database either way.
fn ip_salt() -> String {
    std::env::var("CONTRACTGATE_SANDBOX_IP_SALT").unwrap_or_default()
}

fn hash_ip(ip_label: &str) -> String {
    hex::encode(Sha256::digest(
        format!("{}{ip_label}", ip_salt()).as_bytes(),
    ))
}

/// `POST /v1/sandbox/key`. No API key required.
pub async fn mint_sandbox_key_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> AppResult<axum::response::Response> {
    // Best-effort parse: `{}`, a missing Content-Type, and an empty body are
    // all accepted — a malformed body just falls back to no label, it never
    // fails the request.
    let _req: MintRequest = if body.is_empty() {
        MintRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let ip_hash = hash_ip(&crate::client_ip_label(&headers));

    let mut tx = state.db.begin().await.db_op("sandbox_mint:begin")?;

    // Serialize concurrent mints from the same IP so the count-then-insert
    // below can't race past the cap. Different IPs take different lock keys
    // and never contend with each other.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(&ip_hash)
        .execute(&mut *tx)
        .await
        .db_op("sandbox_mint:advisory_lock")?;

    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sandbox_key_mints \
         WHERE ip_hash = $1 AND minted_at > now() - interval '24 hours'",
    )
    .bind(&ip_hash)
    .fetch_one(&mut *tx)
    .await
    .db_op("sandbox_mint:count_recent")?;

    if recent >= crate::plan::SANDBOX_MAX_MINTS_PER_IP_PER_DAY {
        // tx is dropped (and rolled back) here without committing.
        return Err(crate::error::AppError::SandboxMintRateLimited {
            max_per_day: crate::plan::SANDBOX_MAX_MINTS_PER_IP_PER_DAY,
        });
    }

    let org_id = Uuid::new_v4();
    let short = org_id.simple().to_string()[..8].to_string();
    let expires_at =
        chrono::Utc::now() + chrono::Duration::hours(crate::plan::SANDBOX_KEY_TTL_HOURS);

    sqlx::query("INSERT INTO orgs (id, name, slug, plan, expires_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(org_id)
        .bind(format!("Sandbox {short}"))
        .bind(format!("sandbox-{short}"))
        .bind(crate::plan::SANDBOX_PLAN)
        .bind(expires_at)
        .execute(&mut *tx)
        .await
        .db_op("sandbox_mint:insert_org")?;

    let raw_key = mint_raw_key();
    let key_prefix = &raw_key[..12];
    let key_hash = B64.encode(Sha256::digest(raw_key.as_bytes()));

    sqlx::query(
        r#"
        INSERT INTO api_keys
            (id, user_id, org_id, name, key_prefix, key_hash,
             rate_limit_rps, rate_limit_burst, expires_at)
        VALUES ($1, NULL, $2, 'Sandbox key', $3, $4, $5, $6, $7)
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(org_id)
    .bind(key_prefix)
    .bind(&key_hash)
    .bind(crate::plan::SANDBOX_RATE_LIMIT_RPS as i32)
    .bind(crate::plan::SANDBOX_RATE_LIMIT_BURST as i32)
    .bind(expires_at)
    .execute(&mut *tx)
    .await
    .db_op("sandbox_mint:insert_key")?;

    sqlx::query("INSERT INTO sandbox_key_mints (ip_hash, org_id) VALUES ($1, $2)")
        .bind(&ip_hash)
        .bind(org_id)
        .execute(&mut *tx)
        .await
        .db_op("sandbox_mint:insert_mint_row")?;

    tx.commit().await.db_op("sandbox_mint:commit")?;

    let note = format!(
        "This sandbox key expires in {}h. Replace it any time with a free, permanent key at {CLAIM_URL}.",
        crate::plan::SANDBOX_KEY_TTL_HOURS
    );

    let response = MintResponse {
        api_key: raw_key,
        org_id,
        plan: crate::plan::SANDBOX_PLAN,
        expires_at,
        limits: SandboxLimits {
            requests_per_second: crate::plan::SANDBOX_RATE_LIMIT_RPS,
            burst: crate::plan::SANDBOX_RATE_LIMIT_BURST,
            events_per_day: crate::plan::SANDBOX_DAILY_EVENT_LIMIT,
            max_contracts: crate::plan::FREE_CONTRACT_LIMIT,
        },
        allowed_endpoints: ALLOWED_ENDPOINTS.to_vec(),
        claim_url: CLAIM_URL,
        note,
    };

    Ok((StatusCode::CREATED, Json(response)).into_response())
}

// ---------------------------------------------------------------------------
// Route allowlist — deny by default (RFC/2026-12-22 sandbox-key feature)
// ---------------------------------------------------------------------------

/// `true` when a sandbox key may call `method path`. Matched structurally on
/// path segments (axum gives the raw request path, params already in place —
/// e.g. `/contracts/3fa8.../versions`), so a wildcard segment (`_`) stands in
/// for any path parameter. The contract-id segment under `/contracts/` is
/// additionally checked with `Uuid::parse_str` — `main.rs` only ever binds
/// that segment as `Path<Uuid>` there, so a non-UUID value (e.g. the literal
/// route names `scaffold`, `synth`, or a `/contracts/search/...` segment)
/// can't be a real contract id and must not structurally match the `id`
/// wildcard. Deny-by-default: a route not listed here — present today or
/// added later — falls through to `_ => false`.
///
/// Called from `main.rs`'s `require_api_key` for every request whose
/// validated key's plan is `sandbox`; non-sandbox keys and JWT sessions never
/// reach this check.
pub(crate) fn sandbox_route_allowed(method: &Method, path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let get = *method == Method::GET;
    let post = *method == Method::POST;
    match segs.as_slice() {
        ["me"] | ["v1", "me"] => get,
        ["contracts", "deploy"] => post,
        ["contracts"] => get,
        ["contracts", id] => get && Uuid::parse_str(id).is_ok(),
        ["contracts", id, "versions"] => get && Uuid::parse_str(id).is_ok(),
        ["contracts", id, "versions", _version] => get && Uuid::parse_str(id).is_ok(),
        ["v1", "ingest", _contract_id] => post,
        ["v1", "contracts", _contract_id, "version"] => get,
        ["egress", _contract_id] => post,
        ["quarantine"] => get,
        ["quarantine", "summary"] => get,
        ["quarantine", "replay-history"] => get,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Background cleanup
// ---------------------------------------------------------------------------

/// Spawn a background task that runs `cleanup_expired_sandbox_orgs()` and
/// `purge_expired_sandbox_key_mints()` every 15 minutes. Belt-and-braces with
/// the pg_cron hooks in migration 062 — this task is what actually runs on
/// any deployment where pg_cron isn't available (e.g. local/self-hosted).
pub fn spawn_cleanup_task(pool: sqlx::PgPool) {
    tokio::spawn(async move {
        let interval = Duration::from_secs(15 * 60);
        loop {
            match sqlx::query_scalar::<_, i32>("SELECT public.cleanup_expired_sandbox_orgs()")
                .fetch_one(&pool)
                .await
            {
                Ok(n) if n > 0 => {
                    tracing::info!(orgs_deleted = n, "sandbox cleanup: expired orgs removed")
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("sandbox cleanup: cleanup_expired_sandbox_orgs failed: {e}")
                }
            }
            match sqlx::query_scalar::<_, i32>("SELECT public.purge_expired_sandbox_key_mints()")
                .fetch_one(&pool)
                .await
            {
                Ok(n) if n > 0 => {
                    tracing::info!(rows_deleted = n, "sandbox cleanup: old mint rows purged")
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("sandbox cleanup: purge_expired_sandbox_key_mints failed: {e}")
                }
            }
            tokio::time::sleep(interval).await;
        }
    });
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_permits_the_documented_flow() {
        assert!(sandbox_route_allowed(&Method::POST, "/contracts/deploy"));
        assert!(sandbox_route_allowed(&Method::GET, "/contracts"));
        let cid = Uuid::new_v4();
        assert!(sandbox_route_allowed(
            &Method::GET,
            &format!("/contracts/{cid}")
        ));
        assert!(sandbox_route_allowed(
            &Method::GET,
            &format!("/contracts/{cid}/versions")
        ));
        assert!(sandbox_route_allowed(
            &Method::GET,
            &format!("/contracts/{cid}/versions/1.0.0")
        ));
        assert!(sandbox_route_allowed(
            &Method::GET,
            &format!("/contracts/{cid}/versions/latest-stable")
        ));
        assert!(sandbox_route_allowed(
            &Method::POST,
            &format!("/v1/ingest/{cid}")
        ));
        assert!(sandbox_route_allowed(
            &Method::GET,
            &format!("/v1/contracts/{cid}/version")
        ));
        assert!(sandbox_route_allowed(
            &Method::POST,
            &format!("/egress/{cid}")
        ));
        assert!(sandbox_route_allowed(&Method::GET, "/quarantine"));
        assert!(sandbox_route_allowed(&Method::GET, "/quarantine/summary"));
        assert!(sandbox_route_allowed(
            &Method::GET,
            "/quarantine/replay-history"
        ));
        assert!(sandbox_route_allowed(&Method::GET, "/me"));
        assert!(sandbox_route_allowed(&Method::GET, "/v1/me"));
    }

    #[test]
    fn allowlist_denies_write_admin_and_paid_routes() {
        let cid = Uuid::new_v4();
        // Writes on an otherwise-readable resource.
        assert!(!sandbox_route_allowed(
            &Method::DELETE,
            &format!("/contracts/{cid}")
        ));
        assert!(!sandbox_route_allowed(
            &Method::PATCH,
            &format!("/contracts/{cid}")
        ));
        assert!(!sandbox_route_allowed(&Method::POST, "/quarantine/replay"));
        assert!(!sandbox_route_allowed(
            &Method::POST,
            &format!("/contracts/{cid}/quarantine/replay")
        ));
        // Billing / org management / collaborators / search / streaming / impact.
        for path in [
            "/v1/integrations/fivetran/connect",
            "/contracts/search/suggest",
            "/settings/payload-storage",
            "/contract-families",
            "/lineage",
            "/contracts/scaffold",
            "/contracts/synth",
        ] {
            assert!(
                !sandbox_route_allowed(&Method::POST, path),
                "{path} must be denied"
            );
            assert!(
                !sandbox_route_allowed(&Method::GET, path),
                "{path} must be denied"
            );
        }
        assert!(!sandbox_route_allowed(
            &Method::POST,
            &format!("/contracts/{cid}/collaborators")
        ));
        assert!(!sandbox_route_allowed(
            &Method::POST,
            &format!("/contracts/{cid}/kafka-ingress/enable")
        ));
        // A brand-new route nobody added to the allowlist yet: deny by default.
        assert!(!sandbox_route_allowed(&Method::GET, "/totally/new/route"));
    }

    /// Regression test for the structural-match bug flagged in security
    /// review: a bare `/contracts/{non-uuid}` must not fall through to the
    /// `["contracts", id] => get` arm just because it has the right shape.
    /// `main.rs` only ever binds this segment as `Path<Uuid>`, so any
    /// non-UUID value here is a different route, not a contract id.
    #[test]
    fn allowlist_rejects_non_uuid_contract_id_segment() {
        for path in [
            "/contracts/scaffold",
            "/contracts/synth",
            "/contracts/search",
            "/contracts/not-a-uuid",
        ] {
            assert!(
                !sandbox_route_allowed(&Method::GET, path),
                "{path} must be denied: not a UUID contract id"
            );
        }
        let cid = Uuid::new_v4();
        for suffix in ["versions", "versions/1.0.0"] {
            let bad = format!("/contracts/not-a-uuid/{suffix}");
            assert!(
                !sandbox_route_allowed(&Method::GET, &bad),
                "{bad} must be denied: not a UUID contract id"
            );
            let good = format!("/contracts/{cid}/{suffix}");
            assert!(
                sandbox_route_allowed(&Method::GET, &good),
                "{good} must still be allowed: valid UUID contract id"
            );
        }
    }

    #[test]
    fn mint_request_accepts_empty_or_absent_label() {
        let empty: MintRequest = serde_json::from_str("{}").unwrap();
        assert!(empty.label.is_none());
        let labeled: MintRequest = serde_json::from_str(r#"{"label":"ci-run-42"}"#).unwrap();
        assert_eq!(labeled.label.as_deref(), Some("ci-run-42"));
    }

    #[test]
    fn ip_hash_never_contains_the_raw_label() {
        let h = hash_ip("203.0.113.42");
        assert!(!h.contains("203.0.113.42"));
        assert_eq!(h.len(), 64, "sha-256 hex digest is 64 chars");
    }
}
