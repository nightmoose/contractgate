//! API request visibility — `api_request_log` writes (migration 060).
//!
//! Purely operational: one row per API call — every endpoint except
//! health/readiness/metrics probes and static assets, see
//! `crate::request_log::is_excluded_from_api_request_log` — written
//! fire-and-forget from the background write queue so it never adds latency
//! to the request it describes. Never holds the raw API key — only the
//! `key_prefix` the caller already exposes in its own requests.

use crate::error::{AppResult, DbOpContext};
use sqlx::PgPool;
use uuid::Uuid;

/// One row to insert into `api_request_log`.
#[derive(Debug, Clone)]
pub struct ApiRequestLogInsert {
    pub org_id: Option<Uuid>,
    /// First 12 chars of the caller's API key (e.g. `cg_live_b6f5`), or
    /// `None` when the request used a JWT or presented no key at all.
    pub key_prefix: Option<String>,
    pub method: String,
    pub path: String,
    pub status: i32,
    pub latency_ms: i32,
}

/// Batch-insert request-log rows in a single round-trip.
pub async fn log_api_requests_batch(pool: &PgPool, rows: &[ApiRequestLogInsert]) -> AppResult<()> {
    if rows.is_empty() {
        return Ok(());
    }

    // org_id: None rows use nil UUID as sentinel; NULLIF converts to SQL NULL.
    let org_ids: Vec<Uuid> = rows
        .iter()
        .map(|r| r.org_id.unwrap_or(Uuid::nil()))
        .collect();
    let key_prefixes: Vec<String> = rows
        .iter()
        .map(|r| r.key_prefix.clone().unwrap_or_default())
        .collect();
    let methods: Vec<String> = rows.iter().map(|r| r.method.clone()).collect();
    let paths: Vec<String> = rows.iter().map(|r| r.path.clone()).collect();
    let statuses: Vec<i32> = rows.iter().map(|r| r.status).collect();
    let latencies: Vec<i32> = rows.iter().map(|r| r.latency_ms).collect();

    sqlx::query(
        r#"
        INSERT INTO api_request_log
            (org_id, key_prefix, method, path, status, latency_ms, created_at)
        SELECT
            NULLIF(org_id, '00000000-0000-0000-0000-000000000000'::uuid),
            NULLIF(key_prefix, ''),
            method, path, status, latency_ms,
            NOW()
        FROM UNNEST(
            $1::uuid[], $2::text[], $3::text[], $4::text[], $5::int[], $6::int[]
        ) AS t(org_id, key_prefix, method, path, status, latency_ms)
        "#,
    )
    .bind(&org_ids)
    .bind(&key_prefixes)
    .bind(&methods)
    .bind(&paths)
    .bind(&statuses)
    .bind(&latencies)
    .execute(pool)
    .await
    .db_op("log_api_requests_batch")?;

    Ok(())
}
