//! RFC-083 — canonical plan → monthly event limit mapping.
//!
//! Backend is the single source of truth for tier limits; the `/usage` response
//! returns the limit so the dashboard never hardcodes it.

/// Monthly event limit for a plan. `None` means unlimited (Enterprise).
/// Unknown plan strings fall back to the DataContractGate Free limit.
///
/// One plan ladder for both products (decided 2026-10-12): `free` /
/// `aisg_free` is Free, `starter` / `aisg_starter` is Starter ($39/mo),
/// `growth` / `aisg_pro` is Pro ($199/mo). The `aisg_*` values (migration 036)
/// only record which product the account came from; limits are identical.
/// One LLM output validated is one event.
pub fn monthly_event_limit(plan: &str) -> Option<i64> {
    if is_starter_plan(plan) {
        return Some(STARTER_MONTHLY_EVENT_LIMIT);
    }
    match plan {
        "free" | "aisg_free" => Some(100_000),
        // `impact` is Pro plus downstream impact analysis, so it shares the
        // Pro event cap.
        "growth" | "aisg_pro" | IMPACT_PLAN => Some(25_000_000),
        "enterprise" => None,
        _ => Some(100_000),
    }
}

/// Default per-key rate limit `(requests/sec, burst)` when the key has no
/// override of its own (RFC-021 `api_keys.rate_limit_rps/burst`). Free keys
/// get a tighter bucket so a runaway loop can't hammer the gateway; 100k a
/// month averages well under 1 request/sec.
///
/// RFC-098: burst is 2× rps (was 10×). The 10× factor let a Free key spike
/// momentarily at 100 r/s, 10× the documented 10 r/s, and failed the 2026-10-12
/// E2E rate-limit test. 2× keeps room for a 20-event SDK batch without denials.
pub fn default_rate_limit(plan: &str) -> (u32, u32) {
    if is_paid(plan) {
        (100, 200)
    } else {
        (10, 20)
    }
}

/// Monthly cap used for metering, `/usage`, and `/v1/me`.
///
/// `self_hosted` is [`SELF_HOSTED_ENV`]. Hosted (`false`) uses
/// [`monthly_event_limit`]. Self-host is unlimited, the Enterprise cap.
pub fn monthly_event_limit_for(self_hosted: bool, plan: &str) -> Option<i64> {
    if self_hosted {
        None
    } else {
        monthly_event_limit(plan)
    }
}

/// Default per-key rate limit. Self-host uses the paid bucket. A key's own
/// `rate_limit_rps` / `rate_limit_burst` still wins over this default.
pub fn default_rate_limit_for(self_hosted: bool, plan: &str) -> (u32, u32) {
    if self_hosted {
        default_rate_limit("enterprise")
    } else {
        default_rate_limit(plan)
    }
}

/// Plans for which [`is_paid`] is true. Payload-storage upgrade copy is built
/// from this list so it cannot name a different set than the gate.
///
/// `starter` / `aisg_starter` is Starter, `growth` is DataContractGate Pro,
/// `impact` is Pro + Impact, `aisg_pro` is AISchemaGate Pro, and `enterprise`
/// is shared. `free` and `aisg_free` are absent on purpose. Impact analysis
/// itself is a separate check.
pub const PAID_PLANS: &[&str] = &[
    "starter",
    "aisg_starter",
    "growth",
    "impact",
    "aisg_pro",
    "enterprise",
];

/// Stored `orgs.plan` values for Starter. `aisg_starter` preserves the
/// AISchemaGate product line on cancel (same pattern as `aisg_pro`).
pub const STARTER_PLAN: &str = "starter";
pub const AISG_STARTER_PLAN: &str = "aisg_starter";

/// Hosted Starter monthly validation cap.
pub const STARTER_MONTHLY_EVENT_LIMIT: i64 = 2_500_000;

/// Hosted Starter cap on non-deleted contracts per org.
pub const STARTER_CONTRACT_LIMIT: i64 = 25;

/// `true` for Starter stored names, matching case-insensitively.
pub fn is_starter_plan(plan: &str) -> bool {
    plan.eq_ignore_ascii_case(STARTER_PLAN) || plan.eq_ignore_ascii_case(AISG_STARTER_PLAN)
}

/// Whether a plan is a paid plan. Paid plans unlock payload storage (RFC-086)
/// and the org settings that depend on it.
pub fn is_paid(plan: &str) -> bool {
    PAID_PLANS.contains(&plan) || is_starter_plan(plan)
}

/// Hosted Free cap on non-deleted contracts per org.
pub const FREE_CONTRACT_LIMIT: i64 = 3;

// ---------------------------------------------------------------------------
// Sandbox plan (POST /v1/sandbox/key) — src/sandbox.rs
// ---------------------------------------------------------------------------

/// Stored `orgs.plan` value for an ephemeral, unauthenticated-mint sandbox key.
pub const SANDBOX_PLAN: &str = "sandbox";

/// A sandbox org/key's lifetime from mint.
pub const SANDBOX_KEY_TTL_HOURS: i64 = 48;

/// Per-key token-bucket override set on every minted sandbox key (RFC-021
/// `api_keys.rate_limit_rps` / `rate_limit_burst` columns).
pub const SANDBOX_RATE_LIMIT_RPS: u32 = 2;
pub const SANDBOX_RATE_LIMIT_BURST: u32 = 5;

/// Per-IP mint cap, rolling 24h window. Enforced against `sandbox_key_mints`
/// (migration 062).
pub const SANDBOX_MAX_MINTS_PER_IP_PER_DAY: i64 = 3;

/// Events a sandbox org may validate per UTC calendar day. Checked separately
/// from [`monthly_event_limit`] (see `metering::enforce_plan_limit`) because
/// the key's whole life is 48h — "per day" is the binding constraint, not
/// "per month".
pub const SANDBOX_DAILY_EVENT_LIMIT: i64 = 500;

/// Sandbox contracts per org: same cap as Free. Not a separate constant —
/// `free_resource_limit` below falls back to [`FREE_CONTRACT_LIMIT`] for any
/// plan string that isn't paid, Starter, or an Impact-analysis plan, which
/// `sandbox` matches; `sandbox_plan_fallback_matches_free_caps` (bottom of
/// this file) pins that behavior down.
pub fn is_sandbox_plan(plan: &str) -> bool {
    plan.eq_ignore_ascii_case(SANDBOX_PLAN)
}

/// Hosted Free cap on versions stored for one contract.
pub const FREE_VERSION_LIMIT: i64 = 3;

/// Pricing page linked from the Free contract and version cap.
pub const PLAN_LIMIT_UPGRADE_URL: &str = "https://app.datacontractgate.com/pricing";

/// Stored `orgs.plan` value for Pro + Impact.
/// Allowed by migration 054. The public pricing page does not list it.
/// It is a superset of Pro: [`PAID_PLANS`] includes it, and it also gets
/// downstream impact analysis.
pub const IMPACT_PLAN: &str = "impact";

/// User-facing name for [`IMPACT_PLAN`].
pub const IMPACT_PLAN_NAME: &str = "Pro + Impact";

/// Plans that may register lineage and read downstream impact.
///
/// Edit this slice to move the feature. [`IMPACT_PLAN`] includes it on top
/// of Pro. Enterprise includes it. Pro (`growth`, `aisg_pro`) does not.
/// Self-host is allowed for every stored plan via [`impact_analysis_allowed`].
pub const IMPACT_ANALYSIS_PLANS: &[&str] = &["impact", "enterprise"];

/// Lineage assets one Pro + Impact org may store. Enterprise and self-host
/// are uncapped (`None` from [`impact_asset_limit`]).
pub const IMPACT_ASSET_LIMIT: i64 = 2_000;

/// Lineage edges one Impact-tier org may store.
pub const IMPACT_EDGE_LIMIT: i64 = 20_000;

/// Downstream hops, including the first hop off the contract. Matches the
/// depth the lineage walk was designed around.
pub const IMPACT_MAX_HOPS: i32 = 8;

/// Optional narrator. Unset means explanations stay the deterministic
/// templates. No secret is required for the feature to run.
pub const IMPACT_LLM_URL_ENV: &str = "CONTRACTGATE_IMPACT_LLM_URL";

/// `true` when this org may use downstream impact analysis.
pub fn impact_analysis_allowed(self_hosted: bool, plan: &str) -> bool {
    self_hosted || IMPACT_ANALYSIS_PLANS.contains(&plan)
}

/// Asset cap. `None` means uncapped.
pub fn impact_asset_limit(self_hosted: bool, plan: &str) -> Option<i64> {
    if self_hosted || plan == "enterprise" {
        None
    } else {
        Some(IMPACT_ASSET_LIMIT)
    }
}

/// Edge cap. `None` means uncapped.
pub fn impact_edge_limit(self_hosted: bool, plan: &str) -> Option<i64> {
    if self_hosted || plan == "enterprise" {
        None
    } else {
        Some(IMPACT_EDGE_LIMIT)
    }
}

/// 402 body for a plan that does not include impact analysis.
/// The sentence does not name downstream assets.
pub fn impact_upgrade_message() -> String {
    format!(
        "Downstream impact analysis is included with {IMPACT_PLAN_NAME} and Enterprise. Upgrade at {PLAN_LIMIT_UPGRADE_URL}"
    )
}

/// 402 when the caller's plan does not include impact analysis.
/// `growth` is denied. [`IMPACT_PLAN`] and `enterprise` are allowed.
/// Self-host is allowed for every stored plan.
pub fn require_impact_analysis(
    self_hosted: bool,
    plan: &str,
) -> Result<(), crate::error::AppError> {
    if impact_analysis_allowed(self_hosted, plan) {
        Ok(())
    } else {
        Err(crate::error::AppError::PlanResourceLimit {
            resource: "impact_analysis",
            limit: 0,
            current: 0,
            message: impact_upgrade_message(),
        })
    }
}

/// Hosted plans that may call semantic contract search (RFC-122 phases 1-4).
pub fn contract_search_allowed(self_hosted: bool, plan: &str) -> bool {
    self_hosted || is_paid(plan)
}

/// 402 body when the caller's plan does not include contract search.
pub fn contract_search_upgrade_message() -> String {
    format!(
        "Semantic contract search is included with Pro plans and Enterprise. Upgrade at {PLAN_LIMIT_UPGRADE_URL}"
    )
}

/// Gate for `/contracts/search/*`. Paid hosted plans and self-host are allowed.
pub fn require_contract_search(
    self_hosted: bool,
    plan: &str,
) -> Result<(), crate::error::AppError> {
    if contract_search_allowed(self_hosted, plan) {
        Ok(())
    } else {
        Err(crate::error::AppError::PlanResourceLimit {
            resource: "contract_search",
            limit: 0,
            current: 0,
            message: contract_search_upgrade_message(),
        })
    }
}

/// 402 body when a Pro + Impact import exceeds an asset or edge cap.
pub fn impact_quota_message(what: &str, limit: i64) -> String {
    format!("{IMPACT_PLAN_NAME} allows {limit} {what}. This import is over that cap.")
}

/// Which Free cap a create hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanLimitResource {
    Contracts,
    Versions,
}

impl PlanLimitResource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Contracts => "contracts",
            Self::Versions => "versions",
        }
    }

    pub fn limit(self) -> i64 {
        match self {
            Self::Contracts => FREE_CONTRACT_LIMIT,
            Self::Versions => FREE_VERSION_LIMIT,
        }
    }
}

/// Cap for a new contract or version. `None` means the create is not capped.
///
/// Hosted `free` and `aisg_free`, and any unknown plan string, use the Free
/// cap (same fallback as [`monthly_event_limit`]). Paid plans are uncapped.
/// `self_hosted` is uncapped for every stored plan. `plan == None` (no org
/// row, or no org on the request) is uncapped.
pub fn free_resource_limit(
    self_hosted: bool,
    plan: Option<&str>,
    resource: PlanLimitResource,
) -> Option<i64> {
    if self_hosted {
        return None;
    }
    let plan = plan?;
    if is_starter_plan(plan) {
        return match resource {
            PlanLimitResource::Contracts => Some(STARTER_CONTRACT_LIMIT),
            // Versions follow Pro: uncapped (fair use).
            PlanLimitResource::Versions => None,
        };
    }
    // Paid plans, and any plan in IMPACT_ANALYSIS_PLANS (the Impact tier),
    // are not on the Free contract/version cap.
    if is_paid(plan) || IMPACT_ANALYSIS_PLANS.contains(&plan) {
        return None;
    }
    Some(resource.limit())
}

/// Upgrade sentence for a contract/version cap. The URL is [`PLAN_LIMIT_UPGRADE_URL`].
/// Runtime 402s use [`plan_limit_message_for`] with the cap that blocked the
/// create. This wrapper is the Free default and is asserted in unit tests.
#[cfg_attr(not(test), allow(dead_code))]
pub fn plan_limit_message(resource: PlanLimitResource) -> String {
    plan_limit_message_for(resource, resource.limit())
}

/// Same as [`plan_limit_message`], using the cap that blocked the create.
pub fn plan_limit_message_for(resource: PlanLimitResource, limit: i64) -> String {
    match resource {
        PlanLimitResource::Contracts if limit == STARTER_CONTRACT_LIMIT => format!(
            "The Starter plan allows {STARTER_CONTRACT_LIMIT} contracts. Upgrade at {PLAN_LIMIT_UPGRADE_URL}"
        ),
        PlanLimitResource::Contracts => format!(
            "The Free plan allows {FREE_CONTRACT_LIMIT} contracts. Upgrade at {PLAN_LIMIT_UPGRADE_URL}"
        ),
        PlanLimitResource::Versions => format!(
            "The Free plan allows {FREE_VERSION_LIMIT} versions per contract. Upgrade at {PLAN_LIMIT_UPGRADE_URL}"
        ),
    }
}

/// Explicit opt-in that marks this process as a self-hosted deployment.
/// Hosted production and staging leave it unset. A missing Stripe key is not
/// this signal.
pub const SELF_HOSTED_ENV: &str = "CONTRACTGATE_SELF_HOSTED";

/// `true` only for `1`, `true`, or `TRUE`. Unset, blank, and every other
/// value stay hosted.
pub fn self_hosted_flag(raw: Option<&str>) -> bool {
    matches!(raw.map(str::trim), Some("1" | "true" | "TRUE"))
}

/// Paid for passed-event export, Connect Fivetran, and payload storage.
///
/// `self_hosted` is [`SELF_HOSTED_ENV`]. Hosted (`false`) uses [`is_paid`].
pub fn gate_paid(self_hosted: bool, plan: &str) -> bool {
    self_hosted || is_paid(plan)
}

/// Cursor retention for a passed-event export that [`gate_paid`] allowed.
///
/// Hosted uses the stored plan. Self-host uses the Enterprise window so a
/// free org is not capped at the Pro or Free retention.
pub fn gate_retention_days(self_hosted: bool, plan: &str) -> i32 {
    if self_hosted {
        log_retention_days("enterprise")
    } else {
        log_retention_days(plan)
    }
}

/// English list of [`PAID_PLANS`], e.g. `growth, aisg_pro, or enterprise`.
pub fn paid_plans_phrase() -> String {
    english_or(PAID_PLANS)
}

/// 400 body when a non-paid plan tries to turn payload storage on.
///
/// The plan names are [`PAID_PLANS`] (the same slice [`is_paid`] checks).
pub fn payload_storage_upgrade_message() -> String {
    format!(
        "event payload storage is a paid-plan feature; upgrade to {}",
        paid_plans_phrase()
    )
}

/// 403 body when a free plan calls `GET /v1/contracts/{id}/passed`.
///
/// The plan names are [`PAID_PLANS`] (the same slice [`is_paid`] checks).
pub fn passed_events_upgrade_message() -> String {
    format!(
        "passed-event export is a paid-plan feature; upgrade to {}",
        paid_plans_phrase()
    )
}

/// 403 body when a free plan calls `POST /v1/integrations/fivetran/connect`.
///
/// The plan names are [`PAID_PLANS`] (the same slice [`is_paid`] checks).
pub fn fivetran_connect_upgrade_message() -> String {
    format!(
        "Connect Fivetran is a paid-plan feature; upgrade to {}",
        paid_plans_phrase()
    )
}

/// Audit, quarantine, and passed-event cursor retention, in days.
///
/// Matches `log_retention_days` in migration 037, with `impact` added by
/// migration 054 and Starter by migration 061. `starter`, `aisg_starter`,
/// `growth`, `aisg_pro`, and `impact` are 90 days. `enterprise` is 365.
/// Every other plan, including `free` and `aisg_free`, is 7.
pub fn log_retention_days(plan: &str) -> i32 {
    if is_starter_plan(plan) {
        return 90;
    }
    match plan {
        "growth" | "aisg_pro" | IMPACT_PLAN => 90,
        "enterprise" => 365,
        _ => 7,
    }
}

/// Placeholder pending-quarantine cap for one organization.
///
/// DataContractGate and AISchemaGate share this count. Change the constant
/// to resize the cap. Paid plans and self-host have no cap.
pub const FREE_QUARANTINE_ORG_CAP: i64 = 50_000;

/// Placeholder pending-quarantine cap for one contract on Free.
pub const FREE_QUARANTINE_CONTRACT_CAP: i64 = 10_000;

/// `near` starts at this percent of a cap. `reached` is the cap itself.
/// Reviewed rows stop counting immediately, so quarantine resumes as soon
/// as pending drops below the cap.
pub const QUARANTINE_CAP_NEAR_PERCENT: i64 = 80;

/// How long stored bodies remain after a paid-to-free downgrade.
///
/// The hourly purge reads the same interval from migration 046. This
/// constant is the Rust side of that pair and is checked by the migration test.
#[cfg_attr(not(test), allow(dead_code))]
pub const DOWNGRADE_BODY_GRACE_DAYS: i64 = 30;

/// Placeholder ceiling for one bulk-replay job.
///
/// Reuses [`FREE_QUARANTINE_CONTRACT_CAP`] so the bound is not a separate
/// figure. Set `CONTRACTGATE_BULK_REPLAY_JOB_LIMIT` to a positive integer
/// to override it. A job still replays in batches of 1,000.
pub const BULK_REPLAY_JOB_LIMIT: i64 = FREE_QUARANTINE_CONTRACT_CAP;

/// Short in-process cache for pending counts. Not a customer-facing limit.
pub const QUARANTINE_COUNT_CACHE_SECS: u64 = 5;

pub const BULK_REPLAY_JOB_LIMIT_ENV: &str = "CONTRACTGATE_BULK_REPLAY_JOB_LIMIT";

/// Pending rows a plan may hold. `None` means no cap.
///
/// Unknown plan strings use the Free cap, the same fallback as
/// [`monthly_event_limit`].
pub fn quarantine_row_cap(plan: &str) -> Option<i64> {
    if is_paid(plan) {
        None
    } else {
        Some(FREE_QUARANTINE_ORG_CAP)
    }
}

pub fn per_contract_quarantine_cap(plan: &str) -> Option<i64> {
    if is_paid(plan) {
        None
    } else {
        Some(FREE_QUARANTINE_CONTRACT_CAP)
    }
}

pub fn quarantine_row_cap_for(self_hosted: bool, plan: &str) -> Option<i64> {
    if self_hosted {
        None
    } else {
        quarantine_row_cap(plan)
    }
}

pub fn per_contract_quarantine_cap_for(self_hosted: bool, plan: &str) -> Option<i64> {
    if self_hosted {
        None
    } else {
        per_contract_quarantine_cap(plan)
    }
}

pub fn bulk_replay_allowed(self_hosted: bool, plan: &str) -> bool {
    gate_paid(self_hosted, plan)
}

/// Positive override, or [`BULK_REPLAY_JOB_LIMIT`]. A bad value is ignored
/// and not logged.
pub fn bulk_replay_job_limit(raw: Option<&str>) -> i64 {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => value
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .unwrap_or(BULK_REPLAY_JOB_LIMIT),
        None => BULK_REPLAY_JOB_LIMIT,
    }
}

pub fn plan_required_message(feature: &str) -> &'static str {
    match feature {
        "bulk_replay" => {
            "Bulk replay is included with Pro. It runs in the background and uses the stored record body."
        }
        "quarantine_replay" => {
            "Replay is included with Pro. Quarantined records on Free keep the failure details without the record body."
        }
        _ => "This action is included with Pro.",
    }
}

/// 403 `plan_required` unless the org is paid or this process is self-hosted.
/// No org (local dev without tenancy) is allowed.
pub async fn require_plan_feature(
    state: &crate::AppState,
    org_id: Option<uuid::Uuid>,
    feature: &'static str,
) -> Result<(), crate::error::AppError> {
    if state.self_hosted || org_id.is_none() {
        return Ok(());
    }
    let org_id = org_id.expect("org checked");
    let plan = crate::storage::get_org_plan(&state.db, org_id)
        .await?
        .unwrap_or_else(|| "free".to_string());
    let allowed = if feature == "bulk_replay" {
        bulk_replay_allowed(false, &plan)
    } else {
        gate_paid(false, &plan)
    };
    if allowed {
        return Ok(());
    }
    Err(crate::error::AppError::PlanRequired {
        feature,
        current_plan: plan,
        message: plan_required_message(feature),
    })
}

fn english_or(items: &[&str]) -> String {
    match items.split_last() {
        None => String::new(),
        Some((only, [])) => (*only).to_string(),
        Some((last, [only])) => format!("{only} or {last}"),
        Some((last, rest)) => format!("{}, or {last}", rest.join(", ")),
    }
}

/// Whether an event body should be durably stored for this org/contract.
///
/// RFC-086: bodies are stored only on a paid plan (see [`is_paid`]) with
/// the org master switch on and the per-contract override on. Free/unknown
/// plans never store, regardless of the flags. Self-host/dev (no org row) is
/// handled by the caller before this is reached.
#[cfg(test)]
pub fn payloads_stored(plan: &str, org_switch: bool, contract_switch: bool) -> bool {
    payloads_stored_for(false, plan, org_switch, contract_switch)
}

/// Same rule as [`payloads_stored`]. `self_hosted` is [`SELF_HOSTED_ENV`].
pub fn payloads_stored_for(
    self_hosted: bool,
    plan: &str,
    org_switch: bool,
    contract_switch: bool,
) -> bool {
    gate_paid(self_hosted, plan) && org_switch && contract_switch
}

/// Effective `store_event_payloads` for contract list / GET responses.
///
/// This is the same decision ingest, egress, and the Kafka/Kinesis consumers
/// make in [`payloads_stored`]: a body is stored only on a paid plan
/// ([`is_paid`]) with the org master switch on and the per-contract override
/// on. `free`, `aisg_free`, and unknown plans report `false` even when both
/// columns are on. A paid plan whose org switch is still off (the column
/// default) also reports `false` — reporting the per-contract column alone
/// told the API the body would be stored while quarantine inserts redacted it.
///
/// The columns are not rewritten. `plan == None` is self-host / dev (no org
/// on the request). Ingest stores in that case regardless of the org switch,
/// so the per-contract column is reported as stored.
#[cfg(test)]
pub fn effective_store_event_payloads(plan: Option<&str>, org_switch: bool, stored: bool) -> bool {
    effective_store_event_payloads_for(false, plan, org_switch, stored)
}

/// Same report as [`effective_store_event_payloads`]. `self_hosted` is
/// [`SELF_HOSTED_ENV`].
pub fn effective_store_event_payloads_for(
    self_hosted: bool,
    plan: Option<&str>,
    org_switch: bool,
    stored: bool,
) -> bool {
    match plan {
        None => stored,
        Some(plan) => payloads_stored_for(self_hosted, plan, org_switch, stored),
    }
}

/// Message returned (403) when a below-Enterprise org tries to turn on
/// Kafka/Kinesis streaming ingress.
pub const STREAMING_REQUIRES_ENTERPRISE: &str =
    "Kafka/Kinesis streaming ingress requires the Enterprise plan (available on request). \
     Use POST /v1/ingest instead, or contact hello@datacontractgate.com.";

/// Whether a plan may enable Kafka/Kinesis streaming ingress. Enterprise only:
/// streaming is not part of any self-serve plan. Self-host allows it for
/// every stored plan.
pub fn streaming_allowed(plan: &str) -> bool {
    plan == "enterprise"
}

#[cfg(test)]
fn streaming_allowed_for(self_hosted: bool, plan: &str) -> bool {
    self_hosted || streaming_allowed(plan)
}

/// Pure gate: `Ok` for Enterprise, 403 [`crate::error::AppError::Forbidden`]
/// otherwise. `None` (org row missing) is treated as below Enterprise.
pub fn check_streaming_plan(plan: Option<&str>) -> Result<(), crate::error::AppError> {
    match plan {
        Some(p) if streaming_allowed(p) => Ok(()),
        _ => Err(crate::error::AppError::Forbidden(
            STREAMING_REQUIRES_ENTERPRISE.to_string(),
        )),
    }
}

/// Server-side gate for routes that turn streaming ingress on.
///
/// - Auth configured and no org on the request → 401.
/// - No org and auth off (self-host / dev, no tenancy) → allowed; there is no
///   plan to check.
/// - Org present → its plan must be Enterprise, else 403.
pub async fn require_streaming_plan(
    state: &crate::AppState,
    org_id: Option<uuid::Uuid>,
) -> Result<(), crate::error::AppError> {
    let Some(oid) = org_id else {
        if state.auth_configured() {
            return Err(crate::error::AppError::Unauthorized);
        }
        return Ok(());
    };
    if state.self_hosted {
        return Ok(());
    }
    let plan = crate::storage::get_org_plan(&state.db, oid).await?;
    check_streaming_plan(plan.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_gate_status_codes() {
        use axum::{http::StatusCode, response::IntoResponse};
        assert!(check_streaming_plan(Some("enterprise")).is_ok());
        for p in [
            Some("free"),
            Some("starter"),
            Some("aisg_starter"),
            Some("growth"),
            Some("aisg_free"),
            Some("aisg_pro"),
            Some("bogus"),
            None,
        ] {
            let err = check_streaming_plan(p).expect_err("below enterprise must be denied");
            assert!(err.to_string().contains("requires the Enterprise plan"));
            assert_eq!(err.into_response().status(), StatusCode::FORBIDDEN, "{p:?}");
        }
    }

    #[test]
    fn effective_store_event_payloads_matches_ingest() {
        // Free / AISchemaGate Free / unknown: columns may both be on, response is false.
        for plan in ["free", "aisg_free", "bogus", ""] {
            assert!(
                !effective_store_event_payloads(Some(plan), true, true),
                "{plan} must report false"
            );
            assert!(
                !effective_store_event_payloads(Some(plan), true, false),
                "{plan}"
            );
            assert!(
                !effective_store_event_payloads(Some(plan), false, true),
                "{plan}"
            );
            assert_eq!(
                effective_store_event_payloads(Some(plan), true, true),
                payloads_stored(plan, true, true),
                "{plan}"
            );
        }
        // Paid + org switch on reports the per-contract override.
        // Paid + org switch off (column default) reports false — ingest redacts.
        for plan in [
            "starter",
            "aisg_starter",
            "growth",
            "aisg_pro",
            "enterprise",
        ] {
            assert!(
                effective_store_event_payloads(Some(plan), true, true),
                "{plan} paid+on"
            );
            assert!(
                !effective_store_event_payloads(Some(plan), true, false),
                "{plan} paid + contract off"
            );
            assert!(
                !effective_store_event_payloads(Some(plan), false, true),
                "{plan} paid + org switch off must not claim storage"
            );
            assert_eq!(
                effective_store_event_payloads(Some(plan), true, true),
                payloads_stored(plan, true, true),
                "{plan}"
            );
            assert_eq!(
                effective_store_event_payloads(Some(plan), false, true),
                payloads_stored(plan, false, true),
                "{plan} org switch"
            );
        }
        // Self-host / no org: report the column. Ingest stores (org switch unused).
        assert!(effective_store_event_payloads(None, false, true));
        assert!(!effective_store_event_payloads(None, true, false));
    }

    #[test]
    fn payloads_stored_truth_table() {
        // Free never stores, whatever the flags say.
        assert!(!payloads_stored("free", true, true));
        assert!(!payloads_stored("bogus", true, true));
        // Paid stores only when both switches are on.
        assert!(payloads_stored("starter", true, true));
        assert!(payloads_stored("aisg_starter", true, true));
        assert!(payloads_stored("growth", true, true));
        assert!(payloads_stored("enterprise", true, true));
        assert!(!payloads_stored("growth", false, true)); // org master off
        assert!(!payloads_stored("growth", true, false)); // per-contract off
        assert!(!payloads_stored("enterprise", false, false));
        // AISchemaGate: Pro is paid, Free is not.
        assert!(payloads_stored("aisg_pro", true, true));
        assert!(!payloads_stored("aisg_free", true, true));
    }

    #[test]
    fn limits_per_plan() {
        // Same ladder for both products.
        for free in ["free", "aisg_free"] {
            assert_eq!(monthly_event_limit(free), Some(100_000));
        }
        for starter in ["starter", "aisg_starter", "Starter", "AISG_STARTER"] {
            assert_eq!(monthly_event_limit(starter), Some(2_500_000));
        }
        for pro in ["growth", "aisg_pro"] {
            assert_eq!(monthly_event_limit(pro), Some(25_000_000));
        }
        assert_eq!(monthly_event_limit("enterprise"), None);
        // Unknown → Free.
        assert_eq!(monthly_event_limit("bogus"), Some(100_000));
    }

    #[test]
    fn rate_limit_defaults_per_plan() {
        assert_eq!(default_rate_limit("free"), (10, 20));
        assert_eq!(default_rate_limit("aisg_free"), (10, 20));
        assert_eq!(default_rate_limit("starter"), (100, 200));
        assert_eq!(default_rate_limit("aisg_starter"), (100, 200));
        assert_eq!(default_rate_limit("growth"), (100, 200));
        assert_eq!(default_rate_limit("aisg_pro"), (100, 200));
        assert_eq!(default_rate_limit("enterprise"), (100, 200));
        assert_eq!(default_rate_limit("bogus"), (10, 20));
    }

    #[test]
    fn upgrade_message_names_exactly_the_paid_plans() {
        let msg = payload_storage_upgrade_message();
        assert!(msg.starts_with("event payload storage is a paid-plan feature; upgrade to "));
        let named: Vec<&str> = msg
            .rsplit_once("upgrade to ")
            .unwrap()
            .1
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty() && *w != "or")
            .collect();
        assert_eq!(named, PAID_PLANS);
        for plan in PAID_PLANS {
            assert!(is_paid(plan), "{plan}");
        }
        for plan in ["free", "aisg_free", "pro", "Growth", "Enterprise"] {
            assert!(!is_paid(plan), "{plan} must not qualify");
            assert!(
                !named.contains(&plan),
                "{msg} must not name {plan} separately from the paid-plan list"
            );
        }
    }

    #[test]
    fn passed_events_upgrade_message_names_exactly_the_paid_plans() {
        let msg = passed_events_upgrade_message();
        assert!(msg.starts_with("passed-event export is a paid-plan feature; upgrade to "));
        let named: Vec<&str> = msg
            .rsplit_once("upgrade to ")
            .unwrap()
            .1
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty() && *w != "or")
            .collect();
        assert_eq!(named, PAID_PLANS);
    }

    #[test]
    fn self_hosted_flag_is_explicit_and_free_is_gated_as_paid() {
        assert!(!self_hosted_flag(None));
        assert!(!self_hosted_flag(Some("")));
        assert!(!self_hosted_flag(Some("   ")));
        assert!(!self_hosted_flag(Some("false")));
        assert!(!self_hosted_flag(Some("0")));
        assert!(!self_hosted_flag(Some("yes")));
        assert!(self_hosted_flag(Some("true")));
        assert!(self_hosted_flag(Some("TRUE")));
        assert!(self_hosted_flag(Some("1")));
        assert!(self_hosted_flag(Some("  true  ")));

        for plan in ["free", "aisg_free"] {
            assert!(gate_paid(true, plan), "{plan}");
            assert!(!gate_paid(false, plan), "{plan}");
            assert_eq!(gate_retention_days(true, plan), 365, "{plan}");
            assert_eq!(monthly_event_limit_for(true, plan), None, "{plan}");
            assert_eq!(default_rate_limit_for(true, plan), (100, 200), "{plan}");
            assert_eq!(
                monthly_event_limit_for(false, plan),
                Some(100_000),
                "{plan}"
            );
            assert_eq!(default_rate_limit_for(false, plan), (10, 20), "{plan}");
            assert!(streaming_allowed_for(true, plan), "{plan}");
            assert!(!streaming_allowed_for(false, plan), "{plan}");
            assert!(payloads_stored_for(true, plan, true, true), "{plan}");
            assert!(!payloads_stored_for(false, plan, true, true), "{plan}");
            assert!(!payloads_stored_for(true, plan, false, true), "{plan}");
            assert!(effective_store_event_payloads_for(
                true,
                Some(plan),
                true,
                true
            ));
            assert!(!effective_store_event_payloads_for(
                false,
                Some(plan),
                true,
                true
            ));
        }
        assert!(gate_paid(false, "growth"));
        assert_eq!(gate_retention_days(false, "growth"), 90);
        assert_eq!(gate_retention_days(true, "enterprise"), 365);
        assert_eq!(monthly_event_limit_for(false, "growth"), Some(25_000_000));
        assert!(!streaming_allowed_for(false, "growth"));
        assert!(streaming_allowed_for(false, "enterprise"));
        assert!(!is_paid("free"));
    }

    #[test]
    fn free_contract_and_version_caps() {
        for resource in [PlanLimitResource::Contracts, PlanLimitResource::Versions] {
            assert_eq!(resource.limit(), 3);
            for plan in ["free", "aisg_free", "bogus"] {
                assert_eq!(free_resource_limit(false, Some(plan), resource), Some(3));
                assert_eq!(free_resource_limit(true, Some(plan), resource), None);
            }
            for plan in ["growth", "aisg_pro", "enterprise", IMPACT_PLAN] {
                assert_eq!(free_resource_limit(false, Some(plan), resource), None);
            }
            for plan in ["starter", "aisg_starter", "Starter"] {
                let expected = match resource {
                    PlanLimitResource::Contracts => Some(STARTER_CONTRACT_LIMIT),
                    PlanLimitResource::Versions => None,
                };
                assert_eq!(
                    free_resource_limit(false, Some(plan), resource),
                    expected,
                    "{plan} {resource:?}"
                );
            }
            assert_eq!(free_resource_limit(false, None, resource), None);
        }
        let msg = plan_limit_message(PlanLimitResource::Contracts);
        assert!(msg.contains("The Free plan allows 3 contracts"));
        assert!(msg.contains(PLAN_LIMIT_UPGRADE_URL));
        assert!(!msg.contains("ContractGate"));
        assert!(plan_limit_message(PlanLimitResource::Versions).contains("3 versions per contract"));
    }

    #[test]
    fn log_retention_matches_migration_037() {
        assert_eq!(log_retention_days("free"), 7);
        assert_eq!(log_retention_days("aisg_free"), 7);
        assert_eq!(log_retention_days("starter"), 90);
        assert_eq!(log_retention_days("aisg_starter"), 90);
        assert_eq!(log_retention_days("Starter"), 90);
        assert_eq!(log_retention_days("growth"), 90);
        assert_eq!(log_retention_days("aisg_pro"), 90);
        assert_eq!(log_retention_days(IMPACT_PLAN), 90);
        assert_eq!(log_retention_days("enterprise"), 365);
        assert_eq!(log_retention_days("bogus"), 7);
    }

    #[test]
    fn quarantine_caps_are_shared_placeholders() {
        for free in ["free", "aisg_free", "bogus"] {
            assert_eq!(quarantine_row_cap(free), Some(FREE_QUARANTINE_ORG_CAP));
            assert_eq!(
                per_contract_quarantine_cap(free),
                Some(FREE_QUARANTINE_CONTRACT_CAP)
            );
            assert!(!bulk_replay_allowed(false, free), "{free}");
            assert!(bulk_replay_allowed(true, free), "{free}");
            assert_eq!(quarantine_row_cap_for(true, free), None);
            assert_eq!(per_contract_quarantine_cap_for(true, free), None);
        }
        for paid in [
            "starter",
            "aisg_starter",
            "growth",
            "aisg_pro",
            "enterprise",
        ] {
            assert_eq!(quarantine_row_cap(paid), None, "{paid}");
            assert_eq!(per_contract_quarantine_cap(paid), None, "{paid}");
            assert!(bulk_replay_allowed(false, paid), "{paid}");
        }
        assert_eq!(FREE_QUARANTINE_ORG_CAP, 50_000);
        assert_eq!(FREE_QUARANTINE_CONTRACT_CAP, 10_000);
        assert_eq!(QUARANTINE_CAP_NEAR_PERCENT, 80);
        assert_eq!(DOWNGRADE_BODY_GRACE_DAYS, 30);
        assert_eq!(BULK_REPLAY_JOB_LIMIT, FREE_QUARANTINE_CONTRACT_CAP);
        assert_eq!(bulk_replay_job_limit(None), BULK_REPLAY_JOB_LIMIT);
        assert_eq!(bulk_replay_job_limit(Some("2500")), 2500);
        assert_eq!(bulk_replay_job_limit(Some("0")), BULK_REPLAY_JOB_LIMIT);
        assert_eq!(bulk_replay_job_limit(Some("nope")), BULK_REPLAY_JOB_LIMIT);
        assert!(plan_required_message("quarantine_replay").contains("Pro"));
        assert!(!plan_required_message("bulk_replay").contains("ContractGate"));
    }

    #[test]
    fn migration_046_redacts_free_bodies_and_keeps_rows() {
        let sql = include_str!("../supabase/migrations/046_quarantine_plan_split.sql");
        let redaction = section(sql, "BEGIN free body redaction", "END free body redaction");
        assert!(redaction.contains("payload = null"));
        assert!(redaction.contains("payload_redacted = true"));
        assert!(redaction.contains("'free'"));
        assert!(redaction.contains("'aisg_free'"));
        assert!(
            !redaction.to_ascii_lowercase().contains("delete from"),
            "free body cleanup must keep the rows"
        );
        let grace = section(sql, "BEGIN grace redaction", "END grace redaction");
        assert!(grace.contains(&format!("interval '{} days'", DOWNGRADE_BODY_GRACE_DAYS)));
        assert!(grace.contains("payload_redacted = true"));
        assert!(!grace.to_ascii_lowercase().contains("delete from"));
        assert!(sql.contains("idx_quarantine_org_status_created"));
        assert!(sql.contains("quarantine_replay_jobs"));
    }

    #[test]
    fn migration_046_is_additive_after_045() {
        let sql = include_str!("../supabase/migrations/046_quarantine_plan_split.sql");
        let prior = include_str!("../supabase/migrations/045_drop_mode.sql");
        let lower = sql.to_ascii_lowercase();
        assert!(!lower.contains("drop table"));
        assert!(!lower.contains("drop column"));
        assert!(!lower.contains("truncate"));
        assert!(!lower.contains("concurrently"));
        assert_eq!(lower.matches("create table").count(), 1);
        assert!(lower.contains("add column if not exists org_id uuid"));
        assert!(lower.contains("add column if not exists payload_redact_after"));
        assert!(lower.contains("create table if not exists public.quarantine_replay_jobs"));
        assert!(lower.contains("create index if not exists"));
        assert!(lower.contains("payload = 'null'::jsonb"));
        assert!(lower.contains("interval '30 days'"));
        assert!(!lower.contains("pg_net"));
        assert!(!lower.contains("send_email"));
        let signature =
            "returns table (audit_deleted integer, quarantine_deleted integer, drops_deleted integer)";
        assert!(lower.contains(signature));
        assert!(prior.to_ascii_lowercase().contains(signature));
        for kept in [
            "delete from public.dropped_event_counts",
            "delete from public.dropped_event_samples",
            "delete from public.quarantine_guard_events",
            "delete from public.quarantine_volume_minute",
            "delete from public.quarantine_events where id = any",
            "delete from public.audit_log where id = any",
            "perform public.redact_elapsed_payload_grace(p_batch)",
        ] {
            assert!(lower.contains(kept), "{kept}");
        }
        let counts = crate::storage::PENDING_QUARANTINE_COUNTS_SQL;
        assert!(counts.contains("status = 'pending'"));
        assert!(!counts.to_ascii_lowercase().contains("direction"));
    }

    #[test]
    fn impact_plan_passes_pro_gates_and_growth_is_denied_impact() {
        use axum::response::IntoResponse;

        assert!(is_paid(IMPACT_PLAN));
        assert!(gate_paid(false, IMPACT_PLAN));
        assert_eq!(monthly_event_limit(IMPACT_PLAN), Some(25_000_000));
        assert_eq!(
            monthly_event_limit(IMPACT_PLAN),
            monthly_event_limit("growth")
        );
        assert_eq!(
            default_rate_limit(IMPACT_PLAN),
            default_rate_limit("growth")
        );
        assert_eq!(default_rate_limit(IMPACT_PLAN), (100, 200));
        assert_eq!(log_retention_days(IMPACT_PLAN), 90);
        assert_eq!(
            log_retention_days(IMPACT_PLAN),
            log_retention_days("growth")
        );
        assert!(bulk_replay_allowed(false, IMPACT_PLAN));
        assert_eq!(quarantine_row_cap(IMPACT_PLAN), None);
        assert_eq!(per_contract_quarantine_cap(IMPACT_PLAN), None);
        assert!(payloads_stored(IMPACT_PLAN, true, true));
        assert!(payloads_stored("growth", true, true));
        assert!(!streaming_allowed(IMPACT_PLAN));
        assert!(impact_analysis_allowed(false, IMPACT_PLAN));
        assert!(impact_analysis_allowed(false, "enterprise"));
        assert!(require_impact_analysis(false, IMPACT_PLAN).is_ok());
        assert_eq!(
            impact_asset_limit(false, IMPACT_PLAN),
            Some(IMPACT_ASSET_LIMIT)
        );
        assert_eq!(
            impact_edge_limit(false, IMPACT_PLAN),
            Some(IMPACT_EDGE_LIMIT)
        );

        for plan in [
            "free",
            "aisg_free",
            "starter",
            "aisg_starter",
            "growth",
            "aisg_pro",
            "bogus",
        ] {
            assert!(!impact_analysis_allowed(false, plan), "{plan}");
            let err = require_impact_analysis(false, plan).expect_err(plan);
            let response = err.into_response();
            assert_eq!(
                response.status(),
                axum::http::StatusCode::PAYMENT_REQUIRED,
                "{plan}"
            );
            let body = tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(axum::body::to_bytes(response.into_body(), 4096))
                .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["error"], "plan_limit", "{plan}");
            assert_eq!(value["code"], "plan_limit", "{plan}");
            assert_eq!(value["resource"], "impact_analysis", "{plan}");
            assert!(value.get("affected").is_none(), "{plan}");
            let message = value["message"].as_str().unwrap();
            assert!(message.contains(IMPACT_PLAN_NAME), "{plan}: {message}");
            assert!(message.contains("Enterprise"), "{plan}: {message}");
            assert!(!message.contains("ContractGate"), "{message}");
        }
        let sql = include_str!("../supabase/migrations/054_lineage_impact.sql");
        assert!(sql.contains("when p_plan in ('growth', 'aisg_pro', 'impact') then 90"));
        assert!(sql.contains("'impact'"));
    }

    #[test]
    fn contract_search_plan_gate_matches_paid_plans() {
        use axum::response::IntoResponse;
        assert!(contract_search_allowed(true, "free"));
        for plan in [
            "starter",
            "aisg_starter",
            "growth",
            "impact",
            "aisg_pro",
            "enterprise",
        ] {
            assert!(contract_search_allowed(false, plan), "{plan}");
            assert!(require_contract_search(false, plan).is_ok(), "{plan}");
        }
        for plan in ["free", "aisg_free"] {
            assert!(!contract_search_allowed(false, plan), "{plan}");
            let err = require_contract_search(false, plan).expect_err(plan);
            let response = err.into_response();
            assert_eq!(
                response.status(),
                axum::http::StatusCode::PAYMENT_REQUIRED,
                "{plan}"
            );
            let body = tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(axum::body::to_bytes(response.into_body(), 4096))
                .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["error"], "plan_limit", "{plan}");
            assert_eq!(value["code"], "plan_limit", "{plan}");
            assert_eq!(value["resource"], "contract_search", "{plan}");
        }
    }

    #[test]
    fn starter_sits_between_free_and_pro() {
        for plan in ["starter", "aisg_starter"] {
            assert!(is_paid(plan), "{plan}");
            assert!(gate_paid(false, plan), "{plan}");
            assert_eq!(monthly_event_limit(plan), Some(STARTER_MONTHLY_EVENT_LIMIT));
            assert_eq!(log_retention_days(plan), 90);
            assert_eq!(default_rate_limit(plan), (100, 200));
            assert_eq!(
                free_resource_limit(false, Some(plan), PlanLimitResource::Contracts),
                Some(STARTER_CONTRACT_LIMIT)
            );
            assert_eq!(
                free_resource_limit(false, Some(plan), PlanLimitResource::Versions),
                None
            );
            assert!(payloads_stored(plan, true, true), "{plan}");
            assert!(bulk_replay_allowed(false, plan), "{plan}");
            assert!(!streaming_allowed(plan), "{plan}");
            assert!(!impact_analysis_allowed(false, plan), "{plan}");
            assert!(contract_search_allowed(false, plan), "{plan}");
        }
        let msg = plan_limit_message_for(PlanLimitResource::Contracts, STARTER_CONTRACT_LIMIT);
        assert!(msg.contains("The Starter plan allows 25 contracts"));
        assert!(msg.contains(PLAN_LIMIT_UPGRADE_URL));
        assert!(is_starter_plan("Starter"));
        assert!(is_starter_plan("AISG_STARTER"));
        assert!(!is_starter_plan("growth"));
    }

    #[test]
    fn migration_061_allows_starter_and_keeps_90_day_retention() {
        let sql = include_str!("../supabase/migrations/061_starter_plan.sql");
        assert!(sql.contains("'starter'"));
        assert!(sql.contains("'aisg_starter'"));
        assert!(sql.contains("orgs_plan_valid"));
        assert!(sql.contains(
            "when p_plan in ('starter', 'aisg_starter', 'growth', 'aisg_pro', 'impact') then 90"
        ));
        assert!(
            sql.contains("'starter', 'aisg_starter', 'growth', 'aisg_pro', 'enterprise', 'impact'")
        );
    }

    #[test]
    fn sandbox_plan_fallback_matches_free_caps() {
        assert!(is_sandbox_plan("sandbox"));
        assert!(is_sandbox_plan("SANDBOX"));
        assert!(!is_sandbox_plan("free"));
        // Not paid: same tier as Free for every other gate.
        assert!(!is_paid(SANDBOX_PLAN));
        assert!(!gate_paid(false, SANDBOX_PLAN));
        // 3 contracts, same as Free — via the unknown-plan fallback.
        assert_eq!(
            free_resource_limit(false, Some(SANDBOX_PLAN), PlanLimitResource::Contracts),
            Some(FREE_CONTRACT_LIMIT)
        );
        assert_eq!(
            free_resource_limit(false, Some(SANDBOX_PLAN), PlanLimitResource::Versions),
            Some(FREE_VERSION_LIMIT)
        );
        // 7-day retention, same as Free.
        assert_eq!(log_retention_days(SANDBOX_PLAN), 7);
        assert_eq!(
            quarantine_row_cap(SANDBOX_PLAN),
            Some(FREE_QUARANTINE_ORG_CAP)
        );
        assert!(!bulk_replay_allowed(false, SANDBOX_PLAN));
        assert!(!impact_analysis_allowed(false, SANDBOX_PLAN));
        assert!(!contract_search_allowed(false, SANDBOX_PLAN));
        assert_eq!(SANDBOX_MAX_MINTS_PER_IP_PER_DAY, 3);
        assert_eq!(SANDBOX_DAILY_EVENT_LIMIT, 500);
        assert_eq!(SANDBOX_KEY_TTL_HOURS, 48);
        assert_eq!((SANDBOX_RATE_LIMIT_RPS, SANDBOX_RATE_LIMIT_BURST), (2, 5));
    }

    #[test]
    fn migration_062_adds_sandbox_plan_additively() {
        let sql = include_str!("../supabase/migrations/062_sandbox_keys.sql");
        let lower = sql.to_ascii_lowercase();
        assert!(sql.contains("'sandbox'"));
        assert!(sql.contains("orgs_plan_valid"));
        assert!(lower.contains("add column if not exists expires_at"));
        assert!(lower.contains("alter column user_id drop not null"));
        assert!(lower.contains("create table if not exists public.sandbox_key_mints"));
        assert!(lower.contains("cleanup_expired_sandbox_orgs"));
        assert!(!lower.contains("drop table"));
        assert!(!lower.contains("drop column"));
        assert!(!lower.contains("truncate"));
        assert!(!lower.contains("set not null"));
    }

    fn section<'a>(sql: &'a str, start: &str, end: &str) -> &'a str {
        let from = sql.find(start).expect(start) + start.len();
        let to = sql[from..].find(end).expect(end) + from;
        &sql[from..to]
    }
}
