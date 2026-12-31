//! Contract types — the schema that defines what a valid data event looks like.
//!
//! A DataContractGate contract is composed of three sections:
//!   - `ontology`  — field-level type/constraint definitions
//!   - `glossary`  — human-readable term definitions (business context)
//!   - `metrics`   — numeric KPI / measure definitions with range bounds
//!
//! Contracts are stored as YAML and versioned in Supabase.

use serde::{Deserialize, Serialize};
use std::str::FromStr;

// ---------------------------------------------------------------------------
// Top-level contract
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Envelope config (RFC-038)
// ---------------------------------------------------------------------------

/// Optional envelope unwrapping for API-style batch responses.
///
/// When present, the ingest engine expects the raw payload to be a JSON object
/// containing an array at `records_path` (e.g. `"data"`).  The engine unwraps
/// that array, validates each element against `ontology`, and returns a batch
/// result with per-record violation indices.
///
/// When absent (the default), every inbound payload is treated as a single
/// record — the pre-RFC-038 behaviour.
///
/// Example YAML:
/// ```yaml
/// envelope:
///   records_path: data
///   validate_wrapper: true
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvelopeConfig {
    /// Key in the top-level JSON object that holds the records array.
    /// E.g. `"data"` for MRI MIX API responses.
    pub records_path: String,
    /// When `true`, the engine additionally checks that the wrapper contains
    /// `success: bool` and a `pagination` object with the expected shape
    /// (`page`, `limit`, `total`, `hasMore`).  Defaults to `false`.
    #[serde(default)]
    pub validate_wrapper: bool,
}

/// A versioned semantic contract describing the shape and rules of a data event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contract {
    /// Semver-style version string, e.g. "1.0"
    pub version: String,
    /// Human-readable name for the contract
    pub name: String,
    /// Optional description of what data this contract covers
    /// Accepts a string or an ODCS v3 description object.
    #[serde(default, deserialize_with = "lenient_description")]
    pub description: Option<String>,
    /// RFC-004: when true, events containing fields not declared in
    /// `ontology.entities` are rejected as per-event `UNDECLARED_FIELD`
    /// violations.  Default `false` preserves the pre-RFC-004 behavior
    /// (undeclared fields pass through untouched).
    #[serde(default)]
    pub compliance_mode: bool,
    /// Field-level ontology (structure + constraints). Optional so a contract
    /// that only carries quality rules still parses; ODCS documents are
    /// mapped into this by `odcs::parse_contract_yaml`.
    #[serde(default)]
    pub ontology: Ontology,
    /// Business glossary entries
    #[serde(default)]
    pub glossary: Vec<GlossaryEntry>,
    /// Metric / measure definitions
    #[serde(default)]
    pub metrics: Vec<MetricDefinition>,
    /// Data quality rules — enforced at ingest time.
    /// Completeness, validity, freshness, and uniqueness checks declared here
    /// are evaluated per-event (or per-batch for uniqueness) and produce
    /// structured violations just like ontology checks.
    #[serde(default)]
    pub quality: Vec<QualityRule>,
    /// RFC-030: controls what happens to fields in the outbound payload that
    /// are not declared in `ontology.entities`.
    ///   - `off`   — pass through untouched (backwards-compatible default).
    ///   - `strip` — remove from response; record in per-record outcome.
    ///   - `fail`  — treat as a violation, subject to the RFC-029 disposition
    ///     (`block` / `fail` / `tag`). Field is stripped even on `tag`.
    #[serde(default)]
    pub egress_leakage_mode: EgressLeakageMode,
    /// RFC-038: optional envelope unwrapping for API-style batch responses.
    /// When present, the ingest engine expects `{ <records_path>: [...], ... }`
    /// and validates the inner array element-by-element.
    /// When absent, each inbound payload is validated as a single record.
    #[serde(default)]
    pub envelope: Option<EnvelopeConfig>,
    /// RFC-087: treat a JSON `null` as if the key were omitted. Default `false`
    /// keeps the strict behavior (a present `null` is type-checked and fails a
    /// typed optional field). When `true`, `"field": null` is handled exactly
    /// like an absent key — optional fields skip validation, required fields
    /// report `missing_required_field`. Real-world producers often emit `null`
    /// for sparse optional columns; this is the opt-in escape hatch.
    #[serde(default)]
    pub null_as_absent: bool,
    /// What to do with a record that fails validation.
    /// `quarantine` (default) stores it for review. `drop` counts it and
    /// writes neither a quarantine row nor an audit row.
    #[serde(default, skip_serializing_if = "is_default_on_fail")]
    pub on_fail: OnFailMode,
    /// When true, a request cannot override `on_fail`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_fail_locked: bool,
    /// Optional safety cap. Omitted means the cap is unset: watch-only and
    /// no thresholds, so it does not change failure handling.
    #[serde(default, skip_serializing_if = "QuarantineGuardConfig::is_unset")]
    pub quarantine_guard: QuarantineGuardConfig,
    /// RFC-118: rules that relate two fields of the same record
    /// (`end_date` >= `start_date`, `refund_reason` required when
    /// `status` is `refunded`). Omitted means none, so contracts written
    /// before RFC-118 parse and validate exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_field: Vec<CrossFieldRule>,
}

// ---------------------------------------------------------------------------
// Cross-field rules (RFC-118)
// ---------------------------------------------------------------------------

/// One rule relating two fields of a record. Exactly one form is allowed:
///
/// ```yaml
/// cross_field:
///   - field: end_date        # compare: field <op> other
///     op: gte
///     other: start_date
///   - field: refund_reason   # conditional required
///     required_if: { field: status, equals: refunded }
/// ```
///
/// Comparisons skip when either side is absent or null (`required` covers
/// presence). Numbers compare numerically; strings that both parse as RFC
/// 3339 timestamps, or both as `YYYY-MM-DD` dates, compare as points in
/// time; other strings compare as text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossFieldRule {
    /// Field path the rule is about (dot notation).
    pub field: String,
    /// Comparison operator. Requires `other`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<CompareOp>,
    /// Field path compared against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
    /// `field` must be present and non-null when this condition holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_if: Option<FieldCondition>,
    /// Human-readable description (informational).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompareOp {
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
    Ne,
}

impl CompareOp {
    pub fn as_str(self) -> &'static str {
        match self {
            CompareOp::Lt => "lt",
            CompareOp::Lte => "lte",
            CompareOp::Gt => "gt",
            CompareOp::Gte => "gte",
            CompareOp::Eq => "eq",
            CompareOp::Ne => "ne",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            CompareOp::Lt => "<",
            CompareOp::Lte => "<=",
            CompareOp::Gt => ">",
            CompareOp::Gte => ">=",
            CompareOp::Eq => "==",
            CompareOp::Ne => "!=",
        }
    }
}

/// `field` holds exactly `equals` (JSON equality).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldCondition {
    pub field: String,
    pub equals: serde_json::Value,
}

impl CrossFieldRule {
    /// Short label used in violation messages and synthetic-data labels,
    /// e.g. `end_date >= start_date` or `refund_reason required if status == "refunded"`.
    pub fn label(&self) -> String {
        match (&self.op, &self.other, &self.required_if) {
            (Some(op), Some(other), None) => format!("{} {} {}", self.field, op.symbol(), other),
            (None, None, Some(c)) => {
                format!("{} required if {} == {}", self.field, c.field, c.equals)
            }
            _ => format!("{} (malformed cross_field rule)", self.field),
        }
    }

    /// Every path the rule reads.
    fn paths(&self) -> Vec<&str> {
        let mut v = vec![self.field.as_str()];
        if let Some(o) = &self.other {
            v.push(o);
        }
        if let Some(c) = &self.required_if {
            v.push(&c.field);
        }
        v
    }

    /// The array path before `[]` when the rule applies per array item
    /// (`lines[].qty <= max_qty` gives `lines`). `None` for plain rules.
    pub fn wildcard_array(&self) -> Option<&str> {
        self.paths()
            .into_iter()
            .find_map(|p| p.find("[]").map(|i| &p[..i]))
    }

    /// Compile-time shape check: exactly one of `op` + `other`, or
    /// `required_if`; and at most one `[]`, on a single shared array.
    pub fn check_shape(&self) -> Result<(), String> {
        let prefix = self.wildcard_array();
        for p in self.paths() {
            let n = p.matches("[]").count();
            if n > 1 {
                return Err(format!(
                    "cross_field path '{p}' has more than one `[]`; only one array level is supported"
                ));
            }
            if n == 1 && p.find("[]").map(|i| &p[..i]) != prefix {
                return Err(format!(
                    "cross_field rule on '{}' uses `[]` on two different arrays; per-item rules must stay inside one array",
                    self.field
                ));
            }
        }
        match (&self.op, &self.other, &self.required_if) {
            (Some(_), Some(o), None) if !o.is_empty() && !self.field.is_empty() => Ok(()),
            (None, None, Some(c)) if !c.field.is_empty() && !self.field.is_empty() => Ok(()),
            _ => Err(format!(
                "cross_field rule on '{}' must set either `op` and `other`, or `required_if`, and not both",
                self.field
            )),
        }
    }
}

fn is_default_on_fail(mode: &OnFailMode) -> bool {
    *mode == OnFailMode::Quarantine
}

fn is_false(value: &bool) -> bool {
    !*value
}

// ---------------------------------------------------------------------------
// Ontology (field definitions)
// ---------------------------------------------------------------------------

/// The structural schema — a list of field (entity) definitions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ontology {
    #[serde(default)]
    pub entities: Vec<FieldDefinition>,
}

/// `description` as a string, or the ODCS v3 object form
/// (`purpose`, then `usage`, then `limitations`). Other shapes read as absent.
fn lenient_description<'de, D>(d: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_yaml::Value::deserialize(d)?;
    Ok(match v {
        serde_yaml::Value::String(s) => Some(s),
        serde_yaml::Value::Mapping(m) => ["purpose", "usage", "limitations"]
            .iter()
            .find_map(|k| m.get(*k).and_then(|v| v.as_str()))
            .map(String::from),
        _ => None,
    })
}

/// Defines a single field (entity attribute) inside a data event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDefinition {
    /// Field name as it appears in the JSON event
    pub name: String,
    /// Expected value type
    #[serde(rename = "type")]
    pub field_type: FieldType,
    /// Whether this field must be present in every event
    #[serde(default = "default_true")]
    pub required: bool,
    /// Optional regex pattern the string value must match
    #[serde(default)]
    pub pattern: Option<String>,
    /// Optional allowed value set (for strings / integers)
    #[serde(rename = "enum", default)]
    pub allowed_values: Option<Vec<serde_json::Value>>,
    /// Minimum numeric value (inclusive); applies to integer / float
    #[serde(default)]
    pub min: Option<f64>,
    /// Maximum numeric value (inclusive); applies to integer / float
    #[serde(default)]
    pub max: Option<f64>,
    /// Minimum string length (for string fields)
    #[serde(default)]
    pub min_length: Option<usize>,
    /// Maximum string length (for string fields)
    #[serde(default)]
    pub max_length: Option<usize>,
    /// Nested field definitions when field_type == Object
    #[serde(default)]
    pub properties: Option<Vec<FieldDefinition>>,
    /// For Array fields — element type constraints
    #[serde(default)]
    pub items: Option<Box<FieldDefinition>>,
    /// RFC-004: optional PII transform applied AFTER validation.  Only
    /// supported on `FieldType::String` — a non-string field with a
    /// transform declared is a compile-time error at contract load.
    #[serde(default)]
    pub transform: Option<Transform>,
    /// Optional string format (ODCS `logicalTypeOptions.format`).  Enforced
    /// for `email`, `uuid`, and `uri`/`url` on string values; other formats
    /// are carried as metadata only.  Omitted from YAML when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Synthetic-data hint for integer / number fields (RFC-117). Only
    /// `synth` reads it: validation ignores it. Omitted from YAML when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution: Option<Distribution>,
    /// When `true`, a JSON `null` is accepted for this field regardless of
    /// `field_type` — the per-field analogue of JSON Schema
    /// `anyOf: [{type: ...}, {type: "null"}]` / `type: [..., "null"]`. A
    /// `null` on a `required` field still counts as present (use `required:
    /// false` to allow omission too). Default `false` preserves the
    /// pre-existing behavior where a typed field rejects `null`. Omitted
    /// from YAML when unset so older contracts are unaffected.
    #[serde(default, skip_serializing_if = "is_false")]
    pub nullable: bool,
    /// When `true` and `field_type == Object`, reject any key on this nested
    /// object that is not declared in `properties` — the per-field
    /// analogue of JSON Schema `additionalProperties: false` on a nested
    /// object. Unlike the contract-wide `compliance_mode` (which only
    /// checks top-level keys), this lets a single nested object be closed
    /// while siblings stay open. Default `false`. Omitted from YAML when
    /// unset.
    #[serde(default, skip_serializing_if = "is_false")]
    pub strict_object: bool,
}

/// How `synth` draws values for a numeric field. Values are always kept
/// inside the field's `min` / `max` (draws outside are redrawn), and an
/// `enum` on the field wins over the hint.
///
/// YAML forms: `distribution: uniform`, or a map such as
/// `{type: normal, mean: 50, sd: 10}`, `{type: lognormal, mean: 3, sd: 0.5}`
/// or `{type: exponential, rate: 0.1}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Distribution {
    /// Evenly between `min` and `max` (the default when no hint is given).
    Uniform,
    /// Bell curve with the given mean and standard deviation.
    Normal { mean: f64, sd: f64 },
    /// `exp(N(mean, sd))`: `mean` and `sd` describe the underlying normal,
    /// not the resulting values (the NumPy / R convention). Right-skewed.
    Lognormal { mean: f64, sd: f64 },
    /// `min + Exp(rate)` (from 0 when there is no `min`); the mean spread
    /// above the start is `1 / rate`. Right-skewed.
    Exponential { rate: f64 },
}

impl Distribution {
    /// The `type` name, for messages.
    pub fn name(&self) -> &'static str {
        match self {
            Distribution::Uniform => "uniform",
            Distribution::Normal { .. } => "normal",
            Distribution::Lognormal { .. } => "lognormal",
            Distribution::Exponential { .. } => "exponential",
        }
    }

    /// Names accepted for `type`.
    const KINDS: &'static str = "uniform, normal, lognormal, exponential";

    /// Build from a parsed YAML/JSON value, with a message naming the problem.
    pub fn from_value(v: &serde_yaml::Value) -> Result<Self, String> {
        use serde_yaml::Value;
        let (kind, map) = match v {
            Value::String(s) => (s.clone(), None),
            Value::Mapping(m) => {
                let kind = m
                    .get("type")
                    .or_else(|| m.get("kind"))
                    .and_then(|k| k.as_str())
                    .ok_or_else(|| format!("distribution needs a `type` ({})", Self::KINDS))?
                    .to_string();
                (kind, Some(m))
            }
            _ => {
                return Err(format!(
                    "distribution must be a name or a map with a `type` ({})",
                    Self::KINDS
                ))
            }
        };
        let kind = kind.to_ascii_lowercase();
        let num = |key: &str| -> Result<f64, String> {
            map.and_then(|m| m.get(key))
                .and_then(|v| v.as_f64())
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("distribution {kind} needs a numeric `{key}`"))
        };
        let allowed: &[&str] = match kind.as_str() {
            "uniform" => &[],
            "normal" | "lognormal" => &["mean", "sd"],
            "exponential" => &["rate"],
            other => {
                return Err(format!(
                    "unknown distribution type {other:?}; use one of: {}",
                    Self::KINDS
                ))
            }
        };
        if let Some(m) = map {
            for key in m.keys().filter_map(|k| k.as_str()) {
                if key != "type" && key != "kind" && !allowed.contains(&key) {
                    return Err(format!("distribution {kind} does not take `{key}`"));
                }
            }
        }
        let d = match kind.as_str() {
            "uniform" => Distribution::Uniform,
            "normal" => Distribution::Normal {
                mean: num("mean")?,
                sd: num("sd")?,
            },
            "lognormal" => Distribution::Lognormal {
                mean: num("mean")?,
                sd: num("sd")?,
            },
            _ => Distribution::Exponential { rate: num("rate")? },
        };
        match &d {
            Distribution::Normal { sd, .. } | Distribution::Lognormal { sd, .. } if *sd <= 0.0 => {
                Err(format!(
                    "distribution {kind} needs sd greater than 0, got {sd}"
                ))
            }
            Distribution::Exponential { rate } if *rate <= 0.0 => Err(format!(
                "distribution exponential needs rate greater than 0, got {rate}"
            )),
            _ => Ok(d),
        }
    }
}

impl<'de> Deserialize<'de> for Distribution {
    fn deserialize<D>(d: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let v = serde_yaml::Value::deserialize(d)?;
        Distribution::from_value(&v).map_err(serde::de::Error::custom)
    }
}

/// Supported field types inside a contract ontology.
///
/// `"number"` is accepted as an alias for `"float"` to match common data-contract
/// conventions (the canonical CLAUDE.md example uses `type: number`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    String,
    Integer,
    /// `"float"` or `"number"` — both accepted during deserialization.
    #[serde(alias = "number")]
    Float,
    Boolean,
    Object,
    Array,
    /// Field may hold any JSON value (use sparingly — weakens contract)
    Any,
    /// RFC-044: calendar-aware date. Value must be a JSON string in YYYY-MM-DD
    /// format and must represent a real calendar date (e.g. month ≤ 12).
    /// Maps to ODCS `logicalType: date`.
    Date,
    /// Point in time. Value must be an RFC 3339 / ISO 8601 date-time string
    /// (e.g. `2026-10-15T12:00:00Z`). Maps to ODCS `logicalType: timestamp`;
    /// a `format` is carried as metadata.
    Timestamp,
}

fn default_true() -> bool {
    true
}

// ---------------------------------------------------------------------------
// PII transforms (RFC-004)
// ---------------------------------------------------------------------------

/// A PII transform declaration attached to a single string-typed field.
///
/// Runs in the ingest pipeline AFTER validation and BEFORE storage/forward.
/// Raw values reach the validator; the transformed form is what lands on
/// disk and in downstream systems.  See RFC-004 for the full pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transform {
    /// Which transform to apply.
    pub kind: TransformKind,
    /// Mask style — required for `kind: mask`, ignored otherwise.  Defaults
    /// to `Opaque` when omitted on a mask transform.
    #[serde(default)]
    pub style: Option<MaskStyle>,
}

/// The four transform kinds supported in v1.  No stacking: each field gets
/// at most one transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransformKind {
    /// Replace with a sentinel.  See `MaskStyle` for exact behavior.
    Mask,
    /// Deterministic HMAC-SHA256 keyed on the per-contract `pii_salt`.
    /// Output is `"hmac-sha256:<hex>"`.  Same input → same output on the
    /// same contract, so analytics joins on hashed keys work forever.
    Hash,
    /// Remove the field from the payload entirely.
    Drop,
    /// Replace with the literal sentinel string `"<REDACTED>"`.
    Redact,
}

impl TransformKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransformKind::Mask => "mask",
            TransformKind::Hash => "hash",
            TransformKind::Drop => "drop",
            TransformKind::Redact => "redact",
        }
    }
}

/// Sub-setting for `TransformKind::Mask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskStyle {
    /// Replace entire value with the fixed sentinel `"****"` — length
    /// doesn't leak.  Default when `style` is omitted on a mask transform.
    #[default]
    Opaque,
    /// Preserve length + character class per position (digit → digit,
    /// letter → letter of same case, symbols pass through), shuffled
    /// deterministically per (contract salt, field name).  Not reversible,
    /// not a formal FPE scheme — see RFC-004 non-goals.
    FormatPreserving,
}

impl MaskStyle {
    pub fn as_str(&self) -> &'static str {
        match self {
            MaskStyle::Opaque => "opaque",
            MaskStyle::FormatPreserving => "format_preserving",
        }
    }
}

// ---------------------------------------------------------------------------
// Egress leakage mode (RFC-030)
// ---------------------------------------------------------------------------

/// What the egress guard does when an outbound payload contains a field that
/// is not declared in `ontology.entities`.
///
/// The mode is version-level: one contract version may want strict egress
/// (`fail`) while another stays permissive (`off`) during migration.  The
/// three-way split is intentional — ingest `compliance_mode` is a boolean
/// (strip-for-storage), but egress needs to distinguish "silently strip"
/// from "surface as a violation" because silent stripping can hide real
/// producer bugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressLeakageMode {
    /// Pass undeclared fields through untouched.  Backwards-compatible default.
    #[default]
    Off,
    /// Remove undeclared fields from the response.  Records the stripped field
    /// names in the per-record egress outcome.
    Strip,
    /// Treat each undeclared field as a `LeakageViolation`.  The record is
    /// subject to the RFC-029 disposition (`block` / `fail` / `tag`).
    /// Undeclared fields are stripped from the response even when the record
    /// passes through (e.g. under `tag` disposition).
    Fail,
}

impl EgressLeakageMode {
    pub fn as_str(self) -> &'static str {
        match self {
            EgressLeakageMode::Off => "off",
            EgressLeakageMode::Strip => "strip",
            EgressLeakageMode::Fail => "fail",
        }
    }
}

impl FromStr for EgressLeakageMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "off" => Ok(Self::Off),
            "strip" => Ok(Self::Strip),
            "fail" => Ok(Self::Fail),
            _ => Err(format!("invalid EgressLeakageMode: {s:?}")),
        }
    }
}

// ---------------------------------------------------------------------------
// On-fail mode
// ---------------------------------------------------------------------------

/// What happens to a record that fails validation.
///
/// `quarantine` is the default on every plan, including AISchemaGate egress.
/// `drop` counts the failure and stores neither the record nor an audit row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnFailMode {
    #[default]
    Quarantine,
    Drop,
}

impl OnFailMode {
    pub fn as_str(self) -> &'static str {
        match self {
            OnFailMode::Quarantine => "quarantine",
            OnFailMode::Drop => "drop",
        }
    }
}

impl FromStr for OnFailMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "quarantine" => Ok(Self::Quarantine),
            "drop" => Ok(Self::Drop),
            _ => Err(format!("invalid on_fail: {s:?}")),
        }
    }
}

/// Where the effective on-fail mode came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnFailSource {
    Request,
    Contract,
    Default,
    AutoTrip,
    /// The Free quarantine cap is full. The batch is counted and not stored.
    PlanCap,
}

impl OnFailSource {
    pub fn as_str(self) -> &'static str {
        match self {
            OnFailSource::Request => "request",
            OnFailSource::Contract => "contract",
            OnFailSource::Default => "default",
            OnFailSource::AutoTrip => "auto_trip",
            OnFailSource::PlanCap => "plan_cap",
        }
    }
}

/// Which safety cap produced a trip or a would-trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardScope {
    Account,
    Contract,
}

impl GuardScope {
    pub fn as_str(self) -> &'static str {
        match self {
            GuardScope::Account => "account",
            GuardScope::Contract => "contract",
        }
    }
}

/// Safety cap for quarantine volume.
///
/// `enforce` defaults to false: crossing a threshold records a would-trip
/// and does not change on-fail mode. Thresholds are optional. An unset
/// threshold is not a limit. This struct does not carry a recommended number.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct QuarantineGuardConfig {
    #[serde(default)]
    pub enforce: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_minute: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_hour: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_minutes: Option<u32>,
    /// Opt-in metadata samples for dropped records. Default off.
    /// Samples hold failure reasons only, never record contents.
    #[serde(default)]
    pub sample_drops: bool,
}

impl QuarantineGuardConfig {
    pub fn is_unset(&self) -> bool {
        !self.enforce
            && self.max_per_minute.is_none()
            && self.max_per_hour.is_none()
            && self.cooldown_minutes.is_none()
            && !self.sample_drops
    }

    /// True when at least one positive threshold is set.
    /// Zero is ignored so a bad value cannot trip on an empty batch.
    pub fn configured(&self) -> bool {
        self.max_per_minute.is_some_and(|n| n > 0) || self.max_per_hour.is_some_and(|n| n > 0)
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(0) = self.max_per_minute {
            return Err("max_per_minute must be at least 1 when set".into());
        }
        if let Some(0) = self.max_per_hour {
            return Err("max_per_hour must be at least 1 when set".into());
        }
        if let Some(0) = self.cooldown_minutes {
            return Err("cooldown_minutes must be at least 1 when set".into());
        }
        Ok(())
    }
}

/// Live contract override stored on `contracts.fail_policy`.
/// When present it replaces the version document's on-fail settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailPolicyOverride {
    pub on_fail: OnFailMode,
    #[serde(default)]
    pub on_fail_locked: bool,
    #[serde(default)]
    pub quarantine_guard: QuarantineGuardConfig,
}

// ---------------------------------------------------------------------------
// Glossary
// ---------------------------------------------------------------------------

/// A single term definition in the business glossary.
///
/// Accepts two naming conventions for maximum YAML compatibility:
///   - Canonical:  `field` / `description` / `constraints`
///   - Legacy/alt: `term`  / `definition`  / `constraints`
///
/// Both forms are accepted during deserialization; serialization always
/// uses the canonical names (`field`, `description`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryEntry {
    /// The event field name this entry documents.
    /// Also accepted as `"term"` in YAML for compatibility with common contract editors.
    #[serde(alias = "term")]
    pub field: String,
    /// Human-readable description of the field's meaning.
    /// Also accepted as `"definition"` in YAML.
    #[serde(alias = "definition")]
    pub description: String,
    /// Optional natural-language constraint statement (informational only)
    #[serde(default)]
    pub constraints: Option<String>,
    /// Optional list of alternate names / synonyms for documentation (informational only).
    /// Not used for validation — stored for reference.
    #[serde(default)]
    pub synonyms: Option<Vec<String>>,
}

// ---------------------------------------------------------------------------
// Metric definitions
// ---------------------------------------------------------------------------

/// Defines a numeric KPI / measure associated with a contract.
///
/// Two styles are supported:
///
/// 1. **Field-bound metric** — validates a single event field stays within
///    optional `min`/`max` bounds:
///    ```yaml
///    - name: latency_ms
///      field: latency
///      type: float
///      max: 500
///    ```
///
/// 2. **Formula metric** — records the formula string for documentation /
///    downstream aggregation systems. DataContractGate does not evaluate the
///    formula at ingestion time; it is stored for reference:
///    ```yaml
///    - name: total_revenue
///      formula: "sum(amount) where event_type = 'purchase'"
///    ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricDefinition {
    /// Metric name (used in violation messages and dashboards)
    pub name: String,
    /// JSON field path for field-bound metrics (dot-separated, e.g. "user.score")
    #[serde(default)]
    pub field: Option<String>,
    /// Expected numeric type for field-bound metrics
    #[serde(rename = "type", default)]
    pub metric_type: Option<MetricType>,
    /// Formula string for aggregate / formula-style metrics (informational)
    #[serde(default)]
    pub formula: Option<String>,
    /// Inclusive lower bound — only applies when `field` is set
    #[serde(default)]
    pub min: Option<f64>,
    /// Inclusive upper bound — only applies when `field` is set
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetricType {
    Integer,
    Float,
}

// ---------------------------------------------------------------------------
// Data quality rules
// ---------------------------------------------------------------------------

/// A single data-quality rule evaluated at ingest time.
///
/// Quality rules are a superset of ontology-level constraints: they add
/// *semantic* checks (freshness, uniqueness) and make *explicit* the
/// completeness and validity expectations that ontology constraints only
/// imply.  Violations are reported with the same `Violation` struct as
/// ontology checks and included in the overall `ValidationResult`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityRule {
    /// Field path to check (dot-notation, e.g. `"user.id"`).
    pub field: String,
    /// Which check to apply.
    #[serde(rename = "type")]
    pub rule_type: QualityRuleType,
    /// Human-readable description (informational; included in ODCS export).
    #[serde(default)]
    pub description: Option<String>,
    // ── Freshness params ───────────────────────────────────────────────────
    /// Maximum age of a timestamp value, in seconds.  The field may hold a
    /// Unix epoch (integer or float seconds, or milliseconds detected by
    /// magnitude) or an RFC 3339 date-time string (RFC-118 v1.2).
    /// Only used when `rule_type == Freshness`.
    #[serde(default)]
    pub max_age_seconds: Option<u64>,
    // ── Uniqueness params ──────────────────────────────────────────────────
    /// Scope for uniqueness deduplication.  Only `"batch"` is supported today.
    /// Only used when `rule_type == Uniqueness`.
    #[serde(default)]
    pub scope: Option<UniqueScope>,
    // ── Validity threshold ─────────────────────────────────────────────────
    /// Fraction of events in a batch that must pass this rule (0.0 – 1.0).
    /// Useful for validity and completeness rules where a small tail of
    /// missing/malformed values is acceptable in practice.  Default `1.0`
    /// (all events must pass).  Per-event violations are still reported
    /// even when the threshold is not exceeded — this controls whether the
    /// *batch* is considered failed.  `null` means strict (= 1.0).
    #[serde(default)]
    pub threshold: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityRuleType {
    /// Field must be present, non-null, and (for strings) non-empty.
    Completeness,
    /// Field value must satisfy the ontology-declared constraints (pattern,
    /// enum, min/max range, length).  This is an explicit overlay on top of
    /// ontology validation — violations are also reported via the standard
    /// ontology check path, but this rule makes the *intent* explicit and
    /// participates in the quality-coverage conformance score.
    Validity,
    /// Field must hold a timestamp (Unix epoch or RFC 3339 string) no older
    /// than `max_age_seconds` relative to the ingest wall-clock time.  Detects stale / replayed events.
    Freshness,
    /// Field value must be unique across all events in the same ingest batch.
    /// Detects duplicate events before they land in downstream sinks.
    Uniqueness,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UniqueScope {
    /// Deduplicate within the current ingest batch only.  Cross-batch
    /// deduplication requires an external store (not yet supported).
    #[default]
    Batch,
}

// ---------------------------------------------------------------------------
// DB row types — identity vs version split (RFC-002)
// ---------------------------------------------------------------------------

/// State machine for `contract_versions.state`.
///
/// Strict, forward-only transitions: `draft → stable → deprecated`.  No
/// other moves are legal, in either direction, ever.  The Postgres trigger
/// `contract_versions_frozen` enforces this at the storage layer as a
/// belt-and-braces check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionState {
    Draft,
    Stable,
    Deprecated,
}

impl VersionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            VersionState::Draft => "draft",
            VersionState::Stable => "stable",
            VersionState::Deprecated => "deprecated",
        }
    }
}

/// Parsing is intentionally case-sensitive: DB enum values and YAML are always
/// lowercase, and accepting "DRAFT" would mask producer bugs that we'd rather
/// surface loudly.  See the `version_state_parse_*` tests in `src/tests.rs`.
impl FromStr for VersionState {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "draft" => Ok(Self::Draft),
            "stable" => Ok(Self::Stable),
            "deprecated" => Ok(Self::Deprecated),
            _ => Err(format!("invalid VersionState: {s:?}")),
        }
    }
}

/// Resolution policy for unpinned ingest traffic on a given contract.
///
/// See RFC-002 §2b.
///   - `Strict`   — validate against latest-stable only; fail-closed.
///   - `Fallback` — on failure, retry against other stables in `promoted_at
///     DESC` order, first-pass-wins.  `contract_version` on the resulting
///     audit row always records the version that actually matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiStableResolution {
    #[default]
    Strict,
    Fallback,
}

impl MultiStableResolution {
    pub fn as_str(&self) -> &'static str {
        match self {
            MultiStableResolution::Strict => "strict",
            MultiStableResolution::Fallback => "fallback",
        }
    }
}

impl FromStr for MultiStableResolution {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "strict" => Ok(Self::Strict),
            "fallback" => Ok(Self::Fallback),
            _ => Err(format!("invalid MultiStableResolution: {s:?}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Import provenance (ODCS import tracking)
// ---------------------------------------------------------------------------

/// Where a contract version originated.
///
/// Used to track ODCS import fidelity and to gate promotion on human review
/// when a stripped ODCS document (no `x-contractgate-*` extensions) was
/// imported — validation constraints and PII transforms may not have been
/// fully recoverable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSource {
    /// Created natively in DataContractGate (default).
    #[default]
    Native,
    /// Imported from an ODCS document with `x-contractgate-*` extensions —
    /// full round-trip fidelity preserved.
    Odcs,
    /// Imported from an ODCS document without `x-contractgate-*` extensions.
    /// Validation constraints, PII transforms, glossary, and metrics may be
    /// partially or fully unrecoverable.  `requires_review` is set to `true`
    /// and promotion to stable is blocked until explicitly cleared.
    OdcsStripped,
    /// Imported from a published contract reference (RFC-032).  Provenance
    /// (publication ref, import mode, imported_at) is recorded on the
    /// `contracts` row.
    Publication,
}

impl ImportSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ImportSource::Native => "native",
            ImportSource::Odcs => "odcs",
            ImportSource::OdcsStripped => "odcs_stripped",
            ImportSource::Publication => "publication",
        }
    }
}

impl FromStr for ImportSource {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "native" => Ok(Self::Native),
            "odcs" => Ok(Self::Odcs),
            "odcs_stripped" => Ok(Self::OdcsStripped),
            "publication" => Ok(Self::Publication),
            _ => Err(format!("invalid ImportSource: {s:?}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Publication types (RFC-032)
// ---------------------------------------------------------------------------

/// Visibility level for a published contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PublicationVisibility {
    /// Anyone with the publication ref can fetch it.
    Public,
    /// Requires both the ref and an unguessable link token.
    Link,
    /// Only orgs explicitly granted access (wired up by RFC-033).
    Org,
}

impl PublicationVisibility {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Link => "link",
            Self::Org => "org",
        }
    }
}

impl FromStr for PublicationVisibility {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "public" => Ok(Self::Public),
            "link" => Ok(Self::Link),
            "org" => Ok(Self::Org),
            _ => Err(format!("invalid PublicationVisibility: {s:?}")),
        }
    }
}

/// How an imported contract stays linked to its source publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportMode {
    /// One-time copy.  Provenance is recorded but the contract never auto-updates.
    Snapshot,
    /// Copy with a live link.  When the provider publishes a newer version,
    /// `import-status` surfaces an "update available" signal — never auto-applies.
    Subscribe,
}

impl ImportMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Subscribe => "subscribe",
        }
    }
}

impl FromStr for ImportMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "snapshot" => Ok(Self::Snapshot),
            "subscribe" => Ok(Self::Subscribe),
            _ => Err(format!("invalid ImportMode: {s:?}")),
        }
    }
}

/// Identity row — one per `contract_id`.  Mutable: `name`, `description`,
/// `multi_stable_resolution`.  Renames are mirrored to
/// `contract_name_history` via the `contracts_record_rename` trigger.
///
/// RFC-004: carries `pii_salt` loaded from the DB — a 32-byte secret
/// key used by the hash + format-preserving-mask transforms.  This
/// struct is an internal/storage type; it must NEVER be serialized to
/// an HTTP response directly.  The `#[serde(skip_serializing)]` on
/// `pii_salt` is defence-in-depth; the public-facing types
/// (`ContractResponse`, `ContractSummary`) don't carry the field at all.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractIdentity {
    pub id: uuid::Uuid,
    pub name: String,
    pub description: Option<String>,
    pub multi_stable_resolution: MultiStableResolution,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// Per-contract 32-byte salt for PII transforms.  NEVER serialize.
    #[serde(skip_serializing)]
    pub pii_salt: Vec<u8>,
    /// RFC-086: per-contract override for event-body storage. Only consulted
    /// when the org master switch is on; `false` opts this pipeline out.
    pub store_event_payloads: bool,
    /// Live on-fail override. `None` means the resolved version document applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_policy: Option<serde_json::Value>,
}

/// Version row — one per `(contract_id, version)` pair.  Frozen once state
/// leaves `draft`.  `compliance_mode` is per-version (RFC-004): it is part
/// of the semantic contract and cannot be toggled after promotion; the
/// migration-005 trigger enforces the freeze.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractVersion {
    pub id: uuid::Uuid,
    pub contract_id: uuid::Uuid,
    pub version: String,
    pub state: VersionState,
    pub yaml_content: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub promoted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub deprecated_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Mirrors `contract_versions.compliance_mode`.  When `true`, the
    /// validator raises `UNDECLARED_FIELD` on any inbound field not in
    /// the ontology (RFC-004).  Default `false`.
    #[serde(default)]
    pub compliance_mode: bool,
    /// RFC-030: mirrors `contract_versions.egress_leakage_mode`.
    /// Controls handling of undeclared fields in outbound payloads.
    /// Default `off` (pass-through) for backwards compatibility.
    #[serde(default)]
    pub egress_leakage_mode: EgressLeakageMode,
    /// Where this version originated (native / odcs / odcs_stripped).
    #[serde(default)]
    pub import_source: ImportSource,
    /// When `true`, the version was imported from a stripped ODCS document
    /// (no `x-contractgate-*` extensions) and requires human review before
    /// it may be promoted to stable.
    #[serde(default)]
    pub requires_review: bool,
}

/// One row of `contract_name_history`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct NameHistoryEntry {
    pub id: uuid::Uuid,
    pub contract_id: uuid::Uuid,
    pub old_name: String,
    pub new_name: String,
    pub changed_at: chrono::DateTime<chrono::Utc>,
}

// ---------------------------------------------------------------------------
// API request / response models
// ---------------------------------------------------------------------------

/// Request body for `POST /contracts/deploy` (RFC-028).
///
/// Atomically: find-or-create the contract identity by name, insert the
/// version as `stable` (parsed_json generated at call time), and deprecate
/// all prior stable versions — unless pending quarantine events exist, in
/// which case the call is rejected to preserve the causal audit chain.
///
/// Admin-only: the endpoint requires a service-role API key.
#[derive(Debug, Deserialize)]
pub struct DeployContractRequest {
    /// Contract name — matches `Contract.name` in the YAML.
    pub name: String,
    /// Raw YAML (native, ODCS, or a plain JSON Schema — auto-detected).
    /// Mutually exclusive with `json_schema`; exactly one must be set.
    /// Parsed server-side; version extracted from the YAML itself.
    #[serde(default)]
    pub yaml_content: Option<String>,
    /// A standalone JSON Schema object, converted to native YAML before
    /// storage. Mutually exclusive with `yaml_content`. A JSON Schema root
    /// has no `name`/`version` of its own, so this request's `name` (and
    /// the optional `version` below) fill those in.
    #[serde(default)]
    pub json_schema: Option<serde_json::Value>,
    /// Version string for a `json_schema` deploy. Ignored for
    /// `yaml_content` (whose own `version:` field is authoritative).
    /// Defaults to `"1.0"`. Not auto-bumped — a redeploy under the same
    /// name and version is a conflict like any other deploy.
    #[serde(default)]
    pub version: Option<String>,
    /// PMS vendor or logical feed name (e.g. "yardi", "realpage", "entrata").
    #[serde(default)]
    pub source: Option<String>,
    /// CI job ID or username that triggered the deploy.
    #[serde(default)]
    pub deployed_by: Option<String>,
}

/// Response for `POST /contracts/deploy` — the newly stable version.
#[derive(Debug, Serialize)]
pub struct DeployContractResponse {
    pub contract_id: uuid::Uuid,
    pub version_id: uuid::Uuid,
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub deployed_by: Option<String>,
    pub deployed_at: chrono::DateTime<chrono::Utc>,
    /// How many prior stable versions were deprecated.
    pub deprecated_count: i64,
    /// Non-fatal conversion notes (ODCS fields that didn't map, JSON
    /// Schema `format`s the engine doesn't enforce, ...). Empty for a
    /// native YAML deploy.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Request body for `POST /contracts` — identity + initial v1.0.0 draft in
/// a single transactional call.
#[derive(Debug, Deserialize)]
pub struct CreateContractRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// YAML for the auto-created v1.0.0 draft.  Must parse as a valid
    /// `Contract`.
    pub yaml_content: String,
    /// Defaults to `strict` when omitted.
    #[serde(default)]
    pub multi_stable_resolution: Option<MultiStableResolution>,
}

/// Request body for `PATCH /contracts/{id}` — identity-level metadata
/// only.  Does not touch any version's YAML; that's immutable after draft.
#[derive(Debug, Deserialize)]
pub struct PatchContractRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub multi_stable_resolution: Option<MultiStableResolution>,
}

/// Request body for `POST /contracts/{id}/versions` — create a new draft.
#[derive(Debug, Deserialize)]
pub struct CreateVersionRequest {
    /// Semver string, e.g. "1.1.0".  Must be unique per contract.
    pub version: String,
    pub yaml_content: String,
}

/// Request body for `PATCH /contracts/{id}/versions/{version}` — only
/// legal when the version is still in `draft` state.
#[derive(Debug, Deserialize)]
pub struct PatchVersionRequest {
    pub yaml_content: String,
}

/// Full contract response — identity + aggregated version summary.
///
/// `latest_stable_version` is `None` if no stable version exists yet (the
/// contract has only drafts so far, or all versions have been deprecated).
#[derive(Debug, Serialize)]
pub struct ContractResponse {
    pub id: uuid::Uuid,
    pub name: String,
    pub description: Option<String>,
    pub multi_stable_resolution: MultiStableResolution,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub version_count: i64,
    pub latest_stable_version: Option<String>,
    /// Effective event-body storage. Same decision as
    /// [`crate::plan::effective_store_event_payloads`]: paid plan and the org
    /// master switch and this contract's override. `false` for `free`,
    /// `aisg_free`, and unknown plans, and for a paid plan whose org switch
    /// is off. The columns are not rewritten.
    pub store_event_payloads: bool,
}

/// Lightweight listing row.
#[derive(Debug, Serialize)]
pub struct ContractSummary {
    pub id: uuid::Uuid,
    pub name: String,
    pub multi_stable_resolution: MultiStableResolution,
    pub latest_stable_version: Option<String>,
    pub version_count: i64,
    /// RFC-086: effective event-body storage. The column is the per-contract
    /// override (default true). List responses report `false` when the org's
    /// plan cannot store payloads (`free`, `aisg_free`, unknown) — the same
    /// plan gate ingest uses. Paid plans report the stored override.
    pub store_event_payloads: bool,
}

/// Full response for a single version — includes YAML so the dashboard can
/// render/edit without a second fetch.
#[derive(Debug, Serialize)]
pub struct VersionResponse {
    pub id: uuid::Uuid,
    pub contract_id: uuid::Uuid,
    pub version: String,
    pub state: VersionState,
    pub yaml_content: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub promoted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub deprecated_at: Option<chrono::DateTime<chrono::Utc>>,
    /// RFC-004 compliance mode flag — exposed so the dashboard can render
    /// the toggle state without re-parsing YAML.
    pub compliance_mode: bool,
    /// RFC-030 egress leakage mode — exposed so the dashboard can render
    /// the selector without re-parsing YAML.
    pub egress_leakage_mode: EgressLeakageMode,
    /// Import provenance.
    pub import_source: ImportSource,
    /// When `true`, human review is required before promotion to stable.
    pub requires_review: bool,
    /// Import notes: ODCS content that did not map (ignored schema objects,
    /// composite key, relationships). Only set by `POST /contracts/import`,
    /// and omitted from the JSON when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl From<&ContractVersion> for VersionResponse {
    fn from(v: &ContractVersion) -> Self {
        Self {
            id: v.id,
            contract_id: v.contract_id,
            version: v.version.clone(),
            state: v.state,
            yaml_content: v.yaml_content.clone(),
            created_at: v.created_at,
            promoted_at: v.promoted_at,
            deprecated_at: v.deprecated_at,
            compliance_mode: v.compliance_mode,
            egress_leakage_mode: v.egress_leakage_mode,
            import_source: v.import_source,
            requires_review: v.requires_review,
            notes: Vec::new(),
        }
    }
}

/// Lightweight version listing row (no YAML — saves bandwidth on list
/// views).
#[derive(Debug, Serialize)]
pub struct VersionSummary {
    pub version: String,
    pub state: VersionState,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub promoted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub deprecated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub import_source: ImportSource,
    pub requires_review: bool,
}
