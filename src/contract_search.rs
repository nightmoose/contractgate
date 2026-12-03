//! Prototype semantic (vector) contract search (RFC-122).
//!
//! Off by default. `CONTRACT_SEARCH_ENABLED=1|true` turns the routes on;
//! set only on staging (`fly.staging.toml`), same pattern as
//! `KAFKA_ENABLED` in `src/kafka_ingress.rs`. When the flag is off every
//! route here returns 404 before touching the database.
//!
//! Embeddings default to vendored potion-base-8M (`src/contract_search_embed.rs`)
//! with a hashed-trigram fallback when the model fails to load. Queries filter
//! `embedding_algo` so staging and production rows never mix.
//!
//! Vectors are stored in Postgres via pgvector (migration 055), which is
//! optional: a self-host or CI Postgres image without the extension never
//! gets the table. Routes return 503 there even when the flag is on,
//! matching `src/impact.rs`'s handling of an unapplied migration 054.
//!
//! Only the latest *stable* version of a contract is indexed. A
//! drafts-only contract (no stable version yet) is skipped by
//! `POST /contracts/search/reindex`, since there is no stable shape yet to
//! compare against.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

use dashmap::DashMap;

use crate::contract::{Contract, EgressLeakageMode, Ontology};
use crate::contract_search_embed::{
    active_embedding_algo, embed_text, vector_literal, SUGGEST_SIMILARITY_FLOOR,
};
use crate::contract_search_index::{
    delete_stale_embedding_rows, effective_parsed_json, upsert_contract_embedding,
};
use crate::contract_search_normalize::field_name_tokens;
use crate::error::{AppError, AppResult};
use crate::AppState;

/// Max samples accepted by suggest (per org request).
const SUGGEST_MAX_SAMPLES: usize = 50;
/// Max total JSON bytes across suggest samples.
const SUGGEST_MAX_SAMPLE_BYTES: usize = 256 * 1024;
/// Minimum spacing between reindex calls for one org.
const REINDEX_MIN_INTERVAL: Duration = Duration::from_secs(60);

const SCHEMA_MISSING: &str = "Semantic contract search is not available until migration \
055_contract_search.sql installs the vector extension and its table.";

/// How similar two contracts must be, and how much their field names must
/// overlap, before either is surfaced as a likely duplicate or conflict.
/// Calibrated on `tests/fixtures/contract_search_eval` (2026-12-02).
const DUPLICATE_SIMILARITY_THRESHOLD: f32 = 0.85;
const DUPLICATE_FIELD_OVERLAP_THRESHOLD: f64 = 0.5;

/// How many related-by-similarity candidates to pull before running the
/// (more expensive) field-level duplicate/conflict comparison.
const CANDIDATE_POOL_SIZE: i64 = 20;

// ---------------------------------------------------------------------------
// Flag
// ---------------------------------------------------------------------------

pub fn contract_search_enabled() -> bool {
    contract_search_enabled_from(std::env::var("CONTRACT_SEARCH_ENABLED").ok().as_deref())
}

fn contract_search_enabled_from(v: Option<&str>) -> bool {
    matches!(v.map(str::trim), Some(s) if s == "1" || s.eq_ignore_ascii_case("true"))
}

fn disabled_error() -> AppError {
    AppError::NotFound(
        "contract search is not enabled on this deployment (CONTRACT_SEARCH_ENABLED)".into(),
    )
}

fn ensure_enabled() -> AppResult<()> {
    if contract_search_enabled() {
        Ok(())
    } else {
        Err(disabled_error())
    }
}

pub async fn schema_ready(pool: &PgPool) -> AppResult<bool> {
    let ready: bool =
        sqlx::query_scalar("SELECT to_regclass('public.contract_search_embeddings') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    Ok(ready)
}

static REINDEX_LAST: OnceLock<DashMap<Uuid, Instant>> = OnceLock::new();

fn reindex_cooldown(org_id: Uuid) -> Result<(), AppError> {
    let map = REINDEX_LAST.get_or_init(DashMap::new);
    let now = Instant::now();
    // Single entry() call so the check-and-set is atomic under the shard
    // lock; a separate get() then insert() would let two concurrent
    // requests both pass the check before either records `now`.
    match map.entry(org_id) {
        dashmap::mapref::entry::Entry::Occupied(mut entry) => {
            if now.duration_since(*entry.get()) < REINDEX_MIN_INTERVAL {
                return Err(AppError::RateLimitExceeded(
                    crate::rate_limit::RateLimitOutcome {
                        allowed: false,
                        rate: 1,
                        limit: 1,
                        remaining: 0,
                        reset_unix: (chrono::Utc::now().timestamp() as u64)
                            + REINDEX_MIN_INTERVAL.as_secs(),
                        retry_after_ms: REINDEX_MIN_INTERVAL.as_millis() as u64,
                    },
                ));
            }
            entry.insert(now);
        }
        dashmap::mapref::entry::Entry::Vacant(entry) => {
            entry.insert(now);
        }
    }
    Ok(())
}

async fn ensure_contract_search_plan(
    pool: &PgPool,
    self_hosted: bool,
    org_id: Uuid,
) -> AppResult<()> {
    let plan = crate::storage::get_org_plan(pool, org_id)
        .await?
        .unwrap_or_else(|| "free".to_string());
    crate::plan::require_contract_search(self_hosted, &plan)
}

fn missing_schema() -> AppError {
    AppError::Unavailable(SCHEMA_MISSING.to_string())
}

/// Same dev-mode escape hatch as `impact.rs`: trust `x-org-id` only when no
/// API key auth is configured at all (local/compose/demo use).
fn optional_dev_org(state: &AppState, caller: Option<Uuid>, headers: &HeaderMap) -> Option<Uuid> {
    if caller.is_some() || state.auth_configured() {
        return caller;
    }
    headers
        .get("x-org-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
}

fn require_org(state: &AppState, org_id: Option<Uuid>) -> AppResult<Uuid> {
    org_id.ok_or_else(|| {
        if state.auth_configured() {
            AppError::Unauthorized
        } else {
            AppError::BadRequest(
                "no org context: auth is disabled (CONTRACTGATE_DEV_NO_AUTH), so send an \
                 `x-org-id` header with an existing org id"
                    .into(),
            )
        }
    })
}

// ---------------------------------------------------------------------------
// Field summaries + duplicate/conflict heuristics (pure, DB-free)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
struct FieldSummary {
    name: String,
    field_type: String,
    required: bool,
    pattern: Option<String>,
    allowed_values: Option<Vec<Value>>,
}

/// Pull field summaries out of a `contract_versions.parsed_json` value
/// (the serialized `Contract`). Tolerant of a missing/odd shape: an absent
/// `ontology.entities` array just yields no fields rather than an error, so
/// a stray row never breaks the whole related/duplicates response.
fn fields_from_parsed_json(parsed: &Value) -> Vec<FieldSummary> {
    parsed
        .get("ontology")
        .and_then(|o| o.get("entities"))
        .and_then(|e| e.as_array())
        .map(|arr| arr.iter().filter_map(field_summary_from_value).collect())
        .unwrap_or_default()
}

fn field_summary_from_value(f: &Value) -> Option<FieldSummary> {
    let name = f.get("name")?.as_str()?.to_string();
    let field_type = f.get("type")?.as_str()?.to_string();
    let required = f.get("required").and_then(Value::as_bool).unwrap_or(true);
    let pattern = f.get("pattern").and_then(Value::as_str).map(String::from);
    let allowed_values = f.get("enum").and_then(Value::as_array).cloned();
    Some(FieldSummary {
        name,
        field_type,
        required,
        pattern,
        allowed_values,
    })
}

/// Jaccard overlap of (lowercased) field name sets. 0.0 when either side
/// has no fields at all, so an unindexed-looking contract never scores as
/// a duplicate by accident.
fn field_token_set(fields: &[FieldSummary]) -> HashSet<String> {
    fields
        .iter()
        .flat_map(|f| field_name_tokens(&f.name))
        .collect()
}

fn field_name_overlap(a: &[FieldSummary], b: &[FieldSummary]) -> f64 {
    let a_names = field_token_set(a);
    let b_names = field_token_set(b);
    if a_names.is_empty() || b_names.is_empty() {
        return 0.0;
    }
    let intersection = a_names.intersection(&b_names).count();
    let union = a_names.union(&b_names).count();
    intersection as f64 / union as f64
}

/// For fields present (by name) on both sides, describe any disagreement
/// in type, required-ness, pattern, or enum. An empty result means the
/// overlapping fields agree everywhere they were compared.
fn field_conflicts(a: &[FieldSummary], b: &[FieldSummary]) -> Vec<String> {
    let mut b_by_tokens: HashMap<Vec<String>, &FieldSummary> = HashMap::new();
    for f in b {
        let mut tokens = field_name_tokens(&f.name);
        tokens.sort();
        b_by_tokens.insert(tokens, f);
    }
    let mut conflicts = Vec::new();
    for fa in a {
        let mut tokens = field_name_tokens(&fa.name);
        tokens.sort();
        let Some(fb) = b_by_tokens.get(&tokens) else {
            continue;
        };
        if fa.field_type != fb.field_type {
            conflicts.push(format!(
                "{}: type {} vs {}",
                fa.name, fa.field_type, fb.field_type
            ));
        }
        if fa.required != fb.required {
            conflicts.push(format!(
                "{}: required {} vs {}",
                fa.name, fa.required, fb.required
            ));
        }
        if fa.pattern.is_some() && fb.pattern.is_some() && fa.pattern != fb.pattern {
            conflicts.push(format!("{}: pattern differs", fa.name));
        }
        if fa.allowed_values.is_some()
            && fb.allowed_values.is_some()
            && fa.allowed_values != fb.allowed_values
        {
            conflicts.push(format!("{}: enum differs", fa.name));
        }
    }
    conflicts
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    Duplicate,
    Conflict,
}

/// Classify a candidate pair already known to be similar. Below the
/// similarity/overlap bar, a pair is not flagged at all (it may still show
/// up in `related`, just not in `duplicates`).
fn classify_pair(similarity: f32, field_overlap: f64, conflicts: &[String]) -> Option<Relation> {
    if similarity >= DUPLICATE_SIMILARITY_THRESHOLD
        && field_overlap >= DUPLICATE_FIELD_OVERLAP_THRESHOLD
    {
        if conflicts.is_empty() {
            Some(Relation::Duplicate)
        } else {
            Some(Relation::Conflict)
        }
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Shared DB helpers
// ---------------------------------------------------------------------------

async fn fetch_fields_for_contracts(
    pool: &PgPool,
    ids: &[Uuid],
) -> AppResult<HashMap<Uuid, Vec<FieldSummary>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(Uuid, Option<Value>, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (c.id) c.id, cv.parsed_json, cv.yaml_content
         FROM contracts c
         JOIN contract_versions cv ON cv.contract_id = c.id AND cv.state = 'stable'
         WHERE c.id = ANY($1)
         ORDER BY c.id, cv.promoted_at DESC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|(id, parsed, yaml_content)| {
            let fields = effective_parsed_json(parsed.as_ref(), &yaml_content)
                .as_ref()
                .map(fields_from_parsed_json)
                .unwrap_or_default();
            (id, fields)
        })
        .collect())
}

/// The caller's indexed embedding for `contract_id`, as a pgvector text
/// literal ready to rebind with a `$n::vector` cast. `None` when the
/// contract has not been indexed (or does not belong to this org).
type StaleEmbeddingRow = (
    Uuid,
    String,
    Option<String>,
    Uuid,
    Option<serde_json::Value>,
    String,
);

async fn rebuild_stale_embeddings_for_org(pool: &PgPool, org_id: Uuid) -> AppResult<()> {
    let algo = active_embedding_algo();
    let rows: Vec<StaleEmbeddingRow> = sqlx::query_as(
        "SELECT c.id, c.name, c.description, cv.id, cv.parsed_json, cv.yaml_content
         FROM contract_search_embeddings e
         JOIN contracts c ON c.id = e.contract_id AND c.deleted_at IS NULL
         JOIN contract_versions cv ON cv.id = e.contract_version_id AND cv.state = 'stable'
         WHERE e.org_id = $1 AND e.embedding_algo <> $2",
    )
    .bind(org_id)
    .bind(algo)
    .fetch_all(pool)
    .await?;
    for (contract_id, name, description, version_id, parsed_json, yaml_content) in rows {
        upsert_contract_embedding(
            pool,
            org_id,
            contract_id,
            version_id,
            &name,
            description.as_deref(),
            parsed_json.as_ref(),
            &yaml_content,
        )
        .await?;
    }
    Ok(())
}

async fn indexed_embedding_text(
    pool: &PgPool,
    org_id: Uuid,
    contract_id: Uuid,
) -> AppResult<Option<String>> {
    let algo = active_embedding_algo();
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT embedding::text FROM contract_search_embeddings
         WHERE contract_id = $1 AND org_id = $2 AND embedding_algo = $3",
    )
    .bind(contract_id)
    .bind(org_id)
    .bind(algo)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(t,)| t))
}

fn not_indexed_error(contract_id: Uuid) -> AppError {
    AppError::NotFound(format!(
        "contract {contract_id} is not indexed for search; call POST /contracts/search/reindex first"
    ))
}

// ---------------------------------------------------------------------------
// GET /contracts/search/related
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct RelatedQuery {
    contract_id: Uuid,
    #[serde(default)]
    limit: Option<i64>,
}

pub async fn related_handler(
    State(state): State<Arc<AppState>>,
    crate::OrgId(org_id): crate::OrgId,
    headers: HeaderMap,
    Query(q): Query<RelatedQuery>,
) -> AppResult<Json<Value>> {
    ensure_enabled()?;
    let org_id = require_org(&state, optional_dev_org(&state, org_id, &headers))?;
    ensure_contract_search_plan(&state.db, state.self_hosted, org_id).await?;
    if !schema_ready(&state.db).await? {
        return Err(missing_schema());
    }
    rebuild_stale_embeddings_for_org(&state.db, org_id).await?;
    let limit = q.limit.unwrap_or(10).clamp(1, 50);
    let algo = active_embedding_algo();

    let Some(embedding_text) = indexed_embedding_text(&state.db, org_id, q.contract_id).await?
    else {
        return Err(not_indexed_error(q.contract_id));
    };

    let rows: Vec<(Uuid, String, Option<String>, f64)> = sqlx::query_as(
        "SELECT e.contract_id, c.name, cv.version, 1 - (e.embedding <=> $1::vector) AS similarity
         FROM contract_search_embeddings e
         JOIN contracts c ON c.id = e.contract_id AND c.deleted_at IS NULL
         LEFT JOIN contract_versions cv ON cv.id = e.contract_version_id
         WHERE e.org_id = $2 AND e.contract_id <> $3 AND e.embedding_algo = $5
         ORDER BY e.embedding <=> $1::vector
         LIMIT $4",
    )
    .bind(&embedding_text)
    .bind(org_id)
    .bind(q.contract_id)
    .bind(limit)
    .bind(algo)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({
        "contract_id": q.contract_id,
        "embedding_algo": algo,
        "results": rows.into_iter().map(|(id, name, version, similarity)| json!({
            "contract_id": id,
            "name": name,
            "latest_stable_version": version,
            "similarity": similarity,
        })).collect::<Vec<_>>(),
    })))
}

// ---------------------------------------------------------------------------
// GET /contracts/search/duplicates
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct DuplicatesQuery {
    contract_id: Uuid,
}

pub async fn duplicates_handler(
    State(state): State<Arc<AppState>>,
    crate::OrgId(org_id): crate::OrgId,
    headers: HeaderMap,
    Query(q): Query<DuplicatesQuery>,
) -> AppResult<Json<Value>> {
    ensure_enabled()?;
    let org_id = require_org(&state, optional_dev_org(&state, org_id, &headers))?;
    ensure_contract_search_plan(&state.db, state.self_hosted, org_id).await?;
    if !schema_ready(&state.db).await? {
        return Err(missing_schema());
    }
    rebuild_stale_embeddings_for_org(&state.db, org_id).await?;
    let algo = active_embedding_algo();

    let Some(embedding_text) = indexed_embedding_text(&state.db, org_id, q.contract_id).await?
    else {
        return Err(not_indexed_error(q.contract_id));
    };

    let candidates: Vec<(Uuid, String, f64)> = sqlx::query_as(
        "SELECT e.contract_id, c.name, 1 - (e.embedding <=> $1::vector) AS similarity
         FROM contract_search_embeddings e
         JOIN contracts c ON c.id = e.contract_id AND c.deleted_at IS NULL
         WHERE e.org_id = $2 AND e.contract_id <> $3 AND e.embedding_algo = $5
         ORDER BY e.embedding <=> $1::vector
         LIMIT $4",
    )
    .bind(&embedding_text)
    .bind(org_id)
    .bind(q.contract_id)
    .bind(CANDIDATE_POOL_SIZE)
    .bind(algo)
    .fetch_all(&state.db)
    .await?;

    let mut lookup_ids: Vec<Uuid> = candidates.iter().map(|(id, _, _)| *id).collect();
    lookup_ids.push(q.contract_id);
    let fields_by_contract = fetch_fields_for_contracts(&state.db, &lookup_ids).await?;
    let empty = Vec::new();
    let target_fields = fields_by_contract.get(&q.contract_id).unwrap_or(&empty);

    let mut likely_duplicates = Vec::new();
    let mut likely_conflicts = Vec::new();
    for (id, name, similarity) in candidates {
        let other_fields = fields_by_contract.get(&id).unwrap_or(&empty);
        let overlap = field_name_overlap(target_fields, other_fields);
        let conflicts = field_conflicts(target_fields, other_fields);
        match classify_pair(similarity as f32, overlap, &conflicts) {
            Some(Relation::Duplicate) => likely_duplicates.push(json!({
                "contract_id": id,
                "name": name,
                "similarity": similarity,
                "field_overlap": overlap,
                "reason": "high similarity and overlapping field names, no type/required/pattern/enum disagreement found",
            })),
            Some(Relation::Conflict) => likely_conflicts.push(json!({
                "contract_id": id,
                "name": name,
                "similarity": similarity,
                "field_overlap": overlap,
                "conflicts": conflicts,
                "reason": "high similarity and overlapping field names, but some fields disagree on type, required, pattern, or enum",
            })),
            None => {}
        }
    }

    Ok(Json(json!({
        "contract_id": q.contract_id,
        "likely_duplicates": likely_duplicates,
        "likely_conflicts": likely_conflicts,
    })))
}

// ---------------------------------------------------------------------------
// POST /contracts/search/suggest
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SuggestRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    samples: Vec<Value>,
}

pub async fn suggest_handler(
    State(state): State<Arc<AppState>>,
    crate::OrgId(org_id): crate::OrgId,
    headers: HeaderMap,
    Json(body): Json<SuggestRequest>,
) -> AppResult<Json<Value>> {
    ensure_enabled()?;
    let org_id = require_org(&state, optional_dev_org(&state, org_id, &headers))?;
    ensure_contract_search_plan(&state.db, state.self_hosted, org_id).await?;
    if !schema_ready(&state.db).await? {
        return Err(missing_schema());
    }
    rebuild_stale_embeddings_for_org(&state.db, org_id).await?;
    if body.samples.is_empty() {
        return Err(AppError::BadRequest(
            "at least one sample is required".into(),
        ));
    }
    if body.samples.len() > SUGGEST_MAX_SAMPLES {
        return Err(AppError::BadRequest(format!(
            "at most {SUGGEST_MAX_SAMPLES} samples are allowed"
        )));
    }
    let sample_bytes: usize = body
        .samples
        .iter()
        .map(|s| serde_json::to_vec(s).map(|v| v.len()).unwrap_or(0))
        .sum();
    if sample_bytes > SUGGEST_MAX_SAMPLE_BYTES {
        return Err(AppError::BadRequest(format!(
            "sample payload exceeds {SUGGEST_MAX_SAMPLE_BYTES} bytes"
        )));
    }
    for (i, s) in body.samples.iter().enumerate() {
        if !s.is_object() {
            return Err(AppError::BadRequest(format!(
                "sample[{i}] is not a JSON object"
            )));
        }
    }

    let entities = crate::infer::infer_fields_from_objects_pub(&body.samples);
    let field_names: Vec<String> = entities.iter().map(|f| f.name.clone()).collect();
    let name = body
        .name
        .clone()
        .unwrap_or_else(|| "suggested_contract".to_string());

    let contract = Contract {
        version: "1.0".to_string(),
        name: name.clone(),
        description: body.notes.clone(),
        compliance_mode: false,
        egress_leakage_mode: EgressLeakageMode::Off,
        ontology: Ontology { entities },
        glossary: vec![],
        metrics: vec![],
        quality: vec![],
        envelope: None,
        null_as_absent: crate::infer::samples_have_nulls(&body.samples),
        on_fail: crate::contract::OnFailMode::Quarantine,
        on_fail_locked: false,
        quarantine_guard: crate::contract::QuarantineGuardConfig::default(),
        cross_field: Vec::new(),
    };
    let yaml_sketch = serde_yaml::to_string(&contract)
        .map_err(|e| AppError::Internal(format!("yaml serialisation failed: {e}")))?;

    let text = format!(
        "{} {} {}",
        name,
        body.notes.clone().unwrap_or_default(),
        field_names.join(" ")
    );
    let literal = vector_literal(&embed_text(&text));
    let algo = active_embedding_algo();

    let nearest: Vec<(Uuid, String, f64, Vec<String>)> = sqlx::query_as(
        "SELECT e.contract_id, c.name, 1 - (e.embedding <=> $1::vector) AS similarity, e.field_names
         FROM contract_search_embeddings e
         JOIN contracts c ON c.id = e.contract_id AND c.deleted_at IS NULL
         WHERE e.org_id = $2 AND e.embedding_algo = $3
         ORDER BY e.embedding <=> $1::vector
         LIMIT 5",
    )
    .bind(&literal)
    .bind(org_id)
    .bind(algo)
    .fetch_all(&state.db)
    .await?;

    let best_similarity = nearest.first().map(|(_, _, sim, _)| *sim).unwrap_or(0.0);
    let close_match = best_similarity >= SUGGEST_SIMILARITY_FLOOR;

    let sample_field_set: HashSet<String> = field_names
        .iter()
        .flat_map(|f| field_name_tokens(f))
        .collect();
    let nearest_json: Vec<Value> = nearest
        .into_iter()
        .map(|(id, nname, similarity, other_fields)| {
            let overlapping_fields: Vec<String> = other_fields
                .into_iter()
                .filter(|f| {
                    field_name_tokens(f)
                        .into_iter()
                        .any(|t| sample_field_set.contains(&t))
                })
                .collect();
            json!({
                "contract_id": id,
                "name": nname,
                "similarity": similarity,
                "overlapping_fields": overlapping_fields,
            })
        })
        .collect();

    Ok(Json(json!({
        "field_count": field_names.len(),
        "sample_count": body.samples.len(),
        "yaml_sketch": yaml_sketch,
        "close_match": close_match,
        "similarity_floor": SUGGEST_SIMILARITY_FLOOR,
        "embedding_algo": algo,
        "nearest": nearest_json,
    })))
}

// ---------------------------------------------------------------------------
// POST /contracts/search/reindex
// ---------------------------------------------------------------------------

type ReindexCandidateRow = (Uuid, String, Option<String>, Uuid, Option<Value>, String);

pub async fn reindex_handler(
    State(state): State<Arc<AppState>>,
    crate::OrgId(org_id): crate::OrgId,
    headers: HeaderMap,
) -> AppResult<Json<Value>> {
    ensure_enabled()?;
    let org_id = require_org(&state, optional_dev_org(&state, org_id, &headers))?;
    ensure_contract_search_plan(&state.db, state.self_hosted, org_id).await?;
    if !schema_ready(&state.db).await? {
        return Err(missing_schema());
    }
    reindex_cooldown(org_id)?;

    let removed = delete_stale_embedding_rows(&state.db, org_id).await?;

    let rows: Vec<ReindexCandidateRow> = sqlx::query_as(
        "SELECT DISTINCT ON (c.id) c.id, c.name, c.description, cv.id, cv.parsed_json, cv.yaml_content
         FROM contracts c
         JOIN contract_versions cv ON cv.contract_id = c.id AND cv.state = 'stable'
         WHERE c.org_id = $1 AND c.deleted_at IS NULL
         ORDER BY c.id, cv.promoted_at DESC",
    )
    .bind(org_id)
    .fetch_all(&state.db)
    .await?;

    let total_contracts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM contracts WHERE org_id = $1 AND deleted_at IS NULL",
    )
    .bind(org_id)
    .fetch_one(&state.db)
    .await?;

    let mut indexed: i64 = 0;
    for (contract_id, name, description, version_id, parsed_json, yaml_content) in &rows {
        upsert_contract_embedding(
            &state.db,
            org_id,
            *contract_id,
            *version_id,
            name,
            description.as_deref(),
            parsed_json.as_ref(),
            yaml_content,
        )
        .await?;
        indexed += 1;
    }

    Ok(Json(json!({
        "indexed": indexed,
        "removed_stale_rows": removed,
        "skipped_no_stable_version": total_contracts - indexed,
        "total_contracts": total_contracts,
        "embedding_algo": active_embedding_algo(),
    })))
}

pub fn merge_openapi(paths: &mut serde_json::Map<String, Value>) {
    if !contract_search_enabled() {
        return;
    }
    let auth = json!([{ "ApiKeyAuth": [] }]);
    let plan_limit = json!({
        "description": "Hosted Free plans do not include contract search. error and code are plan_limit, resource is contract_search.",
        "content": {"application/json": {"schema": {"type": "object", "properties": {
            "error": {"type": "string", "const": "plan_limit"},
            "code": {"type": "string", "const": "plan_limit"},
            "resource": {"type": "string", "const": "contract_search"},
            "message": {"type": "string"}
        }}}}
    });
    let missing = json!({
        "description": "Migration 055_contract_search.sql has not installed the vector extension/table on this database yet."
    });
    let not_indexed = json!({
        "description": "Either CONTRACT_SEARCH_ENABLED is not set on this deployment (default off, staging only), or the contract has not been indexed yet (call POST /contracts/search/reindex first)."
    });
    let disabled = json!({
        "description": "CONTRACT_SEARCH_ENABLED is not set on this deployment (default off; staging only)."
    });
    let result_schema = json!({"type": "object", "properties": {
        "contract_id": {"type": "string", "format": "uuid"},
        "name": {"type": "string"},
        "latest_stable_version": {"type": ["string", "null"]},
        "similarity": {"type": "number"}
    }});

    paths.insert(
        "/contracts/search/related".into(),
        json!({"get": {
            "operationId": "contract_search_related",
            "summary": "Prototype: nearest indexed contracts by embedding similarity",
            "parameters": [
                {"name": "contract_id", "in": "query", "required": true, "schema": {"type": "string", "format": "uuid"}},
                {"name": "limit", "in": "query", "required": false, "schema": {"type": "integer", "default": 10, "minimum": 1, "maximum": 50}}
            ],
            "responses": {
                "200": {"description": "Nearest contracts by embedding similarity", "content": {"application/json": {"schema": {"type": "object", "properties": {
                    "contract_id": {"type": "string", "format": "uuid"},
                    "results": {"type": "array", "items": result_schema.clone()}
                }}}}},
                "401": {"description": "Missing or invalid credentials"},
                "402": plan_limit.clone(),
                "404": not_indexed.clone(),
                "503": missing.clone()
            },
            "security": auth.clone()
        }}),
    );
    paths.insert(
        "/contracts/search/duplicates".into(),
        json!({"get": {
            "operationId": "contract_search_duplicates",
            "summary": "Prototype: likely duplicate and likely conflicting contracts",
            "description": "A candidate is flagged only above a high similarity and field-name-overlap bar. Duplicates agree on overlapping field types/required/pattern/enum; conflicts disagree on at least one.",
            "parameters": [
                {"name": "contract_id", "in": "query", "required": true, "schema": {"type": "string", "format": "uuid"}}
            ],
            "responses": {
                "200": {"description": "Likely duplicates and conflicts", "content": {"application/json": {"schema": {"type": "object", "properties": {
                    "contract_id": {"type": "string", "format": "uuid"},
                    "likely_duplicates": {"type": "array", "items": {"type": "object"}},
                    "likely_conflicts": {"type": "array", "items": {"type": "object"}}
                }}}}},
                "401": {"description": "Missing or invalid credentials"},
                "402": plan_limit.clone(),
                "404": not_indexed.clone(),
                "503": missing.clone()
            },
            "security": auth.clone()
        }}),
    );
    paths.insert(
        "/contracts/search/suggest".into(),
        json!({"post": {
            "operationId": "contract_search_suggest",
            "summary": "Prototype: suggest a contract sketch and nearest contracts from a sample",
            "description": "Infers fields from the sample(s) with the same engine as POST /contracts/infer, embeds the result, and returns the closest indexed contracts alongside a modest YAML sketch.",
            "requestBody": {"required": true, "content": {"application/json": {"schema": {"type": "object", "required": ["samples"], "properties": {
                "name": {"type": ["string", "null"]},
                "notes": {"type": ["string", "null"]},
                "samples": {"type": "array", "items": {"type": "object"}, "minItems": 1}
            }}}}},
            "responses": {
                "200": {"description": "Suggested sketch and nearest contracts", "content": {"application/json": {"schema": {"type": "object", "properties": {
                    "field_count": {"type": "integer"},
                    "sample_count": {"type": "integer"},
                    "yaml_sketch": {"type": "string"},
                    "nearest": {"type": "array", "items": {"type": "object"}}
                }}}}},
                "400": {"description": "No samples, or a sample is not a JSON object"},
                "401": {"description": "Missing or invalid credentials"},
                "402": plan_limit.clone(),
                "404": disabled.clone(),
                "503": missing.clone()
            },
            "security": auth.clone()
        }}),
    );
    paths.insert(
        "/contracts/search/reindex".into(),
        json!({"post": {
            "operationId": "contract_search_reindex",
            "summary": "Prototype: rebuild the embedding index for the caller's org",
            "description": "Indexes each contract's latest stable version. A contract with no stable version is skipped.",
            "responses": {
                "200": {"description": "Reindex counts", "content": {"application/json": {"schema": {"type": "object", "properties": {
                    "indexed": {"type": "integer"},
                    "skipped_no_stable_version": {"type": "integer"},
                    "total_contracts": {"type": "integer"}
                }}}}},
                "401": {"description": "Missing or invalid credentials"},
                "402": plan_limit.clone(),
                "404": disabled.clone(),
                "429": {"description": "Reindex was called within the last minute for this org"},
                "503": missing.clone()
            },
            "security": auth.clone()
        }}),
    );
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- flag --

    #[test]
    fn flag_parsing_matches_kafka_enabled_convention() {
        assert!(!contract_search_enabled_from(None));
        assert!(!contract_search_enabled_from(Some("")));
        assert!(!contract_search_enabled_from(Some("false")));
        assert!(!contract_search_enabled_from(Some("0")));
        assert!(contract_search_enabled_from(Some("true")));
        assert!(contract_search_enabled_from(Some("TRUE")));
        assert!(contract_search_enabled_from(Some("1")));
    }

    #[test]
    fn disabled_flag_response_is_404() {
        use axum::response::IntoResponse;
        let resp = disabled_error().into_response();
        assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn missing_schema_response_is_503() {
        use axum::response::IntoResponse;
        let resp = missing_schema().into_response();
        assert_eq!(resp.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    }

    // -- reindex cooldown --

    #[test]
    fn reindex_cooldown_blocks_second_call_then_recovers() {
        let org_id = Uuid::new_v4();
        assert!(reindex_cooldown(org_id).is_ok());
        assert!(
            reindex_cooldown(org_id).is_err(),
            "second call inside the cooldown window should be rate limited"
        );
        // A fresh org is unaffected by another org's cooldown.
        assert!(reindex_cooldown(Uuid::new_v4()).is_ok());
    }

    // -- field summaries --

    fn field(name: &str, ty: &str, required: bool) -> FieldSummary {
        FieldSummary {
            name: name.to_string(),
            field_type: ty.to_string(),
            required,
            pattern: None,
            allowed_values: None,
        }
    }

    #[test]
    fn parses_fields_from_parsed_json_shape() {
        let parsed = json!({
            "ontology": {
                "entities": [
                    {"name": "user_id", "type": "string", "required": true},
                    {"name": "amount", "type": "integer", "required": false, "pattern": null},
                ]
            }
        });
        let fields = fields_from_parsed_json(&parsed);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "user_id");
        assert_eq!(fields[0].field_type, "string");
        assert!(fields[0].required);
        assert!(!fields[1].required);
    }

    #[test]
    fn missing_ontology_yields_no_fields_not_an_error() {
        let parsed = json!({"name": "x"});
        assert!(fields_from_parsed_json(&parsed).is_empty());
    }

    #[test]
    fn field_name_overlap_is_jaccard_on_names() {
        let a = vec![field("id", "string", true), field("email", "string", true)];
        let b = vec![field("id", "string", true), field("phone", "string", true)];
        // intersection {id} = 1, union {id,email,phone} = 3
        assert!((field_name_overlap(&a, &b) - (1.0 / 3.0)).abs() < 1e-9);
    }

    #[test]
    fn field_name_overlap_is_zero_when_either_side_empty() {
        let a: Vec<FieldSummary> = vec![];
        let b = vec![field("id", "string", true)];
        assert_eq!(field_name_overlap(&a, &b), 0.0);
        assert_eq!(field_name_overlap(&b, &a), 0.0);
    }

    #[test]
    fn field_conflicts_detects_type_and_required_disagreement() {
        let a = vec![field("amount", "integer", true)];
        let b = vec![field("amount", "float", false)];
        let conflicts = field_conflicts(&a, &b);
        assert_eq!(conflicts.len(), 2);
        assert!(conflicts.iter().any(|c| c.contains("type")));
        assert!(conflicts.iter().any(|c| c.contains("required")));
    }

    #[test]
    fn field_conflicts_is_empty_for_agreeing_overlap() {
        let a = vec![
            field("amount", "integer", true),
            field("only_a", "string", true),
        ];
        let b = vec![
            field("amount", "integer", true),
            field("only_b", "string", true),
        ];
        assert!(field_conflicts(&a, &b).is_empty());
    }

    // -- classification --

    #[test]
    fn high_similarity_high_overlap_no_conflicts_is_duplicate() {
        let relation = classify_pair(0.95, 0.8, &[]);
        assert_eq!(relation, Some(Relation::Duplicate));
    }

    #[test]
    fn high_similarity_high_overlap_with_conflicts_is_conflict() {
        let conflicts = vec!["amount: type integer vs float".to_string()];
        let relation = classify_pair(0.95, 0.8, &conflicts);
        assert_eq!(relation, Some(Relation::Conflict));
    }

    #[test]
    fn low_similarity_is_not_flagged_even_with_overlap() {
        let relation = classify_pair(0.5, 0.9, &[]);
        assert_eq!(relation, None);
    }

    #[test]
    fn high_similarity_low_overlap_is_not_flagged() {
        let relation = classify_pair(0.95, 0.1, &[]);
        assert_eq!(relation, None);
    }

    // -- YAML-only contracts (parsed_json NULL, as left by promote) --

    fn fields_from_yaml_only(yaml_content: &str) -> Vec<FieldSummary> {
        effective_parsed_json(None, yaml_content)
            .as_ref()
            .map(fields_from_parsed_json)
            .unwrap_or_default()
    }

    const YAML_A: &str = r#"
version: "1.0"
name: "orders_a"
ontology:
  entities:
    - name: order_id
      type: string
      required: true
    - name: amount
      type: integer
      required: true
"#;

    const YAML_B_SAME_FIELDS: &str = r#"
version: "1.0"
name: "orders_b"
ontology:
  entities:
    - name: order_id
      type: string
      required: true
    - name: amount
      type: integer
      required: true
"#;

    const YAML_B_TYPE_MISMATCH: &str = r#"
version: "1.0"
name: "orders_b"
ontology:
  entities:
    - name: order_id
      type: string
      required: true
    - name: amount
      type: float
      required: true
"#;

    #[test]
    fn yaml_only_contracts_with_identical_fields_classify_as_duplicate() {
        let a = fields_from_yaml_only(YAML_A);
        let b = fields_from_yaml_only(YAML_B_SAME_FIELDS);
        assert_eq!(a.len(), 2);
        let overlap = field_name_overlap(&a, &b);
        let conflicts = field_conflicts(&a, &b);
        let relation = classify_pair(0.95, overlap, &conflicts);
        assert_eq!(relation, Some(Relation::Duplicate));
    }

    #[test]
    fn yaml_only_contracts_with_type_disagreement_classify_as_conflict() {
        let a = fields_from_yaml_only(YAML_A);
        let b = fields_from_yaml_only(YAML_B_TYPE_MISMATCH);
        let overlap = field_name_overlap(&a, &b);
        let conflicts = field_conflicts(&a, &b);
        assert!(conflicts.iter().any(|c| c.contains("amount")));
        let relation = classify_pair(0.95, overlap, &conflicts);
        assert_eq!(relation, Some(Relation::Conflict));
    }
}
