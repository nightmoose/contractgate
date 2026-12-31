//! Core semantic validation engine for DataContractGate.
//!
//! The validator checks an incoming JSON event against a semantic `Contract` and
//! returns either `ValidationResult::Pass` or `ValidationResult::Fail` with a
//! detailed list of `Violation` structs.
//!
//! ### Two-stage shape
//!
//! Validation is split into a **compile-once** stage and a **validate-many**
//! stage so per-event work stays cheap:
//!
//!   1. [`CompiledContract::compile_with_salt`] runs at contract-load time.
//!      It parses every `pattern` regex, indexes the declared top-level field
//!      names (for compliance-mode O(1) lookup), and binds the per-contract
//!      `pii_salt` so transforms have keying material.  This is the only stage
//!      that can fail with a contract-error; once compiled, [`validate`]
//!      cannot panic.
//!   2. [`validate`] runs per inbound event.  It does no I/O, no allocation
//!      of regexes, and no parsing of contract YAML.  The compiled contract
//!      is shared by `Arc`, so callers can fan out parallel validations
//!      across rayon (see `ingest.rs`) without contention.
//!
//! ### Per-event pipeline order
//!
//! Within a single [`validate`] call, checks run in this fixed order so the
//! resulting `violations` vec is stable and operator-triagable:
//!
//!   1. **Ontology fields** — required/type/pattern/enum/range/length, walked
//!      recursively for nested object fields.
//!   2. **Metric definitions** — declared in `metrics:`, currently only the
//!      `min`/`max` envelope (formula evaluation lands later).
//!   3. **Compliance-mode undeclared fields** (RFC-004) — only runs when the
//!      resolved contract version opted in, and is intentionally last so the
//!      "fix your ontology errors first" violations come before the "stray
//!      field" violations in the response.
//!
//! ### What lives elsewhere
//!
//! - **PII transforms** (`hash`, `mask:format_preserving`, etc.) live in
//!   `transform.rs`.  Validation is read-only; transforms are applied to a
//!   *clone* of the event on the ingest side and are what gets persisted.
//!   Compile-time only: this module rejects contracts that put a transform
//!   on a non-string field (see [`validate_transform_types`]).
//! - **Version resolution + fallback** lives in `ingest.rs`.  The validator
//!   sees a single `CompiledContract` and has no notion of "is this stable
//!   or deprecated"; that decision is made before we get here.
//!
//! ### Design goals
//!
//!   - Zero heap allocations in the hot path wherever possible
//!   - All regex compiled once at contract load time (cached via `CompiledContract`)
//!   - Low-latency for typical event sizes on modest hardware (see `ops/bench/README.md`)
//!   - Clear, actionable violation messages for data engineers
//!   - `validate()` is total: any input shape produces a `ValidationResult`,
//!     never a panic or `Result::Err`.

use crate::contract::{
    Contract, EnvelopeConfig, FieldDefinition, FieldType, MetricDefinition, QualityRule,
    QualityRuleType,
};
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// Public result types
// ---------------------------------------------------------------------------

/// The outcome of validating a single event against a contract.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ValidationResult {
    pub passed: bool,
    /// Empty when `passed == true`
    pub violations: Vec<Violation>,
    /// Wall-clock duration of the validation in microseconds
    pub validation_us: u64,
}

/// A single rule violation found during validation.
///
/// The three trailing fields (`received`, `expected`, `suggestion`) are
/// optional enrichment for agent self-healing (see RFC-090). They are omitted
/// from the JSON when unset so consumers written against the pre-enrichment
/// shape are unaffected.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Violation {
    /// Dot-separated path to the offending field (e.g. "user.address.zip")
    pub field: String,
    /// Human-readable explanation
    pub message: String,
    /// Machine-readable violation kind (for programmatic filtering)
    pub kind: ViolationKind,
    /// The offending value as it appeared in the event, when available.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_received"
    )]
    pub received: Option<Value>,
    /// Human-readable description of what the contract expected
    /// (e.g. `"integer"`, `"one of [click, view, purchase, login]"`, `">= 0"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    /// Actionable one-liner an agent or human can follow to fix the mismatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ViolationKind {
    MissingRequiredField,
    #[default]
    TypeMismatch,
    PatternMismatch,
    EnumViolation,
    RangeViolation,
    LengthViolation,
    MetricRangeViolation,
    #[allow(dead_code)]
    UnknownField,
    /// RFC-004 compliance-mode violation: an inbound event contained a
    /// field name that is not declared in the contract's ontology.  Only
    /// raised when the resolved version has `compliance_mode = true`.
    UndeclaredField,
    /// RFC-030 egress leakage violation: an outbound payload contained a
    /// field not declared in the contract's ontology when
    /// `egress_leakage_mode = fail`.  The field is stripped from the
    /// response regardless of the RFC-029 disposition.
    LeakageViolation,
    /// Quality rule: field is null, missing when expected, or (for strings)
    /// an empty string.  Emitted by `rule_type: completeness` checks.
    CompletenessViolation,
    /// Quality rule: field value is older than `max_age_seconds` relative to
    /// the ingest wall-clock time.  Emitted by `rule_type: freshness` checks.
    FreshnessViolation,
    /// Quality rule: field value appears more than once in the same ingest
    /// batch.  Emitted by `rule_type: uniqueness` checks.
    UniquenessViolation,
    /// D1: the request pinned a deprecated contract version.
    ContractVersionDeprecated,
    /// RFC-118: a `cross_field` rule failed (a comparison between two
    /// fields, or a conditional `required_if`).
    CrossFieldViolation,
}

// ---------------------------------------------------------------------------
// Batch result types (RFC-038 envelope path)
// ---------------------------------------------------------------------------

/// Largest `received` value echoed in full, in serialized bytes.
const RECEIVED_ECHO_MAX: usize = 1024;
/// Characters of an oversized string kept in its preview.
const RECEIVED_PREVIEW_CHARS: usize = 256;

/// Serialize `received`, shortening values over `RECEIVED_ECHO_MAX` bytes.
///
/// An oversized field used to be echoed in full by every violation on it,
/// so one 200 KB string produced a ~600 KB response (E2E retest
/// 2026-10-13). Long strings keep their first `RECEIVED_PREVIEW_CHARS`
/// characters plus a marker; long arrays/objects become a size summary.
/// The full event is still in the result's `transformed_event`.
fn serialize_received<S: serde::Serializer>(
    received: &Option<Value>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;
    match received {
        Some(value) => received_preview(value).serialize(serializer),
        None => serializer.serialize_none(),
    }
}

fn received_preview(value: &Value) -> Value {
    let size = serde_json::to_vec(value).map(|b| b.len()).unwrap_or(0);
    if size <= RECEIVED_ECHO_MAX {
        return value.clone();
    }
    match value {
        Value::String(s) => {
            let head: String = s.chars().take(RECEIVED_PREVIEW_CHARS).collect();
            let rest = s.chars().count() - head.chars().count();
            Value::String(format!("{head}… (+{rest} more characters)"))
        }
        Value::Array(items) => {
            Value::String(format!("<array of {} items, {size} bytes>", items.len()))
        }
        Value::Object(map) => {
            Value::String(format!("<object with {} keys, {size} bytes>", map.len()))
        }
        other => other.clone(),
    }
}

/// A single per-record violation entry in a `BatchValidationResult`.
///
/// The three trailing fields mirror `Violation` — see its docs for the
/// self-healing contract.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct BatchRecordViolation {
    /// Zero-based index of the offending record in the unwrapped array.
    pub record_index: usize,
    /// Dot-separated field path within that record.
    pub field: String,
    /// Human-readable explanation.
    pub message: String,
    /// Machine-readable violation kind.
    pub kind: ViolationKind,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_received"
    )]
    pub received: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// The outcome of validating a batch envelope (`{ data: [...], ... }`).
///
/// Returned by [`validate_envelope_batch`] when a contract declares an
/// `envelope` stanza.  Each record is validated independently; the batch
/// result aggregates the pass/quarantine split and surfaces per-record
/// violation detail with `record_index` so callers can identify exactly
/// which rows failed.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BatchValidationResult {
    pub passed: usize,
    pub quarantined: usize,
    /// Per-record violations.  Empty when all records pass.
    pub violations: Vec<BatchRecordViolation>,
    /// Wall-clock duration of the full batch validation in microseconds.
    pub validation_us: u64,
}

// ---------------------------------------------------------------------------
// Pre-compiled contract (cached regexes + field index)
// ---------------------------------------------------------------------------

/// A `Contract` with expensive operations (regex compilation) done once.
/// Re-use across many `validate()` calls for maximum throughput.
#[derive(Debug)]
pub struct CompiledContract {
    pub contract: Contract,
    /// field_name → compiled regex (for ontology fields with `pattern`)
    pub patterns: HashMap<String, Regex>,
    /// RFC-004: per-contract 32-byte salt for the hash + format-preserving
    /// mask transforms.  Loaded from `contracts.pii_salt` on the identity
    /// row; `compile()` with no salt defaults to an empty `Vec<u8>` which
    /// is valid for any contract that does not declare a `hash` or
    /// `format_preserving` transform (the transform engine only reads this
    /// when it actually needs keying material).
    pub pii_salt: Vec<u8>,
    /// The set of top-level field names declared in the ontology, cached
    /// here so a per-event undeclared-field check is an O(1) HashSet lookup
    /// rather than rebuilding the set (or scanning the field list) on every
    /// event. Always populated: used by the compliance-mode undeclared-
    /// field check (RFC-004) here and by the egress leakage guard
    /// (RFC-030, `src/egress.rs`), which are independent settings.
    pub declared_top_level_fields: HashSet<String>,
    /// field path → the string members of that field's `enum`, for enums
    /// with at least [`ENUM_SET_MIN_LEN`] members. Keyed like `patterns`
    /// (`lines[].sku` for array items). Lets the enum check on a string
    /// value be a hash lookup instead of a scan of the whole list per
    /// record. Empty when any field name contains `.`, `[` or `]` (paths
    /// could then be ambiguous); paths two fields would share are left
    /// out. Both cases keep the plain list scan.
    pub enum_string_sets: HashMap<String, HashSet<String>>,
}

impl CompiledContract {
    /// Compile all regex patterns in the contract with no PII salt.
    /// Backwards-compatible entry point used by unit tests and any call
    /// site that pre-dates RFC-004.  For production paths that serve
    /// ingest traffic, use `compile_with_salt` so hash + format-preserving
    /// transforms are keyed correctly.
    pub fn compile(contract: Contract) -> anyhow::Result<Self> {
        Self::compile_with_salt(contract, Vec::new())
    }

    /// Compile with an explicit per-contract salt loaded from
    /// `contracts.pii_salt`.  This is the production entry point.
    pub fn compile_with_salt(contract: Contract, pii_salt: Vec<u8>) -> anyhow::Result<Self> {
        let mut patterns = HashMap::new();
        compile_field_patterns(&contract.ontology.entities, "", &mut patterns)?;
        validate_transform_types(&contract.ontology.entities, "")?;
        for rule in &contract.cross_field {
            rule.check_shape().map_err(|e| anyhow::anyhow!(e))?;
        }

        let declared_top_level_fields = contract
            .ontology
            .entities
            .iter()
            .map(|f| f.name.clone())
            .collect();

        let mut enum_string_sets = HashMap::new();
        if !has_path_like_name(&contract.ontology.entities) {
            let mut enum_paths_seen = HashSet::new();
            compile_enum_sets(
                &contract.ontology.entities,
                "",
                &mut enum_string_sets,
                &mut enum_paths_seen,
            );
        }

        Ok(CompiledContract {
            contract,
            patterns,
            pii_salt,
            declared_top_level_fields,
            enum_string_sets,
        })
    }
}

/// Recursively walk field definitions and compile regex patterns.
fn compile_field_patterns(
    fields: &[FieldDefinition],
    prefix: &str,
    out: &mut HashMap<String, Regex>,
) -> anyhow::Result<()> {
    for field in fields {
        let path = if prefix.is_empty() {
            field.name.clone()
        } else {
            format!("{}.{}", prefix, field.name)
        };

        if let Some(pattern) = &field.pattern {
            let re = Regex::new(pattern).map_err(|e| {
                anyhow::anyhow!("Invalid regex '{}' for field '{}': {}", pattern, path, e)
            })?;
            out.insert(path.clone(), re);
        }

        compile_nested_patterns(field, &path, out)?;
    }
    Ok(())
}

/// Patterns under `field` at `path`: object properties and array items.
/// Item patterns are keyed with `[]` in place of the index
/// (`lines[].sku`), and looked up through [`pattern_for`] (RFC-118).
fn compile_nested_patterns(
    field: &FieldDefinition,
    path: &str,
    out: &mut HashMap<String, Regex>,
) -> anyhow::Result<()> {
    if field.field_type == FieldType::Object {
        if let Some(props) = &field.properties {
            compile_field_patterns(props, path, out)?;
        }
    }
    if field.field_type == FieldType::Array {
        if let Some(item) = &field.items {
            let item_path = format!("{path}[]");
            if let Some(pattern) = &item.pattern {
                let re = Regex::new(pattern).map_err(|e| {
                    anyhow::anyhow!(
                        "Invalid regex '{}' for field '{}': {}",
                        pattern,
                        item_path,
                        e
                    )
                })?;
                out.insert(item_path.clone(), re);
            }
            compile_nested_patterns(item, &item_path, out)?;
        }
    }
    Ok(())
}

/// Enums shorter than this keep the plain list scan, which is as fast as a
/// hash lookup at that size.
pub const ENUM_SET_MIN_LEN: usize = 16;

/// True when any field name, at any depth, contains `.`, `[` or `]`. Such
/// names can make two fields share a path string (and dotted names are
/// also looked up as nested paths), so enum sets are not built for them.
fn has_path_like_name(fields: &[FieldDefinition]) -> bool {
    fn def_has(field: &FieldDefinition) -> bool {
        field.properties.as_deref().is_some_and(has_path_like_name)
            || field.items.as_deref().is_some_and(def_has)
    }
    fields
        .iter()
        .any(|f| f.name.contains(['.', '[', ']']) || def_has(f))
}

/// Walk fields the same way as [`compile_field_patterns`] and index the
/// string members of each large `enum`. Every enum path is recorded in
/// `seen`; a path reached twice (two sibling fields with the same name) is
/// removed from `out` so neither field can be checked against the other's
/// set.
fn compile_enum_sets(
    fields: &[FieldDefinition],
    prefix: &str,
    out: &mut HashMap<String, HashSet<String>>,
    seen: &mut HashSet<String>,
) {
    for field in fields {
        let path = if prefix.is_empty() {
            field.name.clone()
        } else {
            format!("{}.{}", prefix, field.name)
        };
        index_enum(field, path, out, seen);
    }
}

fn index_enum(
    field: &FieldDefinition,
    path: String,
    out: &mut HashMap<String, HashSet<String>>,
    seen: &mut HashSet<String>,
) {
    if let Some(allowed) = &field.allowed_values {
        if !seen.insert(path.clone()) {
            out.remove(&path);
        } else if allowed.len() >= ENUM_SET_MIN_LEN {
            let set = allowed
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            out.insert(path.clone(), set);
        }
    }
    if field.field_type == FieldType::Object {
        if let Some(props) = &field.properties {
            compile_enum_sets(props, &path, out, seen);
        }
    }
    if field.field_type == FieldType::Array {
        if let Some(item) = &field.items {
            index_enum(item, format!("{path}[]"), out, seen);
        }
    }
}

/// Whether `value` is one of the field's `enum` members. Same answer as
/// `allowed.contains(value)`: a string value is looked up in the indexed
/// string members when the path has a set, anything else scans the list.
fn enum_allows(
    allowed: &[Value],
    value: &Value,
    path: &str,
    enum_sets: &HashMap<String, HashSet<String>>,
) -> bool {
    if let Value::String(s) = value {
        let set = match enum_sets.get(path) {
            Some(set) => Some(set),
            None if path.contains('[') => enum_sets.get(wildcard_indexes(path).as_ref()),
            None => None,
        };
        if let Some(set) = set {
            return set.contains(s.as_str());
        }
    }
    allowed.contains(value)
}

/// `lines[3].sku` becomes `lines[].sku`. Paths without an index are
/// returned unchanged.
pub fn wildcard_indexes(path: &str) -> std::borrow::Cow<'_, str> {
    if !path.contains('[') {
        return std::borrow::Cow::Borrowed(path);
    }
    let mut out = String::with_capacity(path.len());
    let mut in_index = false;
    for c in path.chars() {
        match c {
            '[' => {
                in_index = true;
                out.push('[');
            }
            ']' => {
                in_index = false;
                out.push(']');
            }
            _ if in_index => {}
            _ => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// The compiled pattern for a concrete field path, including paths inside
/// array items.
pub fn pattern_for<'a>(patterns: &'a HashMap<String, Regex>, path: &str) -> Option<&'a Regex> {
    match patterns.get(path) {
        Some(re) => Some(re),
        None if path.contains('[') => patterns.get(wildcard_indexes(path).as_ref()),
        None => None,
    }
}

/// RFC-004: reject contracts that declare a `transform` on any non-string
/// entity.  Applying `hash` / `mask` to a number or boolean is either a
/// type error at runtime OR silently coerces through JSON, both of which
/// produce surprises in prod — reject at contract-compile time instead.
/// Numeric PII (account numbers, etc.) should be typed as `string` in the
/// contract.
fn validate_transform_types(fields: &[FieldDefinition], prefix: &str) -> anyhow::Result<()> {
    for field in fields {
        let path = if prefix.is_empty() {
            field.name.clone()
        } else {
            format!("{}.{}", prefix, field.name)
        };

        if field.transform.is_some() && field.field_type != FieldType::String {
            return Err(anyhow::anyhow!(
                "Field '{}' declares a PII transform but has type '{:?}' — transforms are only supported on string fields. If this field holds PII, change its type to 'string'.",
                path,
                field.field_type
            ));
        }

        if field.field_type == FieldType::Object {
            if let Some(props) = &field.properties {
                validate_transform_types(props, &path)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Main validation entry point
// ---------------------------------------------------------------------------

/// Validate `event` against `compiled_contract`.
///
/// Returns a `ValidationResult` — always succeeds (never panics).
pub fn validate(compiled: &CompiledContract, event: &Value) -> ValidationResult {
    validate_inner(compiled, event, None)
}

/// [`validate`] with `freshness` rules judged against `now_unix` (Unix
/// seconds) instead of the wall clock. Used by the synthetic data
/// generator so a fixed anchor time gives repeatable results (RFC-118).
pub fn validate_at(compiled: &CompiledContract, event: &Value, now_unix: i64) -> ValidationResult {
    validate_inner(compiled, event, Some(now_unix))
}

fn validate_inner(
    compiled: &CompiledContract,
    event: &Value,
    now: Option<i64>,
) -> ValidationResult {
    let t0 = std::time::Instant::now();
    let mut violations = Vec::new();

    let _obj = match event.as_object() {
        Some(o) => o,
        None => {
            return ValidationResult {
                passed: false,
                violations: vec![Violation {
                    field: "<root>".into(),
                    message: "Event must be a JSON object".into(),
                    kind: ViolationKind::TypeMismatch,
                    received: Some(event.clone()),
                    expected: Some("object".into()),
                    suggestion: Some(
                        "Wrap the payload in an object, e.g. { \"data\": ... }, or send NDJSON with one object per line."
                            .into(),
                    ),
                }],
                validation_us: 0,
            };
        }
    };

    // 1. Validate ontology fields
    validate_fields(
        &compiled.contract.ontology.entities,
        event,
        "",
        &compiled.patterns,
        &compiled.enum_string_sets,
        &mut violations,
        compiled.contract.null_as_absent,
    );

    // 2. Validate metric definitions
    for metric in &compiled.contract.metrics {
        validate_metric(metric, event, &mut violations);
    }

    // 3. Per-event quality rules (completeness, validity, freshness).
    //    Uniqueness is batch-level and handled separately in ingest.rs.
    for rule in &compiled.contract.quality {
        match rule.rule_type {
            QualityRuleType::Completeness => {
                check_completeness(rule, event, &mut violations);
            }
            QualityRuleType::Validity => {
                // Validity is already covered by the ontology field checks above.
                // No extra violation is emitted — this rule type is purely
                // declarative / scoring.
            }
            QualityRuleType::Freshness => {
                check_freshness(rule, event, now, &mut violations);
            }
            QualityRuleType::Uniqueness => {
                // Batch-level — skip in per-event path.
            }
        }
    }

    // 3b. RFC-118: cross-field rules. Empty for contracts that do not
    //     declare `cross_field`, so this is a no-op for them.
    for rule in &compiled.contract.cross_field {
        check_cross_field(rule, event, &mut violations);
    }

    // 4. RFC-004: compliance-mode undeclared-field check.  Runs last so
    //    undeclared-field violations appear after the standard
    //    missing/mismatched-field violations in the response — which
    //    matches how operators typically triage ("fix my ontology
    //    errors before you worry about stray fields").  Only runs when
    //    the resolved version opted in.
    if compiled.contract.compliance_mode {
        if let Some(obj) = event.as_object() {
            for field_name in obj.keys() {
                if !compiled.declared_top_level_fields.contains(field_name) {
                    violations.push(Violation {
                        field: field_name.clone(),
                        message: format!(
                            "Field '{}' is not declared in the contract ontology. Compliance mode rejects undeclared fields.",
                            field_name
                        ),
                        kind: ViolationKind::UndeclaredField,
                        received: obj.get(field_name).cloned(),
                        expected: None,
                        suggestion: Some(format!(
                            "Add '{field_name}' to ontology.entities in the contract YAML, or stop sending it from the producer."
                        )),
                    });
                }
            }
        }
    }

    let validation_us = t0.elapsed().as_micros() as u64;
    let passed = violations.is_empty();

    ValidationResult {
        passed,
        violations,
        validation_us,
    }
}

// ---------------------------------------------------------------------------
// Envelope batch validation (RFC-038)
// ---------------------------------------------------------------------------

/// Validate a raw API envelope payload against a contract that declares an
/// `envelope` stanza.
///
/// Steps:
///   1. Confirm the payload is a JSON object.
///   2. If `envelope.validate_wrapper`, check `success: bool` and `pagination`
///      shape are present and well-formed.
///   3. Extract the array at `envelope.records_path`; error if absent or not
///      an array.
///   4. Validate each element of the array with [`validate`]; accumulate
///      per-record violations with their zero-based `record_index`.
///
/// Always returns a `BatchValidationResult` — never panics.
pub fn validate_envelope_batch(
    compiled: &CompiledContract,
    cfg: &EnvelopeConfig,
    payload: &Value,
) -> BatchValidationResult {
    let t0 = std::time::Instant::now();

    let obj = match payload.as_object() {
        Some(o) => o,
        None => {
            return BatchValidationResult {
                passed: 0,
                quarantined: 1,
                violations: vec![BatchRecordViolation {
                    record_index: 0,
                    field: "<root>".into(),
                    message: "Envelope payload must be a JSON object".into(),
                    kind: ViolationKind::TypeMismatch,
                    ..Default::default()
                }],
                validation_us: t0.elapsed().as_micros() as u64,
            };
        }
    };

    let mut wrapper_violations: Vec<BatchRecordViolation> = Vec::new();

    // ── Optional wrapper validation ─────────────────────────────────────────
    if cfg.validate_wrapper {
        // `success` must be a boolean
        match obj.get("success") {
            None => wrapper_violations.push(BatchRecordViolation {
                record_index: 0,
                field: "success".into(),
                message: "Wrapper field 'success' is missing".into(),
                kind: ViolationKind::MissingRequiredField,
                ..Default::default()
            }),
            Some(v) if !v.is_boolean() => wrapper_violations.push(BatchRecordViolation {
                record_index: 0,
                field: "success".into(),
                message: format!(
                    "Wrapper field 'success' must be boolean, got {}",
                    json_type_name(v)
                ),
                kind: ViolationKind::TypeMismatch,
                received: Some(v.clone()),
                expected: Some("boolean".into()),
                suggestion: None,
            }),
            _ => {}
        }

        // `pagination` must be an object with page/limit/total (integers) and hasMore (bool)
        match obj.get("pagination") {
            None => {} // absent pagination is acceptable — some endpoints omit it
            Some(p) => match p.as_object() {
                None => wrapper_violations.push(BatchRecordViolation {
                    record_index: 0,
                    field: "pagination".into(),
                    message: format!(
                        "Wrapper field 'pagination' must be an object, got {}",
                        json_type_name(p)
                    ),
                    kind: ViolationKind::TypeMismatch,
                    received: Some(p.clone()),
                    expected: Some("object".into()),
                    suggestion: None,
                }),
                Some(pg) => {
                    for int_field in &["page", "limit", "total"] {
                        match pg.get(*int_field) {
                            None => wrapper_violations.push(BatchRecordViolation {
                                record_index: 0,
                                field: format!("pagination.{}", int_field),
                                message: format!(
                                    "Wrapper pagination field '{}' is missing",
                                    int_field
                                ),
                                kind: ViolationKind::MissingRequiredField,
                                ..Default::default()
                            }),
                            Some(v) if !v.is_number() => {
                                wrapper_violations.push(BatchRecordViolation {
                                    record_index: 0,
                                    field: format!("pagination.{}", int_field),
                                    message: format!(
                                        "Wrapper pagination field '{}' must be a number, got {}",
                                        int_field,
                                        json_type_name(v)
                                    ),
                                    kind: ViolationKind::TypeMismatch,
                                    received: Some(v.clone()),
                                    expected: Some("number".into()),
                                    suggestion: None,
                                })
                            }
                            _ => {}
                        }
                    }
                    if let Some(has_more) = pg.get("hasMore") {
                        if !has_more.is_boolean() {
                            wrapper_violations.push(BatchRecordViolation {
                                record_index: 0,
                                field: "pagination.hasMore".into(),
                                message: format!(
                                    "Wrapper pagination field 'hasMore' must be boolean, got {}",
                                    json_type_name(has_more)
                                ),
                                kind: ViolationKind::TypeMismatch,
                                received: Some(has_more.clone()),
                                expected: Some("boolean".into()),
                                suggestion: None,
                            });
                        }
                    }
                }
            },
        }
    }

    // ── Extract records array ────────────────────────────────────────────────
    let records = match obj.get(&cfg.records_path) {
        None => {
            let mut violations = wrapper_violations;
            violations.push(BatchRecordViolation {
                record_index: 0,
                field: cfg.records_path.clone(),
                message: format!("Envelope key '{}' is missing", cfg.records_path),
                kind: ViolationKind::MissingRequiredField,
                ..Default::default()
            });
            return BatchValidationResult {
                passed: 0,
                quarantined: 1,
                violations,
                validation_us: t0.elapsed().as_micros() as u64,
            };
        }
        Some(v) => match v.as_array() {
            None => {
                let mut violations = wrapper_violations;
                violations.push(BatchRecordViolation {
                    record_index: 0,
                    field: cfg.records_path.clone(),
                    message: format!(
                        "Envelope key '{}' must be an array, got {}",
                        cfg.records_path,
                        json_type_name(v)
                    ),
                    kind: ViolationKind::TypeMismatch,
                    received: Some(v.clone()),
                    expected: Some("array".into()),
                    suggestion: None,
                });
                return BatchValidationResult {
                    passed: 0,
                    quarantined: 1,
                    violations,
                    validation_us: t0.elapsed().as_micros() as u64,
                };
            }
            Some(arr) => arr,
        },
    };

    // If wrapper had violations, the whole batch is quarantined before we
    // even look at records — surface only the wrapper violations.
    if !wrapper_violations.is_empty() {
        return BatchValidationResult {
            passed: 0,
            quarantined: records.len().max(1),
            violations: wrapper_violations,
            validation_us: t0.elapsed().as_micros() as u64,
        };
    }

    // ── Validate each record ─────────────────────────────────────────────────
    let mut all_violations: Vec<BatchRecordViolation> = Vec::new();
    let mut passed = 0usize;
    let mut quarantined = 0usize;

    for (idx, record) in records.iter().enumerate() {
        let result = validate(compiled, record);
        if result.passed {
            passed += 1;
        } else {
            quarantined += 1;
            for v in result.violations {
                all_violations.push(BatchRecordViolation {
                    record_index: idx,
                    field: v.field,
                    message: v.message,
                    kind: v.kind,
                    received: v.received,
                    expected: v.expected,
                    suggestion: v.suggestion,
                });
            }
        }
    }

    BatchValidationResult {
        passed,
        quarantined,
        violations: all_violations,
        validation_us: t0.elapsed().as_micros() as u64,
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn validate_fields(
    fields: &[FieldDefinition],
    data: &Value,
    prefix: &str,
    patterns: &HashMap<String, Regex>,
    enum_sets: &HashMap<String, HashSet<String>>,
    violations: &mut Vec<Violation>,
    null_as_absent: bool,
) {
    let obj = match data.as_object() {
        Some(o) => o,
        None => return, // parent type mismatch already reported
    };

    for field in fields {
        let path = if prefix.is_empty() {
            field.name.clone()
        } else {
            format!("{}.{}", prefix, field.name)
        };

        // RFC-087: when `null_as_absent` is on, a present JSON `null` is treated
        // exactly like a missing key (optional → skip, required → missing).
        // Literal key first (`Rate.x`, `Amount [A]`). When that key is
        // absent, a dotted or bracketed name still matches a native nested
        // path, so a flattened DataContractGate export keeps validating
        // nested JSON.
        let looked_up = obj.get(&field.name).or_else(|| {
            if field.name.contains('.') || field.name.contains('[') {
                resolve_indexed(data, &field.name)
            } else {
                None
            }
        });
        let effective = match looked_up {
            Some(v) if null_as_absent && v.is_null() => None,
            other => other,
        };

        match effective {
            None => {
                if field.required {
                    violations.push(Violation {
                        field: path.clone(),
                        message: format!("Required field '{}' is missing", field.name),
                        kind: ViolationKind::MissingRequiredField,
                        received: None,
                        expected: Some(field_type_label(&field.field_type)),
                        suggestion: Some(format!(
                            "Include '{}' in the event payload, or set `required: false` in contracts/*.yaml if this field can legitimately be absent.",
                            path
                        )),
                    });
                }
                // Optional and absent — nothing to validate
            }
            Some(value) => {
                validate_value(
                    field,
                    value,
                    &path,
                    patterns,
                    enum_sets,
                    violations,
                    null_as_absent,
                );
            }
        }
    }
}

/// Check a string against a named ODCS format.  Unknown formats pass.
pub fn string_format_ok(fmt: &str, s: &str) -> bool {
    match fmt.to_ascii_lowercase().as_str() {
        "email" => {
            let Some((local, domain)) = s.split_once('@') else {
                return false;
            };
            !local.is_empty()
                && !domain.contains('@')
                && !s.chars().any(char::is_whitespace)
                && domain
                    .split_once('.')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.ends_with('.'))
        }
        "uuid" => uuid::Uuid::parse_str(s).is_ok() && s.len() == 36,
        "uri" | "url" => s.split_once(':').is_some_and(|(scheme, rest)| {
            !rest.is_empty()
                && scheme
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        }),
        _ => true,
    }
}

fn validate_value(
    field: &FieldDefinition,
    value: &Value,
    path: &str,
    patterns: &HashMap<String, Regex>,
    enum_sets: &HashMap<String, HashSet<String>>,
    violations: &mut Vec<Violation>,
    null_as_absent: bool,
) {
    // --- Nullable (per-field escape hatch) ---
    // A present `null` on a `nullable` field is accepted outright, with no
    // further type/range/enum/nested checks — matching JSON Schema
    // `anyOf: [{type: ...}, {type: "null"}]`. Presence (the `required`
    // check) already ran in `validate_fields` before we got here, so a
    // required+nullable field that is present as `null` still satisfies
    // `required`; only an *absent* key fails it.
    if field.nullable && value.is_null() {
        return;
    }

    // --- Type check ---
    let type_ok = match &field.field_type {
        FieldType::String => value.is_string(),
        FieldType::Integer => value.is_i64() || value.is_u64(),
        FieldType::Float => value.is_f64() || value.is_i64() || value.is_u64(),
        FieldType::Boolean => value.is_boolean(),
        FieldType::Object => value.is_object(),
        FieldType::Array => value.is_array(),
        FieldType::Any => true,
        // RFC-044: date must be a string; calendar check runs below
        FieldType::Date => value.is_string(),
        FieldType::Timestamp => value.is_string(),
    };

    if !type_ok {
        let expected = field_type_label(&field.field_type);
        let got = json_type_name(value);
        violations.push(Violation {
            field: path.to_string(),
            message: format!(
                "Field '{}' expected type {:?}, got {}",
                path, field.field_type, got
            ),
            kind: ViolationKind::TypeMismatch,
            received: Some(value.clone()),
            expected: Some(expected.clone()),
            suggestion: Some(type_mismatch_suggestion(path, &expected, value)),
        });
        return; // Further checks on the wrong type make no sense
    }

    // --- String-specific checks ---
    if let Some(s) = value.as_str() {
        // Length checks
        if let Some(min_len) = field.min_length {
            if s.len() < min_len {
                violations.push(Violation {
                    field: path.to_string(),
                    message: format!(
                        "Field '{}' length {} is below minimum {}",
                        path,
                        s.len(),
                        min_len
                    ),
                    kind: ViolationKind::LengthViolation,
                    received: Some(value.clone()),
                    expected: Some(format!("string with length >= {min_len}")),
                    suggestion: None,
                });
            }
        }
        if let Some(max_len) = field.max_length {
            if s.len() > max_len {
                violations.push(Violation {
                    field: path.to_string(),
                    message: format!(
                        "Field '{}' length {} exceeds maximum {}",
                        path,
                        s.len(),
                        max_len
                    ),
                    kind: ViolationKind::LengthViolation,
                    received: Some(value.clone()),
                    expected: Some(format!("string with length <= {max_len}")),
                    suggestion: None,
                });
            }
        }

        // Pattern check (uses pre-compiled regex)
        if let Some(re) = pattern_for(patterns, path) {
            if !re.is_match(s) {
                violations.push(Violation {
                    field: path.to_string(),
                    message: format!(
                        "Field '{}' value {:?} does not match required pattern",
                        path, s
                    ),
                    kind: ViolationKind::PatternMismatch,
                    received: Some(value.clone()),
                    expected: Some(format!("match regex /{}/", re.as_str())),
                    suggestion: Some(format!(
                        "Emit '{path}' so it matches the contract regex, or relax the `pattern:` in the YAML if the producer output is intentional."
                    )),
                });
            }
        }

        // ODCS `logicalTypeOptions.format` (string fields only; other
        // formats are metadata). Hand-rolled checks — no regex compile.
        if field.field_type == FieldType::String {
            if let Some(fmt) = field.format.as_deref() {
                if !string_format_ok(fmt, s) {
                    violations.push(Violation {
                        field: path.to_string(),
                        message: format!("Field '{}' value {:?} is not a valid {}", path, s, fmt),
                        kind: ViolationKind::PatternMismatch,
                        received: Some(value.clone()),
                        expected: Some(format!("{fmt} string")),
                        suggestion: Some(format!(
                            "Emit '{path}' as a valid {fmt}, or remove `format:` from the contract."
                        )),
                    });
                }
            }
        }

        // Timestamp fields: RFC 3339 / ISO 8601 date-time.
        if field.field_type == FieldType::Timestamp
            && chrono::DateTime::parse_from_rfc3339(s).is_err()
        {
            violations.push(Violation {
                field: path.to_string(),
                message: format!(
                    "Field '{}' value {:?} is not an RFC 3339 timestamp",
                    path, s
                ),
                kind: ViolationKind::PatternMismatch,
                received: Some(value.clone()),
                expected: Some("RFC 3339 timestamp string, e.g. 2026-10-15T12:00:00Z".into()),
                suggestion: Some(
                    "Emit an ISO 8601 date-time with offset (e.g. 2026-10-15T12:00:00Z).".into(),
                ),
            });
        }

        // RFC-044: calendar validation for date fields
        if field.field_type == FieldType::Date
            && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_err()
        {
            violations.push(Violation {
                field: path.to_string(),
                message: format!(
                    "Field '{}' value {:?} is not a valid calendar date (expected YYYY-MM-DD)",
                    path, s
                ),
                kind: ViolationKind::PatternMismatch,
                received: Some(value.clone()),
                expected: Some("YYYY-MM-DD calendar date string".into()),
                suggestion: Some(
                    "Convert the producer value to a YYYY-MM-DD string (real calendar date). ISO timestamps go in `type: string` fields, not `type: date`."
                        .into(),
                ),
            });
        }
    }

    // --- Numeric range checks ---
    if let Some(n) = numeric_value(value) {
        if let Some(min) = field.min {
            if n < min {
                violations.push(Violation {
                    field: path.to_string(),
                    message: format!("Field '{}' value {} is below minimum {}", path, n, min),
                    kind: ViolationKind::RangeViolation,
                    received: Some(value.clone()),
                    expected: Some(format!(">= {min}")),
                    suggestion: None,
                });
            }
        }
        if let Some(max) = field.max {
            if n > max {
                violations.push(Violation {
                    field: path.to_string(),
                    message: format!("Field '{}' value {} exceeds maximum {}", path, n, max),
                    kind: ViolationKind::RangeViolation,
                    received: Some(value.clone()),
                    expected: Some(format!("<= {max}")),
                    suggestion: None,
                });
            }
        }
    }

    // --- Enum check ---
    if let Some(allowed) = &field.allowed_values {
        if !enum_allows(allowed, value, path, enum_sets) {
            let allowed_str: Vec<String> = allowed.iter().map(|v| v.to_string()).collect();
            let joined = allowed_str.join(", ");
            violations.push(Violation {
                field: path.to_string(),
                message: format!(
                    "Field '{}' value {} not in allowed set: [{}]",
                    path, value, joined
                ),
                kind: ViolationKind::EnumViolation,
                received: Some(value.clone()),
                expected: Some(format!("one of [{joined}]")),
                suggestion: Some(format!(
                    "Emit '{path}' as one of the allowed values, or add the new value to the `enum:` list in contracts/*.yaml if it is a legitimate addition."
                )),
            });
        }
    }

    // --- Recurse into nested objects ---
    if field.field_type == FieldType::Object {
        if let Some(props) = &field.properties {
            validate_fields(
                props,
                value,
                path,
                patterns,
                enum_sets,
                violations,
                null_as_absent,
            );

            // Per-field analogue of `compliance_mode`, scoped to this one
            // nested object (JSON Schema `additionalProperties: false` on a
            // single nested object, not the whole contract).
            if field.strict_object {
                if let Some(obj) = value.as_object() {
                    for key in obj.keys() {
                        if !props.iter().any(|p| &p.name == key) {
                            violations.push(Violation {
                                field: format!("{path}.{key}"),
                                message: format!(
                                    "Field '{path}.{key}' is not declared in the nested object's properties. This object rejects undeclared fields."
                                ),
                                kind: ViolationKind::UndeclaredField,
                                received: obj.get(key).cloned(),
                                expected: None,
                                suggestion: Some(format!(
                                    "Add '{key}' to the nested `properties` under '{path}' in the contract YAML, or stop sending it."
                                )),
                            });
                        }
                    }
                }
            }
        }
    }

    // --- Recurse into array items ---
    if field.field_type == FieldType::Array {
        if let (Some(arr), Some(item_def)) = (value.as_array(), &field.items) {
            for (idx, item) in arr.iter().enumerate() {
                let item_path = format!("{}[{}]", path, idx);
                validate_value(
                    item_def,
                    item,
                    &item_path,
                    patterns,
                    enum_sets,
                    violations,
                    null_as_absent,
                );
            }
        }
    }
}

/// Validate a metric definition against the event.
///
/// Formula-style metrics (no `field`) are skipped at ingestion time —
/// they are informational / for downstream aggregation systems only.
/// Field-bound metrics (with `field` set) are checked against `min`/`max`.
fn validate_metric(metric: &MetricDefinition, event: &Value, violations: &mut Vec<Violation>) {
    // Formula-only metrics have no field — nothing to validate per-event.
    let field_path = match &metric.field {
        Some(f) => f,
        None => return,
    };

    // Only validate if bounds are actually set
    if metric.min.is_none() && metric.max.is_none() {
        return;
    }

    let value = resolve_path(event, field_path);

    let n = match value.and_then(numeric_value) {
        Some(n) => n,
        None => {
            violations.push(Violation {
                field: field_path.clone(),
                message: format!(
                    "Metric '{}' field '{}' is missing or not numeric",
                    metric.name, field_path
                ),
                kind: ViolationKind::MissingRequiredField,
                received: value.cloned(),
                expected: Some("number".into()),
                suggestion: None,
            });
            return;
        }
    };

    if let Some(min) = metric.min {
        if n < min {
            violations.push(Violation {
                field: field_path.clone(),
                message: format!(
                    "Metric '{}' value {} is below minimum {} (field: '{}')",
                    metric.name, n, min, field_path
                ),
                kind: ViolationKind::MetricRangeViolation,
                received: value.cloned(),
                expected: Some(format!(">= {min}")),
                suggestion: None,
            });
        }
    }
    if let Some(max) = metric.max {
        if n > max {
            violations.push(Violation {
                field: field_path.clone(),
                message: format!(
                    "Metric '{}' value {} exceeds maximum {} (field: '{}')",
                    metric.name, n, max, field_path
                ),
                kind: ViolationKind::MetricRangeViolation,
                received: value.cloned(),
                expected: Some(format!("<= {max}")),
                suggestion: None,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Utilities
// ---------------------------------------------------------------------------

/// Resolve a path in a JSON value (e.g. "user.address.zip").
///
/// A literal object key wins, including keys that contain dots or brackets.
/// Otherwise the path is walked as nested objects and numeric `[index]`
/// segments. See [`resolve_indexed`].
fn resolve_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    resolve_indexed(value, path)
}

/// Extract a numeric f64 from any JSON number (int, uint, or float).
fn numeric_value(value: &Value) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    if let Some(n) = value.as_i64() {
        return Some(n as f64);
    }
    if let Some(n) = value.as_u64() {
        return Some(n as f64);
    }
    None
}

/// Human-readable JSON type name for error messages.
/// Fix-it text for a type mismatch. Only names contract settings that exist:
/// a null is accepted by an optional field under `null_as_absent` (RFC-087),
/// and a JSON float maps to `type: number` (there is no `type: null`, and
/// `float` is only an alias).
fn type_mismatch_suggestion(path: &str, expected: &str, value: &Value) -> String {
    let contract_fix = match value {
        Value::Null => {
            "mark the field `required: false` and set `null_as_absent: true` on the contract"
                .to_string()
        }
        Value::Number(n) if n.is_f64() => "update the contract field to `type: number`".to_string(),
        other => format!(
            "update the contract field to `type: {}`",
            json_type_name(other)
        ),
    };
    format!(
        "Change the producer to emit '{path}' as {expected}, or {contract_fix} if the producer is correct."
    )
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Contract-YAML-friendly name for a `FieldType`, used in the `expected` field
/// of a `Violation` so agents don't have to translate `FieldType::Integer` →
/// `"integer"` themselves.
fn field_type_label(ft: &FieldType) -> String {
    match ft {
        FieldType::String => "string".into(),
        FieldType::Integer => "integer".into(),
        FieldType::Float => "number".into(),
        FieldType::Boolean => "boolean".into(),
        FieldType::Object => "object".into(),
        FieldType::Array => "array".into(),
        FieldType::Any => "any".into(),
        FieldType::Date => "date (YYYY-MM-DD)".into(),
        FieldType::Timestamp => "timestamp (RFC 3339, e.g. 2026-10-15T12:00:00Z)".into(),
    }
}

// ---------------------------------------------------------------------------
// Quality rule helpers (per-event)
// ---------------------------------------------------------------------------

/// Walk a field path and return the value at that path, or None.
///
/// Same rules as [`resolve_indexed`]: a literal key wins, then nested objects.
fn get_nested_value<'a>(event: &'a Value, path: &str) -> Option<&'a Value> {
    resolve_indexed(event, path)
}

/// `rule_type: completeness` — field must be present, non-null, non-empty string.
fn check_completeness(rule: &QualityRule, event: &Value, violations: &mut Vec<Violation>) {
    match get_nested_value(event, &rule.field) {
        None | Some(Value::Null) => {
            violations.push(Violation {
                field: rule.field.clone(),
                message: format!(
                    "Quality completeness: field '{}' is absent or null",
                    rule.field
                ),
                kind: ViolationKind::CompletenessViolation,
                received: get_nested_value(event, &rule.field).cloned(),
                expected: Some("non-null value".into()),
                suggestion: None,
            });
        }
        Some(Value::String(s)) if s.is_empty() => {
            violations.push(Violation {
                field: rule.field.clone(),
                message: format!(
                    "Quality completeness: field '{}' is an empty string",
                    rule.field
                ),
                kind: ViolationKind::CompletenessViolation,
                received: Some(Value::String(s.clone())),
                expected: Some("non-empty string".into()),
                suggestion: None,
            });
        }
        _ => {} // present and non-empty — passes
    }
}

/// `rule_type: freshness` — field must be a Unix epoch within `max_age_seconds`.
///
/// Detection heuristic: if the value is > 1_700_000_000_000 it is treated as
/// milliseconds and divided by 1000 first.  This covers both second-precision
/// and millisecond-precision timestamps without requiring a schema annotation.
fn check_freshness(
    rule: &QualityRule,
    event: &Value,
    now: Option<i64>,
    violations: &mut Vec<Violation>,
) {
    let Some(max_age) = rule.max_age_seconds else {
        // No max_age_seconds configured — nothing to check.
        return;
    };
    let Some(val) = get_nested_value(event, &rule.field) else {
        // Field absent — completeness rule handles this; skip here.
        return;
    };

    let ts_secs: Option<i64> = match val {
        // Heuristic: ms epoch if value is larger than ~year 2023 in seconds.
        // Fractional seconds (e.g. Python's time.time()) count too.
        Value::Number(n) => n
            .as_i64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.floor() as i64)
            })
            .map(|v| if v > 1_700_000_000_000 { v / 1000 } else { v }),
        // RFC-118: RFC 3339 date-times (`type: timestamp` fields).
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.timestamp()),
        _ => None,
    };

    let Some(ts) = ts_secs else {
        violations.push(Violation {
            field: rule.field.clone(),
            message: format!(
                "Quality freshness: field '{}' is not a numeric Unix timestamp or an RFC 3339 date-time",
                rule.field
            ),
            kind: ViolationKind::FreshnessViolation,
            received: Some(val.clone()),
            expected: Some(
                "Unix epoch (seconds or milliseconds) or RFC 3339 date-time".into(),
            ),
            suggestion: None,
        });
        return;
    };

    let now_secs = now.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
    });

    let age_secs = now_secs - ts;
    if age_secs < 0 || age_secs > max_age as i64 {
        violations.push(Violation {
            field: rule.field.clone(),
            message: format!(
                "Quality freshness: field '{}' timestamp is {}s old (max {}s)",
                rule.field, age_secs, max_age
            ),
            kind: ViolationKind::FreshnessViolation,
            received: Some(val.clone()),
            expected: Some(format!("timestamp within last {max_age}s")),
            suggestion: None,
        });
    }
}

// ---------------------------------------------------------------------------
// Cross-field rules (RFC-118)
// ---------------------------------------------------------------------------

/// Order two JSON values for a cross-field comparison. Numbers compare
/// numerically. Two strings compare as instants when both parse as RFC 3339,
/// as dates when both parse as `YYYY-MM-DD`, and as text otherwise. Any
/// other pairing has no order.
pub fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    if let (Some(x), Some(y)) = (numeric_value(a), numeric_value(b)) {
        return x.partial_cmp(&y);
    }
    let (Some(x), Some(y)) = (a.as_str(), b.as_str()) else {
        return None;
    };
    let ts = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    let date = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    match ((ts(x), date(x)), (ts(y), date(y))) {
        ((Some(p), _), (Some(q), _)) => Some(p.cmp(&q)),
        ((None, Some(p)), (None, Some(q))) => Some(p.cmp(&q)),
        ((None, None), (None, None)) => Some(x.cmp(y)),
        // One side is a date or timestamp and the other is not: no order.
        _ => None,
    }
}

/// Does `a <op> b` hold? `eq`/`ne` fall back to JSON equality when the
/// values have no order (booleans, mixed types). Ordering operators pass
/// when there is no order: the field's own `type`/format rule reports a
/// mismatched value, so it is not reported twice.
pub fn compare_holds(op: crate::contract::CompareOp, a: &Value, b: &Value) -> bool {
    use crate::contract::CompareOp::*;
    use std::cmp::Ordering::*;
    match (op, compare_values(a, b)) {
        (Eq, Some(o)) => o == Equal,
        (Ne, Some(o)) => o != Equal,
        (Eq, None) => a == b,
        (Ne, None) => a != b,
        (Lt, Some(o)) => o == Less,
        (Lte, Some(o)) => o != Greater,
        (Gt, Some(o)) => o == Greater,
        (Gte, Some(o)) => o != Less,
        (_, None) => true,
    }
}

/// Resolve `path` against `value`.
///
/// A whole-path object key wins, so ODCS column names such as `Rate.x` and
/// `Amount [A]` are literal. When that key is absent, the path is walked as
/// a native nested path (`customer.address.country`, `lines[0].qty`). An
/// index is only `[` + digits + `]`. A bracket that is not an index, such
/// as `[A]`, stays part of the name.
pub fn resolve_indexed<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(value);
    }
    if let Some(found) = value.as_object().and_then(|o| o.get(path)) {
        return Some(found);
    }
    let obj = value.as_object()?;
    let mut best: Option<&str> = None;
    for key in obj.keys() {
        if key.len() >= path.len() || !path.starts_with(key.as_str()) {
            continue;
        }
        let rest = &path[key.len()..];
        if !(rest.starts_with('.') || rest.starts_with('[')) {
            continue;
        }
        if best.map(|b| key.len() > b.len()).unwrap_or(true) {
            best = Some(key.as_str());
        }
    }
    let key = best?;
    let rest = &path[key.len()..];
    descend(obj.get(key)?, rest)
}

fn descend<'a>(value: &'a Value, rest: &str) -> Option<&'a Value> {
    let rest = rest.strip_prefix('.').unwrap_or(rest);
    if rest.is_empty() {
        return Some(value);
    }
    if rest.starts_with('[') {
        let (val, rest) = take_indexes(value, rest)?;
        if rest.is_empty() {
            return Some(val);
        }
        return resolve_indexed(val, rest.strip_prefix('.').unwrap_or(rest));
    }
    resolve_indexed(value, rest)
}

/// Consume one or more leading `[digits]` indexes.
fn take_indexes<'a, 'b>(mut value: &'a Value, mut rest: &'b str) -> Option<(&'a Value, &'b str)> {
    while rest.starts_with('[') {
        let end = rest.find(']')?;
        let inside = &rest[1..end];
        if inside.is_empty() || !inside.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let idx: usize = inside.parse().ok()?;
        value = value.as_array()?.get(idx)?;
        rest = &rest[end + 1..];
    }
    Some((value, rest))
}

/// A cross-field rule with `[]` paths replaced by `[i]`.
pub fn concrete_rule(
    rule: &crate::contract::CrossFieldRule,
    i: usize,
) -> crate::contract::CrossFieldRule {
    let sub = |p: &str| p.replacen("[]", &format!("[{i}]"), 1);
    let mut r = rule.clone();
    r.field = sub(&rule.field);
    r.other = rule.other.as_deref().map(sub);
    if let Some(c) = &mut r.required_if {
        c.field = sub(&c.field);
    }
    r
}

/// Concrete versions of `rule` for `event`: one per array item when the
/// rule has `[]` paths (RFC-118), otherwise the rule itself.
pub fn expand_cross_rule(
    rule: &crate::contract::CrossFieldRule,
    event: &Value,
) -> Vec<crate::contract::CrossFieldRule> {
    match rule.wildcard_array() {
        None => vec![rule.clone()],
        Some(prefix) => {
            let n = resolve_indexed(event, prefix)
                .and_then(|v| v.as_array())
                .map_or(0, |a| a.len());
            (0..n).map(|i| concrete_rule(rule, i)).collect()
        }
    }
}

fn check_cross_field(
    rule: &crate::contract::CrossFieldRule,
    event: &Value,
    violations: &mut Vec<Violation>,
) {
    let label = rule.label();
    for concrete in expand_cross_rule(rule, event) {
        check_concrete_cross_field(&concrete, &label, event, violations);
    }
}

fn check_concrete_cross_field(
    rule: &crate::contract::CrossFieldRule,
    label: &str,
    event: &Value,
    violations: &mut Vec<Violation>,
) {
    let present = |path: &str| resolve_indexed(event, path).filter(|v| !v.is_null());
    if let (Some(op), Some(other)) = (rule.op, &rule.other) {
        let (Some(a), Some(b)) = (present(&rule.field), present(other)) else {
            return; // absent or null: `required` covers presence
        };
        if !compare_holds(op, a, b) {
            violations.push(Violation {
                field: rule.field.clone(),
                message: format!("Cross-field rule '{label}' failed: {} vs {}", a, b),
                kind: ViolationKind::CrossFieldViolation,
                received: Some(a.clone()),
                expected: Some(label.to_string()),
                suggestion: Some(format!(
                    "Emit '{}' so that {label}, or relax the cross_field rule in the contract.",
                    rule.field
                )),
            });
        }
    } else if let Some(cond) = &rule.required_if {
        if resolve_indexed(event, &cond.field) != Some(&cond.equals) {
            return;
        }
        // A present null counts as missing, as for completeness.
        if present(&rule.field).is_none() {
            violations.push(Violation {
                field: rule.field.clone(),
                message: format!(
                    "Cross-field rule '{label}' failed: '{}' is missing",
                    rule.field
                ),
                kind: ViolationKind::CrossFieldViolation,
                received: None,
                expected: Some(label.to_string()),
                suggestion: Some(format!(
                    "Include '{}' whenever '{}' is {}.",
                    rule.field, cond.field, cond.equals
                )),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Quality rule helpers (batch-level)
// ---------------------------------------------------------------------------

/// `rule_type: uniqueness` — detect duplicate values for a field across
/// a batch of events.  Returns a `Vec<(event_index, Violation)>` so the
/// caller can annotate individual event results.
///
/// Only the *second and subsequent* occurrences of a value are flagged;
/// the first occurrence is always clean.
pub fn check_uniqueness_batch(rules: &[QualityRule], events: &[Value]) -> Vec<(usize, Violation)> {
    let mut out = Vec::new();

    let unique_rules: Vec<&QualityRule> = rules
        .iter()
        .filter(|r| r.rule_type == QualityRuleType::Uniqueness)
        .collect();

    if unique_rules.is_empty() {
        return out;
    }

    for rule in unique_rules {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (idx, event) in events.iter().enumerate() {
            let Some(val) = get_nested_value(event, &rule.field) else {
                continue; // absent — completeness rule covers this
            };
            if val.is_null() {
                continue; // null values are not deduplicated
            }
            // Use JSON serialisation as the canonical key so arrays / objects
            // are compared by value, not identity.
            let key = val.to_string();
            if !seen.insert(key.clone()) {
                out.push((
                    idx,
                    Violation {
                        field: rule.field.clone(),
                        message: format!(
                            "Quality uniqueness: duplicate value {:?} for field '{}' in batch",
                            key, rule.field
                        ),
                        kind: ViolationKind::UniquenessViolation,
                        received: Some(val.clone()),
                        expected: Some(format!(
                            "unique value for '{}' within the batch",
                            rule.field
                        )),
                        suggestion: None,
                    },
                ));
            }
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[test]
    fn received_over_1kb_is_shortened_small_values_untouched() {
        let small = json!("abc");
        assert_eq!(super::received_preview(&small), small);

        let long = json!("x".repeat(200_000));
        let preview = super::received_preview(&long);
        let text = preview.as_str().unwrap();
        assert!(text.len() < 400, "preview is {} bytes", text.len());
        assert!(text.ends_with("… (+199744 more characters)"));

        let big_array = json!(vec![1; 2_000]);
        assert!(super::received_preview(&big_array)
            .as_str()
            .unwrap()
            .starts_with("<array of 2000 items"));
    }

    #[test]
    fn declared_top_level_fields_populated_regardless_of_compliance_mode() {
        // `declared_top_level_fields` backs both the compliance-mode
        // undeclared-field check here and the egress leakage guard
        // (`src/egress.rs`), which is independent of `compliance_mode`.
        // It must be populated even when compliance_mode is off.
        let contract = make_simple_contract();
        assert!(!contract.compliance_mode);
        let compiled = CompiledContract::compile(contract).unwrap();
        assert_eq!(
            compiled.declared_top_level_fields,
            compiled
                .contract
                .ontology
                .entities
                .iter()
                .map(|f| f.name.clone())
                .collect::<std::collections::HashSet<_>>()
        );
        assert!(!compiled.declared_top_level_fields.is_empty());
    }

    #[test]
    fn type_mismatch_suggestion_names_real_contract_settings() {
        let s = super::type_mismatch_suggestion("ts", "integer", &json!(1.5));
        assert!(s.contains("`type: number`"), "{s}");
        let s = super::type_mismatch_suggestion("user_id", "string", &Value::Null);
        assert!(
            s.contains("`required: false`") && s.contains("`null_as_absent: true`"),
            "{s}"
        );
        assert!(!s.contains("type: null"), "{s}");
        let s = super::type_mismatch_suggestion("n", "string", &json!(3));
        assert!(s.contains("`type: integer`"), "{s}");
    }

    use super::*;
    use crate::contract::{
        EgressLeakageMode, EnvelopeConfig, FieldDefinition, FieldType, Ontology,
    };
    use serde_json::json;

    fn make_simple_contract() -> Contract {
        Contract {
            version: "1.0".into(),
            name: "test".into(),
            description: None,
            compliance_mode: false,
            ontology: Ontology {
                entities: vec![
                    FieldDefinition {
                        nullable: false,
                        strict_object: false,
                        distribution: None,
                        name: "user_id".into(),
                        field_type: FieldType::String,
                        required: true,
                        pattern: Some(r"^[a-z0-9_]{3,50}$".into()),
                        allowed_values: None,
                        min: None,
                        max: None,
                        min_length: None,
                        max_length: None,
                        properties: None,
                        items: None,
                        transform: None,
                        format: None,
                    },
                    FieldDefinition {
                        nullable: false,
                        strict_object: false,
                        distribution: None,
                        name: "event_type".into(),
                        field_type: FieldType::String,
                        required: true,
                        pattern: None,
                        allowed_values: Some(vec![
                            json!("click"),
                            json!("view"),
                            json!("purchase"),
                        ]),
                        min: None,
                        max: None,
                        min_length: None,
                        max_length: None,
                        properties: None,
                        items: None,
                        transform: None,
                        format: None,
                    },
                    FieldDefinition {
                        nullable: false,
                        strict_object: false,
                        distribution: None,
                        name: "timestamp".into(),
                        field_type: FieldType::Integer,
                        required: true,
                        pattern: None,
                        allowed_values: None,
                        min: Some(0.0),
                        max: None,
                        min_length: None,
                        max_length: None,
                        properties: None,
                        items: None,
                        transform: None,
                        format: None,
                    },
                ],
            },
            egress_leakage_mode: EgressLeakageMode::Off,
            glossary: vec![],
            metrics: vec![],
            quality: vec![],
            envelope: None,
            null_as_absent: false,
            on_fail: crate::contract::OnFailMode::Quarantine,
            on_fail_locked: false,
            quarantine_guard: crate::contract::QuarantineGuardConfig::default(),
            cross_field: Vec::new(),
        }
    }

    #[test]
    fn valid_event_passes() {
        let contract = make_simple_contract();
        let compiled = CompiledContract::compile(contract).unwrap();
        let event = json!({
            "user_id": "alice_01",
            "event_type": "click",
            "timestamp": 1712000000
        });
        let result = validate(&compiled, &event);
        assert!(
            result.passed,
            "Expected pass but got violations: {:?}",
            result.violations
        );
    }

    #[test]
    fn missing_required_field_fails() {
        let contract = make_simple_contract();
        let compiled = CompiledContract::compile(contract).unwrap();
        let event = json!({ "user_id": "alice_01", "event_type": "click" }); // missing timestamp
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::MissingRequiredField));
    }

    // ---- RFC-087: null_as_absent -------------------------------------------

    /// Base contract + one OPTIONAL string field `note`, with the flag toggled.
    fn contract_with_optional(null_as_absent: bool) -> Contract {
        let mut c = make_simple_contract();
        c.null_as_absent = null_as_absent;
        c.ontology.entities.push(FieldDefinition {
            nullable: false,
            strict_object: false,
            distribution: None,
            name: "note".into(),
            field_type: FieldType::String,
            required: false,
            pattern: None,
            allowed_values: None,
            min: None,
            max: None,
            min_length: None,
            max_length: None,
            properties: None,
            items: None,
            transform: None,
            format: None,
        });
        c
    }

    fn valid_base() -> Value {
        json!({ "user_id": "alice_01", "event_type": "click", "timestamp": 1712000000 })
    }

    #[test]
    fn null_on_optional_field_fails_when_strict() {
        // Default behavior: a present `null` is type-checked and fails.
        let compiled = CompiledContract::compile(contract_with_optional(false)).unwrap();
        let mut event = valid_base();
        event["note"] = Value::Null;
        let result = validate(&compiled, &event);
        assert!(
            !result.passed,
            "strict mode should reject null on typed optional"
        );
        assert!(result
            .violations
            .iter()
            .any(|v| v.field == "note" && v.kind == ViolationKind::TypeMismatch));
    }

    #[test]
    fn null_on_optional_field_passes_when_null_as_absent() {
        // Flag on: null == omitted, so the optional field is skipped.
        let compiled = CompiledContract::compile(contract_with_optional(true)).unwrap();
        let mut event = valid_base();
        event["note"] = Value::Null;
        let result = validate(&compiled, &event);
        assert!(
            result.passed,
            "null_as_absent should treat null on an optional field as omitted: {:?}",
            result.violations
        );
    }

    #[test]
    fn null_on_required_field_reports_missing_when_null_as_absent() {
        // Flag on: null == omitted, so a required field reports missing (not a
        // type_mismatch) — consistent "null means not there" semantics.
        let compiled = CompiledContract::compile(contract_with_optional(true)).unwrap();
        let mut event = valid_base();
        event["timestamp"] = Value::Null;
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.field == "timestamp" && v.kind == ViolationKind::MissingRequiredField));
    }

    // ---- per-field `nullable` ------------------------------------------------

    fn contract_with_nullable_required() -> Contract {
        let mut c = make_simple_contract();
        c.ontology.entities.push(FieldDefinition {
            nullable: true,
            strict_object: false,
            distribution: None,
            name: "note".into(),
            field_type: FieldType::String,
            required: true,
            pattern: None,
            allowed_values: None,
            min: None,
            max: None,
            min_length: None,
            max_length: None,
            properties: None,
            items: None,
            transform: None,
            format: None,
        });
        c
    }

    #[test]
    fn nullable_field_accepts_present_null() {
        let compiled = CompiledContract::compile(contract_with_nullable_required()).unwrap();
        let mut event = valid_base();
        event["note"] = Value::Null;
        let result = validate(&compiled, &event);
        assert!(
            result.passed,
            "nullable field should accept a present null: {:?}",
            result.violations
        );
    }

    #[test]
    fn nullable_required_field_still_reports_missing_when_absent() {
        // `nullable` only widens the accepted *value*; a required field must
        // still be present (either with its real type or `null`).
        let compiled = CompiledContract::compile(contract_with_nullable_required()).unwrap();
        let event = valid_base(); // no "note" key at all
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.field == "note" && v.kind == ViolationKind::MissingRequiredField));
    }

    #[test]
    fn non_nullable_field_still_rejects_null() {
        let compiled = CompiledContract::compile(contract_with_optional(false)).unwrap();
        let mut event = valid_base();
        event["note"] = Value::Null;
        let result = validate(&compiled, &event);
        assert!(!result.passed, "non-nullable field must still reject null");
    }

    // ---- per-field `strict_object` -------------------------------------------

    fn contract_with_strict_nested_object() -> Contract {
        let mut c = make_simple_contract();
        c.ontology.entities.push(FieldDefinition {
            nullable: false,
            strict_object: true,
            distribution: None,
            name: "meta".into(),
            field_type: FieldType::Object,
            required: false,
            pattern: None,
            allowed_values: None,
            min: None,
            max: None,
            min_length: None,
            max_length: None,
            properties: Some(vec![FieldDefinition {
                nullable: false,
                strict_object: false,
                distribution: None,
                name: "env".into(),
                field_type: FieldType::String,
                required: true,
                pattern: None,
                allowed_values: None,
                min: None,
                max: None,
                min_length: None,
                max_length: None,
                properties: None,
                items: None,
                transform: None,
                format: None,
            }]),
            items: None,
            transform: None,
            format: None,
        });
        c
    }

    #[test]
    fn strict_object_rejects_undeclared_nested_field() {
        let compiled = CompiledContract::compile(contract_with_strict_nested_object()).unwrap();
        let mut event = valid_base();
        event["meta"] = json!({ "env": "prod", "region": "us-east-1" });
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.field == "meta.region" && v.kind == ViolationKind::UndeclaredField));
    }

    #[test]
    fn strict_object_allows_declared_nested_fields_only() {
        let compiled = CompiledContract::compile(contract_with_strict_nested_object()).unwrap();
        let mut event = valid_base();
        event["meta"] = json!({ "env": "prod" });
        let result = validate(&compiled, &event);
        assert!(result.passed, "{:?}", result.violations);
    }

    #[test]
    fn non_strict_nested_object_allows_extra_fields() {
        let mut contract = contract_with_strict_nested_object();
        contract
            .ontology
            .entities
            .iter_mut()
            .find(|f| f.name == "meta")
            .unwrap()
            .strict_object = false;
        let compiled = CompiledContract::compile(contract).unwrap();
        let mut event = valid_base();
        event["meta"] = json!({ "env": "prod", "region": "us-east-1" });
        let result = validate(&compiled, &event);
        assert!(
            result.passed,
            "non-strict nested object should allow undeclared fields: {:?}",
            result.violations
        );
    }

    #[test]
    fn enum_violation_detected() {
        let contract = make_simple_contract();
        let compiled = CompiledContract::compile(contract).unwrap();
        let event = json!({
            "user_id": "alice_01",
            "event_type": "delete", // not in allowed set
            "timestamp": 1712000000
        });
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::EnumViolation));
    }

    #[test]
    fn pattern_violation_detected() {
        let contract = make_simple_contract();
        let compiled = CompiledContract::compile(contract).unwrap();
        let event = json!({
            "user_id": "Alice 01!!",  // uppercase + spaces not allowed
            "event_type": "click",
            "timestamp": 1712000000
        });
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::PatternMismatch));
    }

    #[test]
    fn range_violation_detected() {
        let contract = make_simple_contract();
        let compiled = CompiledContract::compile(contract).unwrap();
        let event = json!({
            "user_id": "alice_01",
            "event_type": "click",
            "timestamp": -1  // below min=0
        });
        let result = validate(&compiled, &event);
        assert!(!result.passed);
        assert!(result
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::RangeViolation));
    }

    #[test]
    fn non_object_event_fails() {
        let contract = make_simple_contract();
        let compiled = CompiledContract::compile(contract).unwrap();
        let result = validate(&compiled, &json!(["not", "an", "object"]));
        assert!(!result.passed);
    }

    // -------------------------------------------------------------------------
    // RFC-038: envelope batch tests
    // -------------------------------------------------------------------------

    fn make_envelope_cfg(records_path: &str, validate_wrapper: bool) -> EnvelopeConfig {
        EnvelopeConfig {
            records_path: records_path.to_string(),
            validate_wrapper,
        }
    }

    #[test]
    fn envelope_all_valid_passes() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", false);
        let payload = json!({
            "success": true,
            "data": [
                { "user_id": "alice_01", "event_type": "click", "timestamp": 1712000000 },
                { "user_id": "bob_02",   "event_type": "view",  "timestamp": 1712000001 }
            ],
            "pagination": { "page": 1, "limit": 50, "total": 2, "hasMore": false }
        });
        let result = validate_envelope_batch(&compiled, &cfg, &payload);
        assert_eq!(result.passed, 2);
        assert_eq!(result.quarantined, 0);
        assert!(result.violations.is_empty());
    }

    #[test]
    fn envelope_missing_field_quarantines_correct_record() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", false);
        let payload = json!({
            "success": true,
            "data": [
                { "user_id": "alice_01", "event_type": "click", "timestamp": 1712000000 },
                // record index 1: missing required "timestamp"
                { "user_id": "bob_02",   "event_type": "view" }
            ],
            "pagination": { "page": 1, "limit": 50, "total": 2, "hasMore": false }
        });
        let result = validate_envelope_batch(&compiled, &cfg, &payload);
        assert_eq!(result.passed, 1);
        assert_eq!(result.quarantined, 1);
        assert_eq!(result.violations.len(), 1);
        assert_eq!(result.violations[0].record_index, 1);
        assert_eq!(result.violations[0].field, "timestamp");
        assert_eq!(
            result.violations[0].kind,
            ViolationKind::MissingRequiredField
        );
    }

    #[test]
    fn envelope_bad_enum_quarantines_correct_record() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", false);
        let payload = json!({
            "data": [
                // record index 0: event_type not in enum
                { "user_id": "alice_01", "event_type": "delete", "timestamp": 1712000000 }
            ]
        });
        let result = validate_envelope_batch(&compiled, &cfg, &payload);
        assert_eq!(result.quarantined, 1);
        assert_eq!(result.violations[0].record_index, 0);
        assert_eq!(result.violations[0].kind, ViolationKind::EnumViolation);
    }

    #[test]
    fn envelope_missing_records_path_fails() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", false);
        let payload = json!({ "success": true }); // no "data" key
        let result = validate_envelope_batch(&compiled, &cfg, &payload);
        assert_eq!(result.quarantined, 1);
        assert!(result
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::MissingRequiredField && v.field == "data"));
    }

    #[test]
    fn envelope_non_object_payload_fails() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", false);
        let result = validate_envelope_batch(&compiled, &cfg, &json!([1, 2, 3]));
        assert_eq!(result.quarantined, 1);
        assert!(result
            .violations
            .iter()
            .any(|v| v.kind == ViolationKind::TypeMismatch));
    }

    #[test]
    fn envelope_validate_wrapper_catches_missing_success() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", true);
        // Payload missing `success` field
        let payload = json!({
            "data": [
                { "user_id": "alice_01", "event_type": "click", "timestamp": 1712000000 }
            ],
            "pagination": { "page": 1, "limit": 50, "total": 1, "hasMore": false }
        });
        let result = validate_envelope_batch(&compiled, &cfg, &payload);
        assert!(result
            .violations
            .iter()
            .any(|v| v.field == "success" && v.kind == ViolationKind::MissingRequiredField));
    }

    #[test]
    fn envelope_validate_wrapper_catches_bad_pagination() {
        let compiled = CompiledContract::compile(make_simple_contract()).unwrap();
        let cfg = make_envelope_cfg("data", true);
        // `pagination.total` is a string instead of a number
        let payload = json!({
            "success": true,
            "data": [
                { "user_id": "alice_01", "event_type": "click", "timestamp": 1712000000 }
            ],
            "pagination": { "page": 1, "limit": 50, "total": "three", "hasMore": false }
        });
        let result = validate_envelope_batch(&compiled, &cfg, &payload);
        assert!(result
            .violations
            .iter()
            .any(|v| v.field == "pagination.total" && v.kind == ViolationKind::TypeMismatch));
    }

    /// The Python validator mirrors these two calls. Keep the matrix in sync
    /// with `sdks/python/tests/test_validator.py`.
    #[test]
    fn date_and_timestamp_accept_the_same_values_as_chrono() {
        let dates = [
            ("2024-02-29", true),
            ("2000-02-29", true),
            ("2024-01-31", true),
            ("2024-04-30", true),
            ("0000-02-29", true),
            ("0001-01-01", true),
            ("9999-12-31", true),
            ("2024-2-29", true),
            ("2024-02-2", true),
            (" 2024-02-29", true),
            ("+10000-01-01", true),
            ("+262142-12-31", true),
            ("-262143-01-01", true),
            ("2023-02-29", false),
            ("1900-02-29", false),
            ("2024-02-30", false),
            ("2024-04-31", false),
            ("2024-13-01", false),
            ("2024-00-10", false),
            ("2024-01-00", false),
            ("2024-01-01T00:00:00Z", false),
            ("2024/01/01", false),
            ("2024-02-29 ", false),
            ("10000-01-01", false),
            ("+262143-01-01", false),
            ("-262144-01-01", false),
            ("", false),
        ];
        for (value, ok) in dates {
            assert_eq!(
                chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok(),
                ok,
                "date {value:?}"
            );
        }

        let timestamps = [
            ("2024-02-29T12:30:00Z", true),
            ("2024-02-29t12:30:00z", true),
            ("2024-02-29 12:30:00Z", true),
            ("2026-10-15T12:00:00+00:00", true),
            ("2026-10-15T12:00:00-05:00", true),
            ("2026-10-15T12:00:00+05:30", true),
            ("2026-10-15T12:00:00+23:59", true),
            ("2026-10-15T12:00:00-23:59", true),
            ("2024-02-29T23:59:59.999999999Z", true),
            ("2024-02-29T00:00:00.1Z", true),
            ("2024-02-29T00:00:00.1234567890123Z", true),
            ("2000-02-29T00:00:00+00:00", true),
            ("0000-02-29T00:00:00Z", true),
            ("2026-10-15T12:00:00−05:00", true),
            ("2023-02-29T00:00:00Z", false),
            ("1900-02-29T00:00:00Z", false),
            ("2024-02-30T00:00:00Z", false),
            ("2026-10-15T12:00:00", false),
            ("2026-10-15T12:00:00+24:00", false),
            ("2026-10-15T12:00:00-24:00", false),
            ("2026-10-15T12:00:00+05:60", false),
            ("2026-10-15T12:00:00+0530", false),
            ("2026-10-15T12:00:00+5:00", false),
            ("2026-10-15T24:00:00Z", false),
            // Chrono rewrites `:60` to second 59 plus 1e9 nanos, which
            // `from_hms_nano_opt` accepts as a leap second. `:61` does not.
            ("2016-12-31T23:59:60Z", true),
            ("2016-12-31T23:59:60.9Z", true),
            ("2016-12-31T23:59:61Z", false),
            ("2026-10-15T12:00:00.Z", false),
            ("2026-10-15T12:00:00Z ", false),
            ("not-a-timestamp", false),
            ("", false),
        ];
        for (value, ok) in timestamps {
            assert_eq!(
                chrono::DateTime::parse_from_rfc3339(value).is_ok(),
                ok,
                "timestamp {value:?}"
            );
        }
    }

    #[test]
    fn date_and_timestamp_fields_use_pattern_mismatch() {
        let date_yaml = r#"
version: "1.0"
name: "dates"
ontology:
  entities:
    - name: when
      type: date
      required: true
"#;
        let date_cc = CompiledContract::compile(serde_yaml::from_str(date_yaml).unwrap()).unwrap();
        let ok = validate(&date_cc, &json!({"when": "2024-02-29"}));
        assert!(ok.passed, "{:?}", ok.violations);
        let bad = validate(&date_cc, &json!({"when": "2023-02-29"}));
        assert_eq!(bad.violations.len(), 1);
        assert_eq!(bad.violations[0].kind, ViolationKind::PatternMismatch);
        assert_eq!(
            bad.violations[0].message,
            "Field 'when' value \"2023-02-29\" is not a valid calendar date (expected YYYY-MM-DD)"
        );
        let wrong_type = validate(&date_cc, &json!({"when": 20240229}));
        assert_eq!(wrong_type.violations[0].kind, ViolationKind::TypeMismatch);
        assert!(wrong_type.violations[0]
            .message
            .contains("expected type Date"));

        let ts_yaml = r#"
version: "1.0"
name: "times"
ontology:
  entities:
    - name: when
      type: timestamp
      required: true
"#;
        let ts_cc = CompiledContract::compile(serde_yaml::from_str(ts_yaml).unwrap()).unwrap();
        let ok = validate(&ts_cc, &json!({"when": "2026-10-15T12:00:00-05:00"}));
        assert!(ok.passed, "{:?}", ok.violations);
        let bad = validate(&ts_cc, &json!({"when": "2026-10-15T12:00:00"}));
        assert_eq!(bad.violations[0].kind, ViolationKind::PatternMismatch);
        assert_eq!(
            bad.violations[0].message,
            "Field 'when' value \"2026-10-15T12:00:00\" is not an RFC 3339 timestamp"
        );
    }

    // -----------------------------------------------------------------------
    // Enum membership through the compiled string sets
    // -----------------------------------------------------------------------

    /// `n` enum members `v0..v{n-1}` as a YAML flow list, plus `extra`.
    fn enum_list(n: usize, extra: &str) -> String {
        let mut items: Vec<String> = (0..n).map(|i| format!("\"v{i}\"")).collect();
        if !extra.is_empty() {
            items.push(extra.to_string());
        }
        format!("[{}]", items.join(", "))
    }

    fn compile_yaml(yaml: &str) -> CompiledContract {
        CompiledContract::compile(serde_yaml::from_str(yaml).unwrap()).unwrap()
    }

    fn enum_kinds(cc: &CompiledContract, event: Value) -> Vec<(String, ViolationKind)> {
        validate(cc, &event)
            .violations
            .into_iter()
            .map(|v| (v.field, v.kind))
            .collect()
    }

    #[test]
    fn large_enum_uses_set_and_matches_list_semantics() {
        let yaml = format!(
            r#"
version: "1.0"
name: "enums"
ontology:
  entities:
    - name: code
      type: any
      required: false
      enum: {big}
    - name: small
      type: string
      required: false
      enum: {small}
    - name: obj
      type: object
      required: false
      properties:
        - name: inner
          type: string
          required: false
          enum: {big_plain}
    - name: lines
      type: array
      required: false
      items:
        name: line
        type: object
        properties:
          - name: sku
            type: string
            required: false
            enum: {big_plain}
"#,
            big = enum_list(40, "7"),
            small = enum_list(3, ""),
            big_plain = enum_list(40, ""),
        );
        let cc = compile_yaml(&yaml);

        let code_set = cc.enum_string_sets.get("code").expect("large enum indexed");
        assert_eq!(code_set.len(), 40, "only string members are indexed");
        assert!(!cc.enum_string_sets.contains_key("small"));
        assert!(cc.enum_string_sets.contains_key("obj.inner"));
        assert!(cc.enum_string_sets.contains_key("lines[].sku"));

        // Strings: member passes, non-member fails.
        assert!(enum_kinds(&cc, json!({"code": "v39"})).is_empty());
        assert_eq!(
            enum_kinds(&cc, json!({"code": "v40"})),
            vec![("code".into(), ViolationKind::EnumViolation)]
        );
        // Non-strings fall back to the list: number member passes, the
        // string "7" and number 8 do not.
        assert!(enum_kinds(&cc, json!({"code": 7})).is_empty());
        assert_eq!(enum_kinds(&cc, json!({"code": "7"})).len(), 1);
        assert_eq!(enum_kinds(&cc, json!({"code": 8})).len(), 1);
        assert_eq!(enum_kinds(&cc, json!({"code": null})).len(), 1);

        // Small enums keep the list scan with the same results.
        assert!(enum_kinds(&cc, json!({"small": "v2"})).is_empty());
        assert_eq!(enum_kinds(&cc, json!({"small": "v3"})).len(), 1);

        // Nested object and array item paths.
        assert!(enum_kinds(&cc, json!({"obj": {"inner": "v1"}})).is_empty());
        assert_eq!(
            enum_kinds(&cc, json!({"obj": {"inner": "zz"}})),
            vec![("obj.inner".into(), ViolationKind::EnumViolation)]
        );
        assert_eq!(
            enum_kinds(
                &cc,
                json!({"lines": [{"sku": "v0"}, {"sku": "nope"}, {"sku": "v39"}]})
            ),
            vec![("lines[1].sku".into(), ViolationKind::EnumViolation)]
        );

        // Violation text is unchanged (still lists every allowed value).
        let v = &validate(&cc, &json!({"small": "x"})).violations[0];
        assert_eq!(
            v.message,
            "Field 'small' value \"x\" not in allowed set: [\"v0\", \"v1\", \"v2\"]"
        );
    }

    #[test]
    fn enum_sets_skipped_for_path_like_names_and_duplicate_paths() {
        let dotted = format!(
            r#"
version: "1.0"
name: "dotted"
ontology:
  entities:
    - name: "a.b"
      type: string
      required: false
      enum: {big}
"#,
            big = enum_list(40, "")
        );
        let cc = compile_yaml(&dotted);
        assert!(cc.enum_string_sets.is_empty());
        assert!(enum_kinds(&cc, json!({"a.b": "v5"})).is_empty());
        assert_eq!(enum_kinds(&cc, json!({"a.b": "x"})).len(), 1);

        let dup = format!(
            r#"
version: "1.0"
name: "dup"
ontology:
  entities:
    - name: code
      type: string
      required: false
      enum: {first}
    - name: code
      type: string
      required: false
      enum: {second}
"#,
            first = enum_list(40, ""),
            second = enum_list(20, "\"other\"")
        );
        let cc = compile_yaml(&dup);
        assert!(!cc.enum_string_sets.contains_key("code"));
        // Each definition still checks its own list.
        assert_eq!(enum_kinds(&cc, json!({"code": "v30"})).len(), 1);
        assert_eq!(enum_kinds(&cc, json!({"code": "other"})).len(), 1);
        assert!(enum_kinds(&cc, json!({"code": "v3"})).is_empty());
    }

    // Perf: enum checks on large enums over many records. Ignored by
    // default; run with:
    //   cargo test --release --lib -- --ignored --nocapture bench_validate_large_enums
    #[test]
    #[ignore = "manual perf check, see comment"]
    fn bench_validate_large_enums() {
        use std::time::Instant;

        const ENUM_FIELDS: usize = 20;
        const ENUM_LEN: usize = 1_000;
        const RECORD_COUNT: usize = 100_000;

        let members = enum_list(ENUM_LEN, "");
        let mut yaml = String::from("version: \"1.0\"\nname: \"bench\"\nontology:\n  entities:\n");
        for f in 0..ENUM_FIELDS {
            yaml.push_str(&format!(
                "    - name: f{f}\n      type: string\n      required: true\n      enum: {members}\n"
            ));
        }
        let cc = compile_yaml(&yaml);

        let events: Vec<Value> = (0..RECORD_COUNT)
            .map(|r| {
                let mut m = serde_json::Map::new();
                for f in 0..ENUM_FIELDS {
                    m.insert(
                        format!("f{f}"),
                        json!(format!("v{}", (r * 7 + f) % ENUM_LEN)),
                    );
                }
                Value::Object(m)
            })
            .collect();

        for e in events.iter().take(1_000) {
            std::hint::black_box(validate(&cc, e));
        }
        let started = Instant::now();
        let mut passed = 0usize;
        for e in &events {
            passed += validate(&cc, std::hint::black_box(e)).passed as usize;
        }
        let elapsed = started.elapsed();
        assert_eq!(passed, RECORD_COUNT);
        eprintln!(
            "bench_validate_large_enums: enum_fields={ENUM_FIELDS} enum_len={ENUM_LEN} \
             records={RECORD_COUNT} elapsed={elapsed:?} per_record={:?}",
            elapsed / RECORD_COUNT as u32
        );
    }
}
