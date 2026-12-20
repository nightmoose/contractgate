//! API request visibility: one structured INFO log line per request, and
//! one fire-and-forget `api_request_log` row for every API call — i.e.
//! everything except health/readiness/metrics probes and static assets
//! (see [`is_excluded_from_api_request_log`]).
//!
//! Layered globally (alongside [`crate::observability::track_requests`]), so
//! it sees every request after routing but before — and after — the
//! per-router auth middleware (`require_api_key`) runs deeper in the stack.
//! `org_id` is only known once auth resolves, which happens *inside*
//! `next.run()`, so this middleware hands auth a [`OrgSlot`] through the
//! request's extensions before calling `next` and reads it back afterwards —
//! the request object is the same one threaded through every layer, so the
//! slot inserted here is still visible (and still writable) deep inside the
//! stack.
//!
//! `key_prefix` never needs that trick: it is read directly off the
//! `x-api-key` header, which is still on the request at this outer layer,
//! regardless of whether auth ultimately accepts or rejects it. Only the
//! first 12 characters are kept (`cg_live_`/`cg_test_` + 4 hex chars) — long
//! enough to recognise which key made a call, far too short to ever be
//! usable as a credential. The raw key, the `Authorization` header, and
//! request/response bodies are never logged or persisted here.

use axum::{
    extract::{MatchedPath, Request, State},
    middleware::Next,
    response::Response,
};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use uuid::Uuid;

use crate::storage::ApiRequestLogInsert;
use crate::write_queue::WriteJob;
use crate::AppState;

/// Shared slot inserted into a request's extensions so the auth middleware
/// nested deeper in the router stack can report the org it resolved.
pub type OrgSlot = Arc<Mutex<Option<Uuid>>>;

/// Length of the stored key prefix: `cg_live_`/`cg_test_` (8 chars) + 4 more.
const KEY_PREFIX_LEN: usize = 12;

/// Paths that are health/readiness probes, not real traffic — excluded from
/// the INFO log so Fly's 15s `/ready` check (and any `/health` monitor) does
/// not spam logs.
fn is_probe_path(path: &str) -> bool {
    path == "/ready" || path == "/health"
}

/// File extensions served as static assets — never real API traffic, so
/// never worth a row in `api_request_log`.
const STATIC_ASSET_EXTENSIONS: &[&str] = &[
    ".js", ".css", ".png", ".jpg", ".jpeg", ".gif", ".svg", ".ico", ".woff", ".woff2", ".ttf",
    ".map",
];

/// Paths excluded from `api_request_log`: health/readiness/metrics probes
/// (exact match or `/…/` prefix, so sub-paths like `/health/live` are caught
/// too) and static assets, identified either by a known path or by a
/// trailing file extension. Everything else — `/v1/*` and every other API
/// route, authenticated or not — gets a row.
fn is_excluded_from_api_request_log(path: &str) -> bool {
    const PROBE_PREFIXES: &[&str] = &["/ready", "/health", "/metrics"];
    if PROBE_PREFIXES
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")))
    {
        return true;
    }

    if path == "/favicon.ico" || path == "/robots.txt" {
        return true;
    }
    if path.starts_with("/assets/") || path.starts_with("/static/") {
        return true;
    }
    STATIC_ASSET_EXTENSIONS
        .iter()
        .any(|ext| path.ends_with(ext))
}

/// Extract a safe, non-secret prefix from the `x-api-key` header, if present
/// and shaped like a DataContractGate key. Never returns anything beyond the
/// first 12 characters, and never looks at `Authorization`.
fn key_prefix_from_headers(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = headers.get("x-api-key")?.to_str().ok()?;
    let looks_like_key = raw.starts_with("cg_live_") || raw.starts_with("cg_test_");
    if looks_like_key && raw.len() >= KEY_PREFIX_LEN {
        Some(raw[..KEY_PREFIX_LEN].to_string())
    } else {
        None
    }
}

/// Record the org an auth middleware resolved for this request, so the
/// outer [`request_visibility`] layer can include it once the response comes
/// back. No-op if the request was never given a slot (e.g. unit tests that
/// build a bare `Request` without the outer middleware).
pub fn record_resolved_org(req: &Request, org_id: Uuid) {
    if let Some(slot) = req.extensions().get::<OrgSlot>() {
        *slot.lock().unwrap() = Some(org_id);
    }
}

/// Axum middleware: structured INFO log for every non-probe request, plus a
/// best-effort `api_request_log` row for every API call not excluded by
/// [`is_excluded_from_api_request_log`] (2xx/4xx/5xx alike, authenticated or
/// not). Never blocks or fails the request it describes — the DB write goes
/// through the bounded background queue, which drops silently on
/// backpressure or DB errors.
pub async fn request_visibility(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| req.uri().path().to_owned());

    if is_probe_path(&path) {
        return next.run(req).await;
    }

    let method = req.method().as_str().to_owned();
    let key_prefix = key_prefix_from_headers(req.headers());

    let org_slot: OrgSlot = Arc::new(Mutex::new(None));
    req.extensions_mut().insert(org_slot.clone());

    let start = Instant::now();
    let resp = next.run(req).await;
    let latency_ms = start.elapsed().as_millis().min(i64::MAX as u128) as i64;
    let status = resp.status().as_u16();
    let org_id = org_slot.lock().unwrap().take();

    let org_id_str = org_id.map(|id| id.to_string()).unwrap_or_default();
    let key_prefix_str = key_prefix.as_deref().unwrap_or("");

    tracing::info!(
        org_id = %org_id_str,
        key_prefix = %key_prefix_str,
        method = %method,
        path = %path,
        status = status,
        latency_ms = latency_ms,
        "http_request"
    );

    if let Some(row) =
        api_request_log_row_for(&path, &method, status, latency_ms, org_id, key_prefix)
    {
        state
            .write_queue
            .submit(WriteJob::ApiRequestLog { rows: vec![row] });
    }

    resp
}

/// Decide whether a request gets an `api_request_log` row, and build it.
/// `None` only for health/readiness/metrics probes and static assets (see
/// [`is_excluded_from_api_request_log`]) — every other API route, `/v1/*` or
/// not, authenticated or not, is in scope for this table. Pulled out of
/// [`request_visibility`] so the "which calls get persisted, with which
/// fields" decision is unit-testable without a router, a database, or the
/// write queue.
fn api_request_log_row_for(
    path: &str,
    method: &str,
    status: u16,
    latency_ms: i64,
    org_id: Option<Uuid>,
    key_prefix: Option<String>,
) -> Option<ApiRequestLogInsert> {
    if is_excluded_from_api_request_log(path) {
        return None;
    }
    Some(ApiRequestLogInsert {
        org_id,
        key_prefix,
        method: method.to_string(),
        path: path.to_string(),
        status: status as i32,
        latency_ms: latency_ms as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with(key: &str) -> axum::http::HeaderMap {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-api-key", key.parse().unwrap());
        headers
    }

    #[test]
    fn key_prefix_extracts_exactly_12_chars_and_never_the_full_key() {
        let full_key = "cg_live_b6f5d3a9c1e2f0001122334455";
        let prefix = key_prefix_from_headers(&headers_with(full_key)).expect("should match");
        assert_eq!(prefix, "cg_live_b6f5");
        assert_eq!(prefix.len(), 12);
        assert_ne!(prefix, full_key, "must never store the full key");
        assert!(
            !full_key[12..].is_empty() && !prefix.contains(&full_key[12..]),
            "prefix must not leak any material past the 12th char"
        );
    }

    #[test]
    fn key_prefix_handles_test_keys_missing_header_and_garbage() {
        assert_eq!(
            key_prefix_from_headers(&headers_with("cg_test_00112233445566")),
            Some("cg_test_0011".to_string())
        );
        assert_eq!(key_prefix_from_headers(&axum::http::HeaderMap::new()), None);
        assert_eq!(
            key_prefix_from_headers(&headers_with("not-a-dcg-key")),
            None
        );
        // Shorter than the 12-char prefix: nothing safe to report.
        assert_eq!(key_prefix_from_headers(&headers_with("cg_live_ab")), None);
    }

    #[test]
    fn probe_paths_are_ready_and_health_only() {
        assert!(is_probe_path("/ready"));
        assert!(is_probe_path("/health"));
        assert!(!is_probe_path(
            "/v1/ingest/00000000-0000-0000-0000-000000000000"
        ));
        assert!(!is_probe_path("/contracts"));
    }

    #[test]
    fn v1_and_non_v1_api_paths_get_a_row_across_2xx_4xx_and_5xx() {
        let org = Uuid::new_v4();
        for path in [
            "/v1/ingest/00000000-0000-0000-0000-000000000000",
            "/contracts",
            "/quarantine",
            "/public-contracts",
        ] {
            for status in [200u16, 404, 401, 500] {
                let row = api_request_log_row_for(
                    path,
                    "POST",
                    status,
                    12,
                    Some(org),
                    Some("cg_live_b6f5".to_string()),
                )
                .unwrap_or_else(|| panic!("{path} status {status} must still be logged"));
                assert_eq!(row.status, status as i32);
                assert_eq!(row.org_id, Some(org));
                assert_eq!(row.key_prefix.as_deref(), Some("cg_live_b6f5"));
            }
        }
    }

    #[test]
    fn unauthenticated_api_calls_still_get_a_row_with_no_org_or_prefix() {
        let row = api_request_log_row_for("/contracts", "GET", 200, 5, None, None)
            .expect("unauthenticated API calls are still logged");
        assert_eq!(row.org_id, None);
        assert_eq!(row.key_prefix, None);
    }

    #[test]
    fn probes_and_static_assets_never_get_a_row() {
        for path in [
            "/ready",
            "/health",
            "/metrics",
            "/ready/",
            "/health/live",
            "/metrics/custom",
            "/favicon.ico",
            "/robots.txt",
            "/assets/app.bundle.js",
            "/static/logo.png",
            "/dashboard/main.css",
            "/foo.woff2",
        ] {
            assert!(
                api_request_log_row_for(path, "GET", 200, 1, None, None).is_none(),
                "{path} must not enqueue an api_request_log row"
            );
        }
    }

    #[test]
    fn exclusion_check_does_not_false_positive_on_api_routes() {
        for path in [
            "/contracts",
            "/quarantine",
            "/v1/ingest/00000000-0000-0000-0000-000000000000",
            "/readyz",
            "/healthcheck",
            "/metrics-dashboard",
        ] {
            assert!(
                !is_excluded_from_api_request_log(path),
                "{path} must still be in scope for api_request_log"
            );
        }
    }

    #[test]
    fn record_resolved_org_is_a_noop_without_a_slot() {
        // No `OrgSlot` extension inserted (e.g. a route never reached by
        // `request_visibility`) — must not panic.
        let req = Request::new(axum::body::Body::empty());
        record_resolved_org(&req, Uuid::new_v4());
    }

    #[test]
    fn record_resolved_org_fills_the_slot_the_outer_layer_reads_back() {
        let mut req = Request::new(axum::body::Body::empty());
        let slot: OrgSlot = Arc::new(Mutex::new(None));
        req.extensions_mut().insert(slot.clone());

        let org = Uuid::new_v4();
        record_resolved_org(&req, org);

        assert_eq!(*slot.lock().unwrap(), Some(org));
    }
}
