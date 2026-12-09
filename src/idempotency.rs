//! Idempotency-Key support for POST /v1/ingest (RFC-021).
//!
//! ### Semantics
//! - No header → no idempotency; request processed normally.
//! - First request with key K → process normally, store result.
//! - Repeat: same key + same body → return cached (status, response).
//! - Repeat: same key + different body → 422 conflict.
//! - `dry_run=true` → never stored (confirmed by the product owner 2026-05-01).
//! - TTL sweep is handled by a Supabase scheduled function; no in-process
//!   background task.
//!
//! ### Body hash
//! SHA-256 of the raw request bytes (hex-encoded).  Computed once before
//! parsing so it covers the exact bytes the client sent — content-type
//! agnostic and proof against re-serialisation differences.
//!
//! ### sqlx API
//! Uses the dynamic `sqlx::query` / `query_as` API (not the `query!` macro)
//! so no compile-time DB connection or `.sqlx` cache is required — consistent
//! with the rest of the codebase (see `api_key_auth.rs`, `storage.rs`).

use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Result of looking up an idempotency key before processing a request.
pub enum IdempotencyLookup {
    /// Key not found (or expired) — process the request normally.
    Miss,
    /// Key found, body hash matches — return this cached response.
    Hit {
        status_code: u16,
        response: serde_json::Value,
    },
    /// Key found but body hash differs — caller must return 422.
    Conflict,
}

/// DB row shape for the SELECT query.
#[derive(FromRow)]
struct IdempotencyRow {
    body_hash: String,
    status_code: i16,
    response: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Public helpers
// ---------------------------------------------------------------------------

/// Compute SHA-256 of raw bytes, return lowercase hex string.
pub fn body_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Look up `key` in the `idempotency_keys` table.
///
/// `org_id` scopes the lookup to the caller's own org (migration 056):
/// a row written by, or since overwritten by, a different org never
/// matches, even when the key string and contract_id are identical. This
/// is a second layer under the ownership + API-key scope checks the caller
/// runs first — see the handler in `v1_ingest.rs`. `None` only happens in
/// the dev `CONTRACTGATE_DEV_NO_AUTH` escape hatch, where it matches rows
/// stored with a `NULL` org_id (`IS NOT DISTINCT FROM`, not `=`, so `NULL`
/// compares equal to `NULL`).
///
/// Returns `Miss` when the key is absent *or* when the row has expired
/// (`expires_at < now()`); the caller treats both cases identically.
pub async fn lookup(
    db: &PgPool,
    key: &str,
    contract_id: Uuid,
    org_id: Option<Uuid>,
    hash: &str,
) -> Result<IdempotencyLookup, sqlx::Error> {
    let row = sqlx::query_as::<_, IdempotencyRow>(
        r#"
        SELECT body_hash, status_code, response
        FROM   idempotency_keys
        WHERE  key         = $1
          AND  contract_id = $2
          AND  org_id      IS NOT DISTINCT FROM $3
          AND  expires_at  > now()
        "#,
    )
    .bind(key)
    .bind(contract_id)
    .bind(org_id)
    .fetch_optional(db)
    .await?;

    match row {
        None => Ok(IdempotencyLookup::Miss),
        Some(r) if r.body_hash == hash => Ok(IdempotencyLookup::Hit {
            status_code: r.status_code as u16,
            response: r.response,
        }),
        Some(_) => Ok(IdempotencyLookup::Conflict),
    }
}

/// Store a completed response in `idempotency_keys`.
///
/// Uses `INSERT ... ON CONFLICT (org_id, key) DO UPDATE` so a concurrent
/// second request that raced past the initial `lookup` (Miss) safely
/// overwrites with the authoritative result. The conflict target is the
/// per-tenant unique index `idempotency_keys_org_key_nn_idx` (migration 059),
/// which treats `NULL` org_id as equal to `NULL` so the dev no-auth path
/// still dedupes. Two orgs may store the same key string without sharing a
/// row.
///
/// Migration 059 must be applied only after every running gateway instance
/// uses this binary. An older binary's `ON CONFLICT (key)` needs the `key`
/// primary key, and that constraint is what 059 drops. Staging and production
/// share one database, so a mixed deploy fails the old store path.
///
/// Not called when `dry_run = true`.
pub async fn store(
    db: &PgPool,
    key: &str,
    contract_id: Uuid,
    org_id: Option<Uuid>,
    hash: &str,
    status_code: u16,
    response: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(STORE_SQL)
        .bind(key)
        .bind(contract_id)
        .bind(org_id)
        .bind(hash)
        .bind(status_code as i16)
        .bind(response)
        .execute(db)
        .await?;

    Ok(())
}

/// Upsert used by [`store`]. Kept as a const so a unit test can assert the
/// conflict target without a database.
const STORE_SQL: &str = r#"
        INSERT INTO idempotency_keys
            (key, contract_id, org_id, body_hash, status_code, response, expires_at)
        VALUES
            ($1, $2, $3, $4, $5, $6, now() + INTERVAL '24 hours')
        ON CONFLICT (org_id, key) DO UPDATE
            SET contract_id = EXCLUDED.contract_id,
                org_id      = EXCLUDED.org_id,
                body_hash   = EXCLUDED.body_hash,
                status_code = EXCLUDED.status_code,
                response    = EXCLUDED.response,
                expires_at  = EXCLUDED.expires_at
        "#;

#[cfg(test)]
mod tests {
    use super::STORE_SQL;

    #[test]
    fn store_sql_conflicts_on_org_and_key() {
        assert!(
            STORE_SQL.contains("ON CONFLICT (org_id, key)"),
            "store() must upsert on the per-tenant unique index"
        );
    }
}
