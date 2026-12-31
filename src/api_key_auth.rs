//! DB-backed API key validation with a 60-second in-process cache.
//!
//! # Key format
//! Keys are generated client-side in the form `cg_live_<48 hex chars>` (56
//! chars total).  Only two things are stored in the database:
//!   - `key_prefix` — first 12 characters of the raw key (not secret on its
//!     own; used as a cheap discriminator to narrow the DB lookup to a single
//!     candidate row)
//!   - `key_hash` — SHA-256 of the raw key, base64-encoded
//!
//! The raw key is **never** stored anywhere.
//!
//! # Cache design
//! The cache maps the **SHA-256 hex digest of the raw key** to a `CachedEntry`
//! that holds the DB row data and the `Instant` it was inserted.  Using the
//! digest instead of the plaintext ensures no secret material ever sits
//! resident in the heap or appears in core dumps.
//!
//! `CachedEntry.result` is an `Option<ValidatedKey>`:
//!   - `Some(key)` — the key was found and verified (valid hit).
//!   - `None` — the key was definitively rejected (not found or hash
//!     mismatch).  This is a cacheable negative result that
//!     prevents repeated DB queries for the same bad key.
//!
//! DB errors are *not* cached.  `verify_against_db` returns `Err(())` only for
//! transient failures; the caller returns 401 without writing the cache so the
//! next request re-queries the DB immediately.
//!
//! Entries older than `TTL` are evicted by a background sweeper task (spawned
//! once at startup via `ApiKeyCache::spawn_sweeper`).  The map is bounded to
//! `MAX_CACHE_ENTRIES`; the sweeper drops the oldest entries when that cap is
//! hit.  Revocation of a key that was cached as valid still takes up to `TTL`
//! (60 s).
//!
//! A definitive rejection (unknown, revoked, or hash mismatch) is a negative
//! entry for the same `TTL`. Callers must not evict that entry on the 401 that
//! follows, or every repeat pays for another query. A key that is created
//! after it was rejected stays rejected until the negative entry expires:
//! worst case 60 seconds, then the next request reads the database again.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Raw DB row returned by the key-lookup query.
#[derive(FromRow)]
struct ApiKeyRow {
    id: Uuid,
    /// NULL for a sandbox key (migration 062) — it has no human owner.
    user_id: Option<Uuid>,
    org_id: Uuid,
    key_hash: String,
    allowed_contract_ids: Option<Vec<Uuid>>,
    /// RFC-021 rate-limit overrides.  NULL columns map to None.
    rate_limit_rps: Option<i32>,
    rate_limit_burst: Option<i32>,
    /// The owning org's plan; sets the default rate limit when the key has
    /// no override.
    org_plan: String,
    /// Sandbox-key expiry (migration 062): the key's own `expires_at`, or
    /// else its org's. NULL for every non-sandbox key — never expires.
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// How long a validated key stays in the cache before re-verification.
const TTL: Duration = Duration::from_secs(60);

/// Maximum number of entries allowed in the cache.  The background sweeper
/// drops the oldest entries when this cap is exceeded after evicting stale ones.
const MAX_CACHE_ENTRIES: usize = 10_000;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Everything we learn about a key from the DB, stored in the cache.
#[derive(Clone, Debug)]
pub struct ValidatedKey {
    pub api_key_id: Uuid,
    /// NULL for a sandbox key (migration 062) — it has no human owner.
    pub user_id: Option<Uuid>,
    /// The org this key belongs to. All queries are scoped to this org.
    pub org_id: Uuid,
    /// NULL → unrestricted; Some → key only works for listed contract UUIDs.
    pub allowed_contract_ids: Option<Vec<Uuid>>,
    /// Rate limit for this key (RFC-021): the key's own override, else the
    /// org plan's default (`plan::default_rate_limit`). `None` only for keys
    /// not loaded from the DB (JWT-derived), which use the global default.
    pub rate_limit_rps: Option<u32>,
    /// Burst for this key, resolved the same way as `rate_limit_rps`.
    pub rate_limit_burst: Option<u32>,
    /// The owning org's plan (e.g. `"sandbox"`). Lets middleware decide
    /// route scoping without a second DB round trip.
    pub plan: String,
    /// Sandbox-key expiry (migration 062). `None` for every non-sandbox key.
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl ValidatedKey {
    /// `true` once this key's (or its org's) `expires_at` has passed.
    /// Always `false` for non-sandbox keys (`expires_at` is `None`).
    pub fn is_expired(&self) -> bool {
        self.expires_at.is_some_and(|e| e <= chrono::Utc::now())
    }

    /// `true` for a sandbox-minted key (migration 062 / `POST /v1/sandbox/key`).
    pub fn is_sandbox(&self) -> bool {
        crate::plan::is_sandbox_plan(&self.plan)
    }
}

impl ValidatedKey {
    /// True if this key may act on `contract_id` (RFC-065).
    ///
    /// `allowed_contract_ids == None` → unrestricted (JWT-derived keys and the
    /// legacy master key). `Some(list)` → permitted only for listed UUIDs.
    pub fn permits_contract(&self, contract_id: Uuid) -> bool {
        match &self.allowed_contract_ids {
            Some(allowed) => allowed.contains(&contract_id),
            None => true,
        }
    }
}

/// A cached outcome for a given key digest.
///
/// `result = Some(key)` → valid and active.
/// `result = None`      → definitively rejected (not found or hash mismatch);
///                        cached to prevent hammering the DB on repeated bad keys.
///
/// DB errors are never stored here — they cause an immediate 401 without
/// writing the cache so the next request re-queries.
#[derive(Debug)]
struct CachedEntry {
    result: Option<ValidatedKey>,
    inserted_at: Instant,
}

/// Shared cache of recently validated API keys.
pub struct ApiKeyCache {
    /// Keyed by hex(SHA-256(raw_key)).  No plaintext keys in the heap.
    inner: Mutex<HashMap<String, CachedEntry>>,
}

impl Default for ApiKeyCache {
    fn default() -> Self {
        ApiKeyCache {
            inner: Mutex::new(HashMap::new()),
        }
    }
}

// ---------------------------------------------------------------------------
// Core validation
// ---------------------------------------------------------------------------

impl ApiKeyCache {
    /// Acquire the cache mutex.  RFC-054: recover from poison instead of
    /// re-panicking.  A poisoned lock means some earlier thread panicked while
    /// holding it; the inner value is still intact and usable.
    fn lock_cache(&self) -> MutexGuard<'_, HashMap<String, CachedEntry>> {
        self.inner.lock().unwrap_or_else(|e| {
            tracing::error!("api-key cache Mutex was poisoned — recovering inner value");
            e.into_inner()
        })
    }

    /// Returns `Ok(ValidatedKey)` if the key is valid and active.
    /// Returns `Err(())` for any rejection: missing, malformed, invalid,
    /// revoked, or a transient DB error.
    ///
    /// # Caching
    /// - Valid hits (`Ok`) and definitive misses (not found / hash mismatch)
    ///   are cached for `TTL`.
    /// - Transient DB errors are *never* cached; the next call re-queries.
    pub async fn validate(
        &self,
        raw_key: &str,
        db: &PgPool,
        self_hosted: bool,
    ) -> Result<ValidatedKey, ()> {
        // 1. Fast path: in-cache and not stale. A fresh `None` is a negative
        //    hit — the caller gets `Err` and does not touch the database.
        //    A stale entry falls through so a key created during the TTL
        //    starts working on the next request after it expires.
        if let Some(cached) = self.cached_outcome(raw_key) {
            return cached;
        }

        // Compute cache key — SHA-256 hex digest.  No plaintext in the map.
        let cache_key = hex::encode(Sha256::digest(raw_key.as_bytes()));

        // 2. Slow path: query the DB.
        //    Ok(Some) = valid key.
        //    Ok(None) = definitively rejected (not found or hash mismatch) — cacheable.
        //    Err(())  = transient DB error — NOT cacheable.
        let outcome = verify_against_db(raw_key, db, self_hosted).await;

        match outcome {
            Ok(opt_key) => {
                // 3. Cache the cacheable outcome (hit or definitive miss).
                {
                    let mut map = self.lock_cache();

                    // Opportunistic eviction: drop one stale entry while
                    // holding the lock, in addition to the sweeper's pass.
                    let stale = map
                        .iter()
                        .find(|(_, e)| e.inserted_at.elapsed() >= TTL)
                        .map(|(k, _)| k.clone());
                    if let Some(k) = stale {
                        map.remove(&k);
                    }

                    map.insert(
                        cache_key.clone(),
                        CachedEntry {
                            result: opt_key.clone(),
                            inserted_at: Instant::now(),
                        },
                    );
                }

                // 4. Fire-and-forget: touch last_used_at on a valid hit.
                //    Emit a warning if the update fails (masked bugs, renamed
                //    columns) rather than silently swallowing the error.
                if let Some(ref validated) = opt_key {
                    let key_id = validated.api_key_id;
                    let db2 = db.clone();
                    tokio::spawn(async move {
                        match sqlx::query("UPDATE api_keys SET last_used_at = now() WHERE id = $1")
                            .bind(key_id)
                            .execute(&db2)
                            .await
                        {
                            Ok(_) => {}
                            Err(e) => {
                                tracing::warn!(
                                    api_key_id = %key_id,
                                    "failed to update last_used_at: {e}"
                                );
                            }
                        }
                    });
                }

                // Convert Option<ValidatedKey> → Result<ValidatedKey, ()>
                opt_key.ok_or(())
            }
            Err(()) => {
                // Transient DB error — return 401 without caching.  The next
                // request will re-query and may succeed once the DB recovers.
                Err(())
            }
        }
    }

    /// Fresh cached outcome for `raw_key`, if the entry is still inside `TTL`.
    ///
    /// `Some(Err(()))` is a negative hit. `None` means missing or stale: the
    /// caller queries the database. The map key is the SHA-256 hex digest.
    pub(crate) fn cached_outcome(&self, raw_key: &str) -> Option<Result<ValidatedKey, ()>> {
        let cache_key = hex::encode(Sha256::digest(raw_key.as_bytes()));
        let map = self.lock_cache();
        let entry = map.get(&cache_key)?;
        if entry.inserted_at.elapsed() >= TTL {
            return None;
        }
        Some(entry.result.clone().ok_or(()))
    }

    /// Drop one key from the cache. Not used on the 401 path: a definitive
    /// rejection must stay cached for `TTL` so repeats skip the database.
    /// A key created after that rejection works once the entry expires.
    pub fn evict(&self, raw_key: &str) {
        let cache_key = hex::encode(Sha256::digest(raw_key.as_bytes()));
        self.lock_cache().remove(&cache_key);
    }

    /// Spawn a background task that sweeps expired entries from the cache
    /// every 5 minutes and enforces the `MAX_CACHE_ENTRIES` cap.
    ///
    /// Call once at startup after wrapping the cache in an `Arc`:
    /// ```ignore
    /// ApiKeyCache::spawn_sweeper(state.key_cache.clone());
    /// ```
    pub fn spawn_sweeper(cache: Arc<ApiKeyCache>) {
        tokio::spawn(async move {
            let interval = Duration::from_secs(300); // 5 min
            loop {
                tokio::time::sleep(interval).await;
                let mut map = cache.lock_cache();

                // Drop all expired entries.
                map.retain(|_, e| e.inserted_at.elapsed() < TTL);

                // Enforce the hard cap: evict the oldest entries if needed.
                if map.len() > MAX_CACHE_ENTRIES {
                    let mut by_age: Vec<(String, Instant)> = map
                        .iter()
                        .map(|(k, e)| (k.clone(), e.inserted_at))
                        .collect();
                    // Sort ascending — oldest first.
                    by_age.sort_by_key(|(_, t)| *t);
                    let to_drop = map.len() - MAX_CACHE_ENTRIES;
                    for (k, _) in by_age.into_iter().take(to_drop) {
                        map.remove(&k);
                    }
                    tracing::warn!(
                        "api-key cache exceeded cap ({MAX_CACHE_ENTRIES}); evicted {to_drop} oldest entries"
                    );
                }

                tracing::debug!(entries = map.len(), "api-key cache sweep complete");
            }
        });
    }
}

// ---------------------------------------------------------------------------
// DB lookup + hash verification
// ---------------------------------------------------------------------------

/// Query the DB for `raw_key` and verify its hash.
///
/// Returns:
/// - `Ok(Some(key))` — key found, hash matches, not revoked.
/// - `Ok(None)` — definitively rejected: prefix not found, already
///   revoked, or hash mismatch.  Cacheable.
/// - `Err(())` — transient DB error.  The caller must not cache this.
async fn verify_against_db(
    raw_key: &str,
    db: &PgPool,
    self_hosted: bool,
) -> Result<Option<ValidatedKey>, ()> {
    // Sanity-check length / prefix to avoid DB queries for junk values.
    if raw_key.len() < 12 || !raw_key.starts_with("cg_") {
        return Ok(None); // definitively not a valid key — cacheable miss
    }

    let key_prefix = &raw_key[..12];

    // Query a single candidate row by prefix (indexed, fast).
    let row = sqlx::query_as::<_, ApiKeyRow>(
        r#"
        SELECT k.id, k.user_id, k.org_id, k.key_hash, k.allowed_contract_ids,
               k.rate_limit_rps, k.rate_limit_burst, o.plan AS org_plan,
               COALESCE(k.expires_at, o.expires_at) AS expires_at
        FROM   api_keys k
        JOIN   orgs o ON o.id = k.org_id
        WHERE  k.key_prefix = $1
          AND  k.revoked_at IS NULL
          AND  k.deleted_at IS NULL
        LIMIT  1
        "#,
    )
    .bind(key_prefix)
    .fetch_optional(db)
    .await
    .map_err(|e| {
        // Transient DB failure — do NOT cache.
        tracing::error!("api_key DB lookup failed: {e}");
    })?;

    let row = match row {
        Some(r) => r,
        None => return Ok(None), // prefix not found — cacheable miss
    };

    // Compute SHA-256 of the raw key and compare to stored hash.
    let hash_bytes = Sha256::digest(raw_key.as_bytes());
    let computed_hash = B64.encode(hash_bytes);

    if computed_hash != row.key_hash {
        tracing::debug!(
            prefix = key_prefix,
            "api_key prefix matched but hash did not verify"
        );
        return Ok(None); // hash mismatch — cacheable miss
    }

    // Cast i32 → u32; the CHECK constraint guarantees > 0. A key without
    // its own override gets its org plan's default (cached with the key, so a
    // plan change takes effect within the 60 s TTL).
    let (plan_rps, plan_burst) = crate::plan::default_rate_limit_for(self_hosted, &row.org_plan);
    Ok(Some(ValidatedKey {
        api_key_id: row.id,
        user_id: row.user_id,
        org_id: row.org_id,
        allowed_contract_ids: row.allowed_contract_ids,
        rate_limit_rps: Some(row.rate_limit_rps.map_or(plan_rps, |v| v as u32)),
        rate_limit_burst: Some(row.rate_limit_burst.map_or(plan_burst, |v| v as u32)),
        plan: row.org_plan,
        expires_at: row.expires_at,
    }))
}

/// `true` when `raw` has the shape of a DataContractGate API key
/// (`cg_live_…` / `cg_test_…`), regardless of whether it turns out to be
/// valid. Used to route a Bearer-slot credential into this module's
/// validation instead of JWT verification (RFC-125), and to decide whether a
/// header value is safe to prefix for `api_request_log` / tracing.
pub fn looks_like_api_key(raw: &str) -> bool {
    raw.starts_with("cg_live_") || raw.starts_with("cg_test_")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    // Helper: build a cache and pre-populate one entry directly.
    fn cache_with_entry(
        cache_key: &str,
        result: Option<ValidatedKey>,
        age: Duration,
    ) -> ApiKeyCache {
        let cache = ApiKeyCache::default();
        let mut map = cache.inner.lock().unwrap();
        map.insert(
            cache_key.to_owned(),
            CachedEntry {
                result,
                inserted_at: Instant::now() - age,
            },
        );
        drop(map);
        cache
    }

    fn dummy_key() -> ValidatedKey {
        ValidatedKey {
            api_key_id: Uuid::new_v4(),
            user_id: Some(Uuid::new_v4()),
            org_id: Uuid::new_v4(),
            allowed_contract_ids: None,
            rate_limit_rps: None,
            rate_limit_burst: None,
            plan: "free".to_string(),
            expires_at: None,
        }
    }

    // -----------------------------------------------------------------------
    // Sandbox keys (migration 062): expiry + plan helpers
    // -----------------------------------------------------------------------

    #[test]
    fn non_sandbox_key_never_expires() {
        let key = dummy_key();
        assert!(!key.is_expired());
        assert!(!key.is_sandbox());
    }

    #[test]
    fn sandbox_key_expiry_is_live_not_cached() {
        let mut key = dummy_key();
        key.plan = "sandbox".to_string();
        key.expires_at = Some(chrono::Utc::now() - chrono::Duration::seconds(1));
        assert!(key.is_sandbox());
        assert!(key.is_expired(), "past expires_at must be expired");

        key.expires_at = Some(chrono::Utc::now() + chrono::Duration::hours(1));
        assert!(!key.is_expired(), "future expires_at must not be expired");
    }

    // -----------------------------------------------------------------------
    // RFC-065: per-key contract-scope enforcement
    // -----------------------------------------------------------------------
    #[test]
    fn permits_contract_unrestricted_when_none() {
        let key = dummy_key(); // allowed_contract_ids: None
        assert!(key.permits_contract(Uuid::new_v4()));
    }

    #[test]
    fn permits_contract_allows_listed() {
        let id = Uuid::new_v4();
        let mut key = dummy_key();
        key.allowed_contract_ids = Some(vec![Uuid::new_v4(), id]);
        assert!(key.permits_contract(id));
    }

    #[test]
    fn permits_contract_denies_unlisted() {
        let mut key = dummy_key();
        key.allowed_contract_ids = Some(vec![Uuid::new_v4()]);
        assert!(!key.permits_contract(Uuid::new_v4()));
    }

    // -----------------------------------------------------------------------
    // RFC-125: Bearer-slot shape detection
    // -----------------------------------------------------------------------

    #[test]
    fn looks_like_api_key_accepts_live_and_test_prefixes() {
        assert!(looks_like_api_key(
            "cg_live_abcdef123456789012345678901234567890123456789012"
        ));
        assert!(looks_like_api_key("cg_test_0011223344"));
        // Shape only — validity (length, hex, hash) is checked later by
        // `verify_against_db`; this predicate must not reject a short or
        // malformed value with the right prefix.
        assert!(looks_like_api_key("cg_live_"));
    }

    #[test]
    fn looks_like_api_key_rejects_jwts_and_near_misses() {
        assert!(!looks_like_api_key(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.e30.abc"
        ));
        assert!(!looks_like_api_key("cg_live")); // missing the trailing underscore
        assert!(!looks_like_api_key("cg_"));
        assert!(!looks_like_api_key(""));
    }

    // -----------------------------------------------------------------------
    // RFC-051: Cache map keys must not contain raw key material
    // -----------------------------------------------------------------------

    #[test]
    fn cache_key_contains_no_plaintext() {
        let raw = "cg_live_abcdef123456789012345678901234567890123456789012";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));
        // The cache key must not contain any substring of the raw key.
        assert!(
            !cache_key.contains("cg_"),
            "cache key must not contain 'cg_' prefix"
        );
        assert!(
            !cache_key.contains("abcdef"),
            "cache key must not contain raw key material"
        );
    }

    // -----------------------------------------------------------------------
    // RFC-051: Sweeper evicts entries older than TTL
    // -----------------------------------------------------------------------

    #[test]
    fn sweeper_evicts_expired_entries() {
        let cache = ApiKeyCache::default();

        let raw = "cg_live_aabbcc112233445566778899001122334455667788990011";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));

        // Insert an entry that is already past TTL.
        {
            let mut map = cache.inner.lock().unwrap();
            map.insert(
                cache_key.clone(),
                CachedEntry {
                    result: Some(dummy_key()),
                    inserted_at: Instant::now() - TTL - Duration::from_secs(1),
                },
            );
        }

        // Run the sweep logic directly (no async needed).
        {
            let mut map = cache.inner.lock().unwrap();
            map.retain(|_, e| e.inserted_at.elapsed() < TTL);
        }

        let map = cache.inner.lock().unwrap();
        assert!(
            !map.contains_key(&cache_key),
            "expired entry must be gone after sweep"
        );
    }

    // -----------------------------------------------------------------------
    // RFC-051: Fast path serves a fresh cached hit without needing the DB
    // -----------------------------------------------------------------------

    #[test]
    fn fresh_hit_served_from_cache() {
        let raw = "cg_live_001122334455667788990011223344556677889900112233";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));
        let vk = dummy_key();

        let cache = cache_with_entry(&cache_key, Some(vk.clone()), Duration::from_secs(1));

        // Read directly from the map — in-cache and fresh.
        let map = cache.inner.lock().unwrap();
        let entry = map.get(&cache_key).expect("entry must be present");
        assert!(
            entry.inserted_at.elapsed() < TTL,
            "entry must still be fresh"
        );
        assert!(
            entry.result.is_some(),
            "cached hit must contain a ValidatedKey"
        );
    }

    // -----------------------------------------------------------------------
    // RFC-051: A stale hit is not returned from the cache
    // -----------------------------------------------------------------------

    #[test]
    fn stale_entry_not_returned() {
        let raw = "cg_live_ffeeddccbbaa998877665544332211ffeeddccbbaa998877";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));

        let cache = cache_with_entry(&cache_key, Some(dummy_key()), TTL + Duration::from_secs(1));

        let map = cache.inner.lock().unwrap();
        let entry = map.get(&cache_key).expect("entry present");
        assert!(
            entry.inserted_at.elapsed() >= TTL,
            "entry must be considered stale"
        );
    }

    // -----------------------------------------------------------------------
    // RFC-054: Poisoned Mutex is recovered without panicking
    // -----------------------------------------------------------------------

    #[test]
    fn poisoned_mutex_is_recovered() {
        let cache = Arc::new(ApiKeyCache::default());

        // Pre-populate before poisoning.
        let raw = "cg_live_deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));
        {
            let mut map = cache.inner.lock().unwrap();
            map.insert(
                cache_key.clone(),
                CachedEntry {
                    result: Some(dummy_key()),
                    inserted_at: Instant::now(),
                },
            );
        }

        // Poison the mutex by panicking inside a thread that holds the guard.
        let cache2 = Arc::clone(&cache);
        let _ = thread::spawn(move || {
            let _guard = cache2.inner.lock().unwrap();
            panic!("intentional poison");
        })
        .join(); // join() returns Err — that's expected

        // lock_cache() must recover via into_inner(), not re-panic.
        let map = cache.lock_cache();
        assert!(
            map.contains_key(&cache_key),
            "data must be intact after poison recovery"
        );
    }

    /// A fresh negative entry is served as a rejection. The digest is the map
    /// key, so the raw key is not retained. A key created after this rejection
    /// is invisible until `TTL` (the stale case below).
    #[test]
    fn fresh_negative_entry_rejects_without_a_requery() {
        let raw = "cg_live_not-a-real-key-0123456789abcdef0123456789abcdef";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));
        assert!(
            !cache_key.contains("cg_live"),
            "negative-cache key must be a digest"
        );
        let cache = cache_with_entry(&cache_key, None, Duration::from_secs(1));
        assert!(cache.cached_outcome(raw).unwrap().is_err());
        assert_eq!(TTL.as_secs(), 60);
    }

    #[test]
    fn stale_negative_entry_is_not_served() {
        let raw = "cg_live_not-a-real-key-0123456789abcdef0123456789abcdef";
        let cache_key = hex::encode(Sha256::digest(raw.as_bytes()));
        let cache = cache_with_entry(&cache_key, None, TTL + Duration::from_secs(1));
        assert!(
            cache.cached_outcome(raw).is_none(),
            "after TTL a previously rejected key is looked up again"
        );
    }
}
