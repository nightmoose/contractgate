//! ODCS import / export for DataContractGate.
//!
//! Export writes ODCS v3.1.0 (`apiVersion: v3.1.0`) so the document still
//! validates against the vendored v3.1.0 JSON Schema. Import accepts
//! `apiVersion: v3.1.0` and `v3.2.0`, plus any other `v3.*` string. A missing
//! `apiVersion` still imports. A property-level `enum` — a scalar list or
//! `{ value: ... }` objects — is applied before the v3.1 `invalidValues` /
//! `validValues` rule. `x-cg-enum` still wins over both.
//!
//! # Round-trip guarantee
//!
//! Export always writes `x-contractgate-*` extensions (D-003) as entries of
//! the top-level `customProperties[]` array, so the document validates
//! against the official ODCS v3.1.0 JSON Schema.  Import reads those
//! extensions (or the legacy bare root keys) as authoritative (Mode A —
//! lossless).  For foreign ODCS
//! documents without extensions, import reconstructs a best-effort Contract
//! from the ODCS schema section (Mode B — stripped, `requires_review = true`).
//!
//! # PII safety invariant
//!
//! `pii_salt` is NEVER written to ODCS output under any circumstances.
//! The `ContractIdentity` is accepted solely to provide the contract `id` and
//! `name`; callers must NOT pass the salt to any outbound serializer.

use crate::contract::{
    Contract, ContractIdentity, ContractVersion, Distribution, EgressLeakageMode, FieldDefinition,
    FieldType, ImportSource, Ontology, QualityRule, QualityRuleType, UniqueScope, VersionState,
};
use serde_yaml::{Mapping, Value};

// ---------------------------------------------------------------------------
// ODCS status ↔ VersionState mapping
// ---------------------------------------------------------------------------

fn version_state_to_odcs_status(state: VersionState) -> &'static str {
    match state {
        VersionState::Draft => "proposed",
        VersionState::Stable => "active",
        VersionState::Deprecated => "retired",
    }
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// ODCS spec release written on export. Stays v3.1.0 so exports validate
/// against the vendored v3.1.0 JSON Schema (that schema has no property `enum`).
pub const ODCS_API_VERSION: &str = "v3.1.0";
/// `x-contractgate-*` extension *format* version (not the contract version).
const EXT_FORMAT_VERSION: &str = "1.0";
/// Per-quality-entry custom property carrying the verbatim CG `QualityRule`.
const X_CG_QUALITY: &str = "x-cg-quality";
/// Per-quality-entry marker: the entry restates an ontology constraint
/// (e.g. `enum`) for ODCS-native engines and is not a CG quality rule.
const X_CG_DERIVED: &str = "x-cg-derived";
/// `engine` name for `type: custom` quality entries only DCG can execute.
const CG_ENGINE: &str = "contractgate";
/// Default ODCS date format for CG `type: date` (YYYY-MM-DD).
const CG_DATE_FORMAT: &str = "yyyy-MM-dd";

// ---------------------------------------------------------------------------
// FieldType ↔ ODCS logicalType mapping
// ---------------------------------------------------------------------------

/// ODCS logicalType for a CG field type.  `Any` has no ODCS equivalent, so
/// `logicalType` is omitted and `x-cg-type: any` carries it instead.
fn field_type_to_logical(ft: &FieldType) -> Option<&'static str> {
    match ft {
        FieldType::String => Some("string"),
        FieldType::Integer => Some("integer"),
        FieldType::Float => Some("number"),
        FieldType::Boolean => Some("boolean"),
        FieldType::Object => Some("object"),
        FieldType::Array => Some("array"),
        FieldType::Any => None,
        // RFC-044
        FieldType::Date => Some("date"),
        FieldType::Timestamp => Some("timestamp"),
    }
}

fn logical_to_field_type(s: &str) -> FieldType {
    match s {
        "integer" | "long" | "int" => FieldType::Integer,
        "double" | "float" | "decimal" | "number" => FieldType::Float,
        "boolean" | "bool" => FieldType::Boolean,
        // ODCS v3.2 `map` is a free-form key/value object.
        "object" | "record" | "struct" | "map" => FieldType::Object,
        "array" | "list" => FieldType::Array,
        // RFC-044: date32 is the Arrow/Iceberg alias
        "date" | "date32" => FieldType::Date,
        "timestamp" | "datetime" | "timestamptz" => FieldType::Timestamp,
        "any" => FieldType::Any,
        _ => FieldType::String,
    }
}

/// Best-effort type from an ODCS `physicalType` such as `varchar(18)`,
/// `BIGINT`, `NUMERIC(10,2)` or `MAP<STRING, STRING>`, used only when a
/// property has no `logicalType`.
fn physical_to_field_type(s: &str) -> FieldType {
    let t = s.trim().to_ascii_lowercase();
    let base = t.split(['(', '<', ' ']).next().unwrap_or("");
    match base {
        "int" | "integer" | "bigint" | "smallint" | "tinyint" | "long" | "short" | "int2"
        | "int4" | "int8" | "serial" | "bigserial" => FieldType::Integer,
        "float" | "double" | "real" | "decimal" | "numeric" | "number" | "float4" | "float8"
        | "money" => FieldType::Float,
        "boolean" | "bool" | "bit" => FieldType::Boolean,
        "date" => FieldType::Date,
        "timestamp" | "timestamptz" | "datetime" | "datetime2" | "timestamp_ntz"
        | "timestamp_ltz" => FieldType::Timestamp,
        "struct" | "record" | "object" | "map" | "json" | "jsonb" | "variant" => FieldType::Object,
        "array" | "list" => FieldType::Array,
        _ => FieldType::String,
    }
}

/// The length argument of a SQL-ish string type, e.g. `18` from
/// `varchar(18)` or `nvarchar(255)`. `None` when there is no parenthesized
/// argument, or it is not a single integer (a precision/scale pair like
/// `decimal(10,2)` never reaches this: `physical_to_field_type` already
/// maps `decimal` to `FieldType::Float`).
fn physical_type_length(s: &str) -> Option<usize> {
    let open = s.find('(')?;
    let close = s[open..].find(')')? + open;
    s[open + 1..close].trim().parse().ok()
}

// ---------------------------------------------------------------------------
// Property flattening (D-001)
// ---------------------------------------------------------------------------

/// Flatten a CG field tree to ODCS `schema[].properties[]`.
/// Nested objects are expanded to dot-notation names, e.g.
/// `user.address.street`.  Constraints are written twice: as ODCS-native
/// fields (`logicalTypeOptions`, `unique`, `quality[]`) for strict ODCS
/// consumers, and as `x-cg-*` `customProperties` for lossless re-import.
fn flatten_to_odcs_properties(
    prefix: &str,
    fields: &[FieldDefinition],
    quality_rules: &[QualityRule],
) -> Vec<Value> {
    let mut out = Vec::new();
    for f in fields {
        let name = if prefix.is_empty() {
            f.name.clone()
        } else {
            format!("{}.{}", prefix, f.name)
        };

        if let (FieldType::Object, Some(nested)) = (
            &f.field_type,
            f.properties.as_ref().filter(|n| !n.is_empty()),
        ) {
            // Recurse (an object with no fields is kept as a leaf below) — the
            // parent "object" node is omitted from ODCS; only leaves appear as
            // properties (D-001).
            out.extend(flatten_to_odcs_properties(&name, nested, quality_rules));
        } else {
            let prop_quality: Vec<&QualityRule> =
                quality_rules.iter().filter(|r| r.field == name).collect();
            out.push(build_odcs_property(&name, f, &prop_quality));
        }
    }
    out
}

/// ODCS-native `logicalTypeOptions` for a field, limited to the keys the
/// ODCS v3.1.0 JSON Schema allows for its logicalType.
fn native_type_options(f: &FieldDefinition) -> Mapping {
    let mut o = Mapping::new();
    match f.field_type {
        FieldType::String => {
            if let Some(p) = &f.pattern {
                o.insert(v_str("pattern"), v_str(p));
            }
            if let Some(n) = f.min_length {
                o.insert(v_str("minLength"), Value::Number((n as u64).into()));
            }
            if let Some(n) = f.max_length {
                o.insert(v_str("maxLength"), Value::Number((n as u64).into()));
            }
            if let Some(fmt) = &f.format {
                o.insert(v_str("format"), v_str(fmt));
            }
        }
        FieldType::Integer | FieldType::Float => {
            if let Some(v) = f.min {
                o.insert(v_str("minimum"), num(v));
            }
            if let Some(v) = f.max {
                o.insert(v_str("maximum"), num(v));
            }
        }
        FieldType::Date => {
            let fmt = f.format.as_deref().unwrap_or(CG_DATE_FORMAT);
            o.insert(v_str("format"), v_str(fmt));
        }
        FieldType::Timestamp => {
            if let Some(fmt) = &f.format {
                o.insert(v_str("format"), v_str(fmt));
            }
        }
        _ => {}
    }
    o
}

/// Build one ODCS property entry for a leaf field.
/// `prop_quality` contains only the quality rules that target this property.
fn build_odcs_property(name: &str, f: &FieldDefinition, prop_quality: &[&QualityRule]) -> Value {
    let mut prop = Mapping::new();
    prop.insert(v_str("name"), v_str(name));
    if let Some(lt) = field_type_to_logical(&f.field_type) {
        prop.insert(v_str("logicalType"), v_str(lt));
    }
    let opts = native_type_options(f);
    if !opts.is_empty() {
        prop.insert(v_str("logicalTypeOptions"), Value::Mapping(opts));
    }
    prop.insert(v_str("required"), Value::Bool(f.required));
    if prop_quality
        .iter()
        .any(|r| r.rule_type == QualityRuleType::Uniqueness)
    {
        prop.insert(v_str("unique"), Value::Bool(true));
    }

    // classification: "pii" when a PII transform is declared
    if f.transform.is_some() {
        prop.insert(v_str("classification"), v_str("pii"));
    }

    // quality[]: schema-valid ODCS entries (library metrics or type: custom).
    let mut quality_entries: Vec<Value> = prop_quality
        .iter()
        .map(|r| quality_rule_to_odcs(r, f))
        .collect();
    // ODCS v3.1.0 has no property-level `enum`; restate it as a zero-tolerance
    // invalidValues rule unless a validity rule already carries validValues.
    let has_validity = prop_quality
        .iter()
        .any(|r| r.rule_type == QualityRuleType::Validity);
    if let (Some(vals), false) = (&f.allowed_values, has_validity) {
        let mut q = Mapping::new();
        q.insert(v_str("type"), v_str("library"));
        q.insert(v_str("metric"), v_str("invalidValues"));
        q.insert(v_str("dimension"), v_str("conformity"));
        q.insert(v_str("mustBe"), Value::Number(0.into()));
        let mut args = Mapping::new();
        args.insert(v_str("validValues"), json_seq(vals));
        q.insert(v_str("arguments"), Value::Mapping(args));
        q.insert(
            v_str("customProperties"),
            Value::Sequence(vec![custom_prop(X_CG_DERIVED, v_str("enum"))]),
        );
        quality_entries.push(Value::Mapping(q));
    }
    prop.insert(v_str("quality"), Value::Sequence(quality_entries));

    // customProperties: CG constraints (authoritative on re-import)
    let mut custom: Vec<Value> = Vec::new();
    if f.field_type == FieldType::Any {
        custom.push(custom_prop("x-cg-type", v_str("any")));
    }
    if let Some(pat) = &f.pattern {
        custom.push(custom_prop("x-cg-pattern", v_str(pat)));
    }
    if let Some(vals) = &f.allowed_values {
        custom.push(custom_prop("x-cg-enum", json_seq(vals)));
    }
    if let Some(v) = f.min {
        custom.push(custom_prop("x-cg-min", num(v)));
    }
    if let Some(v) = f.max {
        custom.push(custom_prop("x-cg-max", num(v)));
    }
    if let Some(d) = &f.distribution {
        if let Ok(v) = serde_yaml::to_value(d) {
            custom.push(custom_prop("x-cg-distribution", v));
        }
    }
    if let Some(v) = f.min_length {
        custom.push(custom_prop(
            "x-cg-min-length",
            Value::Number((v as u64).into()),
        ));
    }
    if let Some(v) = f.max_length {
        custom.push(custom_prop(
            "x-cg-max-length",
            Value::Number((v as u64).into()),
        ));
    }
    if let Some(fmt) = &f.format {
        custom.push(custom_prop("x-cg-format", v_str(fmt)));
    }
    if let Some(tr) = &f.transform {
        custom.push(custom_prop("x-cg-transform-kind", v_str(tr.kind.as_str())));
        if let Some(style) = &tr.style {
            custom.push(custom_prop("x-cg-transform-style", v_str(style.as_str())));
        }
    }
    if !custom.is_empty() {
        prop.insert(v_str("customProperties"), Value::Sequence(custom));
    }

    // An object leaf here has no nested fields (those are flattened by the
    // caller); arrays carry their element schema as ODCS `items`, with an
    // object element's fields nested natively under `items.properties`.
    if let (FieldType::Array, Some(item)) = (&f.field_type, &f.items) {
        prop.insert(v_str("items"), build_odcs_item(item));
    }

    Value::Mapping(prop)
}

/// Build an ODCS element schema (`items`) for an array field, recursively.
/// Element fields are nested natively (`properties[]` with leaf names), since
/// dot-notation paths can't address inside an array.
fn build_odcs_item(item: &FieldDefinition) -> Value {
    let name = if item.name.is_empty() {
        "item"
    } else {
        item.name.as_str()
    };
    let mut v = build_odcs_property(name, item, &[]);
    if let (FieldType::Object, Some(nested), Value::Mapping(m)) =
        (&item.field_type, &item.properties, &mut v)
    {
        let children: Vec<Value> = nested.iter().map(build_odcs_nested_property).collect();
        m.insert(v_str("properties"), Value::Sequence(children));
    }
    v
}

/// One natively nested ODCS property (inside an array element), recursive.
fn build_odcs_nested_property(f: &FieldDefinition) -> Value {
    let mut v = build_odcs_property(&f.name, f, &[]);
    if let (FieldType::Object, Some(nested), Value::Mapping(m)) =
        (&f.field_type, &f.properties, &mut v)
    {
        let children: Vec<Value> = nested.iter().map(build_odcs_nested_property).collect();
        m.insert(v_str("properties"), Value::Sequence(children));
    }
    v
}

// ---------------------------------------------------------------------------
// Quality rule ↔ ODCS quality[] mapping
// ---------------------------------------------------------------------------

/// Insert the ODCS threshold operator for a CG pass-fraction `threshold`
/// (share of events that must pass).  Strict (None / 1.0) → `mustBe: 0`;
/// otherwise the tolerated failure share as `mustBeLessOrEqualTo` percent.
fn insert_threshold(m: &mut Mapping, threshold: Option<f64>) {
    match threshold {
        Some(t) if t < 1.0 => {
            let pct = ((1.0 - t) * 100.0 * 1e6).round() / 1e6;
            m.insert(v_str("mustBeLessOrEqualTo"), num(pct));
            m.insert(v_str("unit"), v_str("percent"));
        }
        _ => {
            m.insert(v_str("mustBe"), Value::Number(0.into()));
        }
    }
}

/// Serialize a CG `QualityRule` to a schema-valid ODCS `quality[]` entry.
///
/// | CG type | ODCS entry |
/// |---|---|
/// | completeness | `library` / `missingValues` |
/// | uniqueness | `library` / `duplicateValues` |
/// | validity | `library` / `invalidValues` (+ `validValues` / `pattern`) |
/// | freshness | `custom`, `engine: contractgate` |
///
/// The verbatim CG rule rides along as `customProperties[x-cg-quality]` and
/// wins on re-import.
fn quality_rule_to_odcs(rule: &QualityRule, f: &FieldDefinition) -> Value {
    let mut m = Mapping::new();
    match rule.rule_type {
        QualityRuleType::Completeness => {
            m.insert(v_str("type"), v_str("library"));
            m.insert(v_str("metric"), v_str("missingValues"));
            m.insert(v_str("dimension"), v_str("completeness"));
            insert_threshold(&mut m, rule.threshold);
        }
        QualityRuleType::Uniqueness => {
            m.insert(v_str("type"), v_str("library"));
            m.insert(v_str("metric"), v_str("duplicateValues"));
            m.insert(v_str("dimension"), v_str("uniqueness"));
            insert_threshold(&mut m, rule.threshold);
        }
        QualityRuleType::Validity => {
            m.insert(v_str("type"), v_str("library"));
            m.insert(v_str("metric"), v_str("invalidValues"));
            m.insert(v_str("dimension"), v_str("conformity"));
            insert_threshold(&mut m, rule.threshold);
            let mut args = Mapping::new();
            if let Some(vals) = &f.allowed_values {
                args.insert(v_str("validValues"), json_seq(vals));
            }
            if let Some(p) = &f.pattern {
                args.insert(v_str("pattern"), v_str(p));
            }
            if !args.is_empty() {
                m.insert(v_str("arguments"), Value::Mapping(args));
            }
        }
        QualityRuleType::Freshness => {
            m.insert(v_str("type"), v_str("custom"));
            m.insert(v_str("engine"), v_str(CG_ENGINE));
            m.insert(v_str("dimension"), v_str("timeliness"));
            // String form (the schema allows string or object; OpenMetadata
            // 2.0.x only deserializes strings).
            let imp = match rule.max_age_seconds {
                Some(n) => format!("freshness maxAgeSeconds={n}"),
                None => "freshness".to_string(),
            };
            m.insert(v_str("implementation"), v_str(imp));
        }
    }
    if let Some(desc) = &rule.description {
        m.insert(v_str("description"), v_str(desc));
    }
    if let Ok(raw) = serde_yaml::to_value(rule) {
        m.insert(
            v_str("customProperties"),
            Value::Sequence(vec![custom_prop(X_CG_QUALITY, raw)]),
        );
    }
    Value::Mapping(m)
}

/// CG pass-fraction threshold from an ODCS operator.  Only percent-based
/// upper bounds map; zero tolerance and count-based bounds become strict.
fn threshold_from_odcs(q: &Mapping) -> Option<f64> {
    let percent = q.get("unit").and_then(|v| v.as_str()) == Some("percent");
    let bound = q
        .get("mustBeLessOrEqualTo")
        .or_else(|| q.get("mustBeLessThan"))
        .and_then(|v| v.as_f64())?;
    (percent && bound > 0.0 && bound < 100.0).then(|| 1.0 - bound / 100.0)
}

/// Parse a `type: custom, engine: contractgate` freshness implementation:
/// `"freshness maxAgeSeconds=N"` (export form) or `{type: freshness,
/// maxAgeSeconds: N}`.  Returns `None` for anything that isn't freshness,
/// `Some(None)` for freshness without a max age.
fn parse_cg_freshness(imp: &Value) -> Option<Option<u64>> {
    match imp {
        Value::String(s) => {
            let mut parts = s.split_whitespace();
            if parts.next() != Some("freshness") {
                return None;
            }
            Some(parts.find_map(|p| {
                p.strip_prefix("maxAgeSeconds=")
                    .and_then(|n| n.parse().ok())
            }))
        }
        Value::Mapping(m) => {
            if m.get("type").and_then(|v| v.as_str()) != Some("freshness") {
                return None;
            }
            Some(m.get("maxAgeSeconds").and_then(|v| v.as_u64()))
        }
        _ => None,
    }
}

/// `customProperties[]` lookup by `property` name.
fn custom_prop_value<'a>(m: &'a Mapping, key: &str) -> Option<&'a Value> {
    m.get("customProperties")?
        .as_sequence()?
        .iter()
        .filter_map(|cp| cp.as_mapping())
        .find(|cp| cp.get("property").and_then(|v| v.as_str()) == Some(key))
        .and_then(|cp| cp.get("value"))
}

/// Parse a property's `quality[]` into CG `QualityRule`s (Mode B).
///
/// Order of authority: `x-cg-quality` verbatim rule › legacy CG `type`
/// vocabulary (pre-strict exports) › ODCS library metrics / custom engine.
/// Entries marked `x-cg-derived` restate constraints and are skipped;
/// `rowCount` and other dataset-level metrics have no CG equivalent.
fn odcs_quality_to_rules(field_name: &str, quality_seq: &[Value]) -> Vec<QualityRule> {
    quality_seq
        .iter()
        .filter_map(|q| {
            let m = q.as_mapping()?;
            if custom_prop_value(m, X_CG_DERIVED).is_some() {
                return None;
            }
            if let Some(raw) = custom_prop_value(m, X_CG_QUALITY) {
                if let Ok(mut rule) = serde_yaml::from_value::<QualityRule>(raw.clone()) {
                    rule.field = field_name.to_string();
                    return Some(rule);
                }
            }
            let description = m
                .get("description")
                .and_then(|v| v.as_str())
                .map(String::from);
            let type_str = m.get("type").and_then(|v| v.as_str()).unwrap_or("library");
            let attrs = m.get("attributes").and_then(|v| v.as_mapping());
            let (rule_type, threshold, max_age_seconds) = match type_str {
                // Legacy (pre-strict) DCG vocabulary.
                "completeness" | "validity" | "freshness" | "uniqueness" => {
                    let rt = match type_str {
                        "completeness" => QualityRuleType::Completeness,
                        "validity" => QualityRuleType::Validity,
                        "freshness" => QualityRuleType::Freshness,
                        _ => QualityRuleType::Uniqueness,
                    };
                    (
                        rt,
                        attrs
                            .and_then(|a| a.get("threshold"))
                            .and_then(|v| v.as_f64()),
                        attrs
                            .and_then(|a| a.get("maxAgeSeconds"))
                            .and_then(|v| v.as_u64()),
                    )
                }
                "library" => {
                    let rt = match m.get("metric").and_then(|v| v.as_str())? {
                        "missingValues" | "nullValues" => QualityRuleType::Completeness,
                        "duplicateValues" => QualityRuleType::Uniqueness,
                        "invalidValues" => QualityRuleType::Validity,
                        _ => return None, // rowCount etc.
                    };
                    (rt, threshold_from_odcs(m), None)
                }
                "custom" => {
                    if m.get("engine").and_then(|v| v.as_str()) != Some(CG_ENGINE) {
                        return None;
                    }
                    (
                        QualityRuleType::Freshness,
                        None,
                        parse_cg_freshness(m.get("implementation")?)?,
                    )
                }
                _ => return None,
            };
            let scope =
                matches!(rule_type, QualityRuleType::Uniqueness).then_some(UniqueScope::Batch);
            Some(QualityRule {
                field: field_name.to_string(),
                rule_type,
                description,
                max_age_seconds,
                scope,
                threshold,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// Inputs needed to build an ODCS document.  Callers load these three rows
/// from the DB and pass references — no ownership required.
pub struct OdcsExportInput<'a> {
    pub identity: &'a ContractIdentity,
    pub version: &'a ContractVersion,
    pub contract: &'a Contract,
}

/// Serialize a CG contract version as an ODCS v3.1.0 YAML document that
/// validates against the official ODCS JSON Schema.
///
/// `x-contractgate-*` extensions (D-003) are written as entries of the
/// top-level `customProperties[]` array (the schema forbids unknown root
/// keys) so the document can be re-imported losslessly (Mode A).
///
/// # PII safety
/// `pii_salt` is NEVER included.  The `ContractIdentity` is used only for
/// `id`, `name`, and `description`.
pub fn export_odcs(input: OdcsExportInput<'_>) -> Result<String, String> {
    let OdcsExportInput {
        identity,
        version,
        contract,
    } = input;

    let mut doc = Mapping::new();

    // ── Mandatory ODCS fields ────────────────────────────────────────────────
    doc.insert(v_str("apiVersion"), v_str(ODCS_API_VERSION));
    doc.insert(v_str("kind"), v_str("DataContract"));
    doc.insert(v_str("id"), v_str(identity.id.to_string()));
    doc.insert(v_str("name"), v_str(&identity.name));
    doc.insert(v_str("version"), v_str(&version.version));
    doc.insert(
        v_str("status"),
        v_str(version_state_to_odcs_status(version.state)),
    );

    // ── Recommended ODCS fields ──────────────────────────────────────────────
    // D-004: name populates both dataProduct and schema[0].name
    doc.insert(v_str("dataProduct"), v_str(&identity.name));
    // ODCS `description` is an object; the plain text goes in `purpose`.
    if let Some(desc) = &identity.description {
        let mut d = Mapping::new();
        d.insert(v_str("purpose"), v_str(desc));
        doc.insert(v_str("description"), Value::Mapping(d));
    }

    // ── schema[] section ─────────────────────────────────────────────────────
    let mut schema_entry = Mapping::new();
    schema_entry.insert(v_str("name"), v_str(&identity.name)); // D-004
    schema_entry.insert(v_str("logicalType"), v_str("object"));
    if let Some(desc) = &contract.description {
        schema_entry.insert(v_str("description"), v_str(desc));
    }
    let properties = flatten_to_odcs_properties("", &contract.ontology.entities, &contract.quality);
    schema_entry.insert(v_str("properties"), Value::Sequence(properties));
    doc.insert(
        v_str("schema"),
        Value::Sequence(vec![Value::Mapping(schema_entry)]),
    );

    // ── x-contractgate-* extensions (root customProperties[]) ────────────────
    let mut ext: Vec<Value> = Vec::new();
    // Extension *format* version (internal ODCS extension strategy §6).
    ext.push(custom_prop(
        "x-contractgate-version",
        v_str(EXT_FORMAT_VERSION),
    ));
    // Verbatim CG contract as a YAML subtree (Mode A source of truth).
    let ontology_value = serde_yaml::to_value(contract)
        .map_err(|e| format!("failed to serialize contract ontology: {e}"))?;
    ext.push(custom_prop("x-contractgate-ontology", ontology_value));
    if !contract.glossary.is_empty() {
        let v = serde_yaml::to_value(&contract.glossary)
            .map_err(|e| format!("failed to serialize glossary: {e}"))?;
        ext.push(custom_prop("x-contractgate-glossary", v));
    }
    if !contract.metrics.is_empty() {
        let v = serde_yaml::to_value(&contract.metrics)
            .map_err(|e| format!("failed to serialize metrics: {e}"))?;
        ext.push(custom_prop("x-contractgate-metrics", v));
    }
    // Only written when true to keep docs tidy.
    if contract.compliance_mode {
        ext.push(custom_prop(
            "x-contractgate-compliance-mode",
            Value::Bool(true),
        ));
    }
    doc.insert(v_str("customProperties"), Value::Sequence(ext));

    serde_yaml::to_string(&Value::Mapping(doc))
        .map_err(|e| format!("failed to serialize ODCS document: {e}"))
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

/// Result of a successful ODCS import.
pub struct ImportResult {
    /// The ODCS `version` field — used as the CG version string.
    pub version: String,
    /// CG contract YAML, ready to store as `yaml_content`.
    pub yaml_content: String,
    /// Fidelity level — `Odcs` (lossless) or `OdcsStripped` (best-effort).
    pub import_source: ImportSource,
    /// Parts of the document that did not map (extra schema objects, ...).
    /// Empty for a lossless import.
    pub warnings: Vec<String>,
}

/// Look up a top-level `x-contractgate-*` extension in either location:
/// the root `customProperties[]` array (current, schema-valid) or a bare
/// root key (exports before feat/odcs-strict).
pub fn root_extension<'a>(doc: &'a Mapping, key: &str) -> Option<&'a Value> {
    custom_prop_value(doc, key).or_else(|| doc.get(key))
}

/// ODCS `description`: a string (legacy) or the v3 object form
/// (`purpose` › `usage` › `limitations`).
fn description_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Mapping(m) => ["purpose", "usage", "limitations"]
            .iter()
            .find_map(|k| m.get(*k).and_then(|v| v.as_str()))
            .map(String::from),
        _ => None,
    }
}

/// Parse an ODCS v3.x YAML document and return a CG contract.
///
/// **Mode A — lossless:** an `x-contractgate-version` extension is present
/// (root `customProperties[]` or legacy root key).  The
/// `x-contractgate-ontology` subtree is the YAML content.
/// `import_source = Odcs`.
///
/// **Mode B — stripped / foreign:** a best-effort `Contract` is rebuilt from
/// `schema[0].properties[]`: ODCS-native fields (`logicalTypeOptions`,
/// `enum`, `unique`, `required`, library quality metrics) are read first and
/// `x-cg-*` customProperties win where both exist. Property `enum` accepts
/// the ODCS v3.2.0 `{value: ...}` item list and a scalar list. PII
/// transforms, glossary, metrics, and dataset-level rules (`rowCount`) are
/// not recoverable — the caller sets `requires_review = true` (D-002).
pub fn import_odcs(yaml: &str) -> Result<ImportResult, String> {
    import_odcs_with(yaml, None)
}

/// [`import_odcs`] for a document whose `schema` has several objects:
/// `schema_object` picks one by `name` (or `physicalName`, or `id`); the
/// first object is used when it is `None`. A DataContractGate export (lossless
/// import) is a single contract, so the choice does not apply to it.
pub fn import_odcs_with(yaml: &str, schema_object: Option<&str>) -> Result<ImportResult, String> {
    let doc: Value = serde_yaml::from_str(yaml).map_err(|e| format!("invalid ODCS YAML: {e}"))?;

    let mapping = doc
        .as_mapping()
        .ok_or_else(|| "ODCS document must be a YAML mapping".to_string())?;

    // A Data Contract Specification (datacontract.com, pre-ODCS) document is
    // a different format; say so instead of failing on a missing field.
    if mapping.contains_key("dataContractSpecification") {
        return Err(
            "this is a Data Contract Specification (datacontract.com) document, \
             not ODCS; convert it first, e.g. `datacontract export --format odcs`"
                .to_string(),
        );
    }

    check_api_version(mapping)?;

    // The mandatory `version` field. A bare number (`version: 1.0`) is read
    // as its text.
    let version = match mapping.get("version") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => {
            return Err(
                "ODCS document is missing the required 'version' field (e.g. version: 1.0.0)"
                    .to_string(),
            )
        }
    };

    if root_extension(mapping, "x-contractgate-version").is_some() {
        let mut r = import_mode_a(mapping, version)?;
        if schema_object.is_some() {
            r.warnings.push(
                "schema_object ignored: this document is a DataContractGate export, \
                 which carries one contract"
                    .to_string(),
            );
        }
        Ok(r)
    } else {
        import_mode_b(mapping, version, schema_object)
    }
}

/// Top-level (column 0) `key: value` pairs of a block-style YAML document.
/// A flow-style (`{...}`) document yields no keys here.
fn top_level_pairs(yaml: &str) -> Vec<(&str, &str)> {
    yaml.lines()
        .filter(|l| {
            l.chars()
                .next()
                .is_some_and(|c| !c.is_whitespace() && c != '#' && c != '-')
        })
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            let k = k.trim().trim_matches(['"', '\'']);
            let v = v
                .split(" #")
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(['"', '\'']);
            Some((k, v))
        })
        .collect()
}

/// True when the document is an ODCS data contract rather than a native
/// DataContractGate contract: no top-level `ontology`, and an `apiVersion:
/// v3.x`, `kind: DataContract`, a `schema` list or a Data Contract
/// Specification header. Read from the top-level keys, so native YAML on hot
/// paths is not parsed twice.
fn looks_like_odcs(yaml: &str) -> bool {
    let flow = yaml.trim_start().starts_with('{');
    if flow {
        // JSON-style document: look for the quoted keys.
        return !yaml.contains("\"ontology\"")
            && (yaml.contains("\"apiVersion\"")
                || yaml.contains("\"schema\"")
                || yaml.contains("\"dataContractSpecification\""));
    }
    let pairs = top_level_pairs(yaml);
    if pairs.iter().any(|(k, _)| *k == "ontology") {
        return false;
    }
    pairs.iter().any(|(k, v)| match *k {
        "apiVersion" => v.starts_with("v3"),
        "kind" => *v == "DataContract",
        "schema" | "dataContractSpecification" => true,
        _ => false,
    })
}

/// Skip a leading YAML document-start marker (`---`) and/or comment lines,
/// so a JSON document posted after either is still recognized as
/// flow-style by [`looks_like_json_schema`] below instead of falling
/// through to the line-oriented block-style scan (which treats both as
/// "not a top-level key" and silently drops the whole document).
fn skip_yaml_preamble(yaml: &str) -> &str {
    let mut rest = yaml.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("---") {
            rest = after.trim_start();
        } else if rest.starts_with('#') {
            rest = match rest.find('\n') {
                Some(idx) => rest[idx + 1..].trim_start(),
                None => "",
            };
        } else {
            return rest;
        }
    }
}

/// Extract the top-level key/value pairs of a flow-style (`{...}`) JSON
/// document — the JSON analogue of [`top_level_pairs`] above. Walks the
/// text once, tracking brace/bracket depth and quoted-string state, so a
/// key nested inside a value's object or array (e.g. a native contract's
/// `ontology.entities[].properties`) is never mistaken for a top-level key.
/// Object/array/number/bool/null values come back as `""` since only
/// string values are ever compared against below; this is still a plain
/// scan over bytes, not a deserialization of the (untrusted) body into any
/// kind of value tree.
fn flow_top_level_pairs(json: &str) -> Vec<(&str, &str)> {
    let bytes = json.as_bytes();

    // Returns the index just past the closing quote, or `bytes.len()` if the
    // string is unterminated — never panics, even on a stray quote at the
    // very end of the (untrusted) body.
    fn skip_string(bytes: &[u8], mut i: usize) -> usize {
        // Assumes bytes[i] == b'"'.
        i += 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return i + 1,
                _ => i += 1,
            }
        }
        i
    }

    // Slices out the quoted contents between an opening quote at `start`
    // and the index `end` returned by `skip_string(bytes, start)`. Uses
    // checked `get` throughout so an unterminated string at the tail of the
    // body (where `end` collapses onto `start`) yields `""` instead of
    // panicking on an inverted range.
    fn quoted(bytes: &[u8], start: usize, end: usize) -> &str {
        bytes
            .get(start + 1..end.saturating_sub(1))
            .and_then(|s| std::str::from_utf8(s).ok())
            .unwrap_or("")
    }

    let mut i = match bytes.iter().position(|b| *b == b'{') {
        Some(pos) => pos + 1,
        None => return Vec::new(),
    };
    let mut depth = 1u32;
    let mut pairs = Vec::new();

    while i < bytes.len() && depth >= 1 {
        match bytes[i] {
            b'"' if depth == 1 => {
                let key_end = skip_string(bytes, i);
                let key = quoted(bytes, i, key_end);
                i = key_end;
                while i < bytes.len() && (bytes[i] == b':' || (bytes[i] as char).is_whitespace()) {
                    i += 1;
                }
                match bytes.get(i) {
                    Some(b'"') => {
                        let val_end = skip_string(bytes, i);
                        let value = quoted(bytes, i, val_end);
                        pairs.push((key, value));
                        i = val_end;
                    }
                    Some(b'{') | Some(b'[') => {
                        pairs.push((key, ""));
                        let mut nested = 1u32;
                        i += 1;
                        while i < bytes.len() && nested > 0 {
                            match bytes[i] {
                                b'"' => {
                                    i = skip_string(bytes, i);
                                    continue;
                                }
                                b'{' | b'[' => nested += 1,
                                b'}' | b']' => nested -= 1,
                                _ => {}
                            }
                            i += 1;
                        }
                    }
                    _ => {
                        pairs.push((key, ""));
                        while i < bytes.len() && bytes[i] != b',' && bytes[i] != b'}' {
                            i += 1;
                        }
                    }
                }
                // `i` already sits just past the value (or at the
                // terminating `,`/`}`, which the outer loop still needs to
                // see), so skip straight to the next iteration instead of
                // falling through to the unconditional `i += 1` below.
                continue;
            }
            b'}' if depth == 1 => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    pairs
}

/// True when the document's top-level keys look like a JSON Schema rather
/// than a DataContractGate contract or an ODCS document: a `$schema` key, or
/// `type: object` paired with `properties`. A JSON Schema that happens to
/// also carry top-level `name` and `version` strings (both valid `Contract`
/// fields) would otherwise parse into a contract with an empty ontology and
/// pass every event — the live bug this importer fixes — so callers must
/// check this before plain `Contract` parsing, not after.
///
/// Returns `false` when a top-level `ontology` key is present (native
/// contracts win — see [`normalize_contract_yaml_with`]'s precedence note)
/// or when the document already looks like ODCS ([`looks_like_odcs`]).
///
/// Read from the top-level keys only, so a native contract whose *nested*
/// `ontology.entities[].properties` happen to contain `type`/`properties`
/// keys is not mistaken for a JSON Schema document. No YAML/JSON
/// deserialization of the (untrusted) body at all — flow-style documents
/// get a depth-aware scan ([`flow_top_level_pairs`]), block-style ones get
/// the existing line-oriented [`top_level_pairs`] scan.
pub fn looks_like_json_schema(yaml: &str) -> bool {
    let body = skip_yaml_preamble(yaml);
    if body.starts_with('{') {
        let pairs = flow_top_level_pairs(body);
        if pairs.iter().any(|(k, _)| *k == "ontology") {
            return false;
        }
        return pairs.iter().any(|(k, _)| *k == "$schema")
            || (pairs.iter().any(|(k, v)| *k == "type" && *v == "object")
                && pairs.iter().any(|(k, _)| *k == "properties"));
    }
    let pairs = top_level_pairs(yaml);
    if pairs.iter().any(|(k, _)| *k == "ontology") || looks_like_odcs(yaml) {
        return false;
    }
    pairs.iter().any(|(k, _)| *k == "$schema")
        || (pairs.iter().any(|(k, v)| *k == "type" && *v == "object")
            && pairs.iter().any(|(k, _)| *k == "properties"))
}

/// `true` when a document that [`looks_like_json_schema`] *also* carries a
/// top-level `name` or `version` key — both valid `Contract` fields, and
/// exactly the shape of the live bug this importer fixes (a plain JSON
/// Schema with `name`/`version` added so it would clear the old `Contract`
/// parse). Converting it outright would be guessing at user intent, so
/// [`normalize_contract_yaml_with`] rejects it instead of picking a side.
fn json_schema_ambiguous_with_native_markers(yaml: &str) -> bool {
    let body = skip_yaml_preamble(yaml);
    let pairs = if body.starts_with('{') {
        flow_top_level_pairs(body)
    } else {
        top_level_pairs(yaml)
    };
    pairs.iter().any(|(k, _)| *k == "name" || *k == "version")
}

/// Accept native DataContractGate YAML, an ODCS v3.x document, or a
/// standalone JSON Schema document and return the native contract YAML.
/// Native input comes back unchanged. The second value lists anything that
/// did not map cleanly (ODCS) or any non-fatal conversion notes (JSON
/// Schema — unenforced `format`s, etc.).
pub fn normalize_contract_yaml(
    yaml: &str,
) -> Result<(std::borrow::Cow<'_, str>, Vec<String>), String> {
    normalize_contract_yaml_with(yaml, None)
}

/// [`normalize_contract_yaml`] with a `schema_object` choice for ODCS
/// documents that have several schema objects (see [`import_odcs_with`]).
/// Ignored for native YAML and for JSON Schema input.
///
/// Precedence: native (has `ontology`) wins first, then ODCS, then JSON
/// Schema — so an already-stored native contract that happens to also look
/// ODCS- or JSON-Schema-ish on some incidental top-level key is never
/// reinterpreted. This conversion applies only to incoming writes; stored
/// versions are loaded as plain native YAML and never run back through here.
pub fn normalize_contract_yaml_with<'a>(
    yaml: &'a str,
    schema_object: Option<&str>,
) -> Result<(std::borrow::Cow<'a, str>, Vec<String>), String> {
    if looks_like_odcs(yaml) {
        let r = import_odcs_with(yaml, schema_object).map_err(|e| format!("ODCS import: {e}"))?;
        return Ok((std::borrow::Cow::Owned(r.yaml_content), r.warnings));
    }
    if looks_like_json_schema(yaml) {
        if json_schema_ambiguous_with_native_markers(yaml) {
            return Err(
                "This document mixes JSON Schema markers (`type: object` / `properties` / \
                 `$schema`) with a top-level `name` or `version` key, which makes it ambiguous \
                 whether this is a JSON Schema document or a native DataContractGate contract. \
                 Use the `json_schema` request field instead of putting it in `yaml_content` \
                 (its `name` comes from the request, not the document), or remove the top-level \
                 `name`/`version` keys from the pasted schema."
                    .to_string(),
            );
        }
        let value: serde_json::Value =
            serde_yaml::from_str(yaml).map_err(|e| format!("failed to parse JSON Schema: {e}"))?;
        let name = value
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("schema");
        let result =
            crate::json_schema::convert(name, "1.0", &value).map_err(|e| e.to_message())?;
        return Ok((
            std::borrow::Cow::Owned(result.yaml_content),
            result.warnings,
        ));
    }
    Ok((std::borrow::Cow::Borrowed(yaml), Vec::new()))
}

/// Parse contract YAML (native or ODCS v3.x) into a [`Contract`].
pub fn parse_contract_yaml(yaml: &str) -> Result<Contract, String> {
    parse_contract_yaml_with_notes(yaml).map(|(c, _)| c)
}

/// Like [`parse_contract_yaml`], also returning ODCS import notes.
pub fn parse_contract_yaml_with_notes(yaml: &str) -> Result<(Contract, Vec<String>), String> {
    parse_contract_yaml_with(yaml, None)
}

/// [`parse_contract_yaml_with_notes`] with a `schema_object` choice.
pub fn parse_contract_yaml_with(
    yaml: &str,
    schema_object: Option<&str>,
) -> Result<(Contract, Vec<String>), String> {
    let (native, notes) = normalize_contract_yaml_with(yaml, schema_object)?;
    let contract: Contract = serde_yaml::from_str(&native).map_err(|e| e.to_string())?;
    Ok((contract, notes))
}

/// Accept `v3.1.0` and `v3.2.0`, and any other `v3.*` string, so a document
/// that imported before property-level enums landed still imports. A missing
/// `apiVersion` is allowed. A non-string value is rejected. Non-3.x versions
/// are rejected.
fn check_api_version(doc: &Mapping) -> Result<(), String> {
    let Some(api) = doc.get("apiVersion") else {
        return Ok(());
    };
    let Some(version) = api.as_str() else {
        return Err("ODCS apiVersion must be a string".to_string());
    };
    if version.starts_with("v3.") {
        return Ok(());
    }
    Err(format!(
        "unsupported ODCS apiVersion {version:?}; supported: v3.1.0, v3.2.0"
    ))
}

// ── Mode A (lossless) ────────────────────────────────────────────────────────

fn import_mode_a(doc: &Mapping, version: String) -> Result<ImportResult, String> {
    let ontology = root_extension(doc, "x-contractgate-ontology")
        .ok_or_else(|| {
            "ODCS document has x-contractgate-version but is missing \
             x-contractgate-ontology"
                .to_string()
        })?
        .clone();
    // Tools whose custom-property values must be strings (OpenMetadata
    // 2.0.x) carry the subtree as serialized YAML/JSON text.
    let ontology = match ontology {
        Value::String(text) => serde_yaml::from_str(&text)
            .map_err(|e| format!("x-contractgate-ontology string is not YAML: {e}"))?,
        other => other,
    };

    // The ODCS document's top-level `version` is the version row (export
    // writes it from the row); make the embedded contract agree with it.
    let mut ontology = ontology;
    if let Value::Mapping(m) = &mut ontology {
        m.insert(v_str("version"), v_str(version.clone()));
    }
    // Re-serialize the ontology subtree to a YAML string.  Key ordering may
    // differ from the original, but the Contract is semantically identical.
    let yaml_content = serde_yaml::to_string(&ontology)
        .map_err(|e| format!("failed to serialize x-contractgate-ontology: {e}"))?;

    let _: Contract = serde_yaml::from_str(&yaml_content)
        .map_err(|e| format!("x-contractgate-ontology is not a valid Contract: {e}"))?;

    Ok(ImportResult {
        version,
        yaml_content,
        import_source: ImportSource::Odcs,
        warnings: Vec::new(),
    })
}

// ── Mode B (stripped / foreign ODCS) ─────────────────────────────────────────

fn import_mode_b(
    doc: &Mapping,
    version: String,
    schema_object: Option<&str>,
) -> Result<ImportResult, String> {
    let schema_seq = doc
        .get("schema")
        .and_then(|v| v.as_sequence())
        .ok_or_else(|| {
            "ODCS document has no 'schema' array; DataContractGate reads fields from \
             schema[].properties[]"
                .to_string()
        })?;

    let object_name = |v: &Value| -> String {
        v.as_mapping()
            .and_then(|m| m.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("?")
            .to_string()
    };
    // Which schema object: by name, physicalName or id when asked, else the first.
    let idx = match schema_object {
        None => 0,
        Some(want) => schema_seq
            .iter()
            .position(|o| {
                o.as_mapping().is_some_and(|m| {
                    ["name", "physicalName", "id"]
                        .iter()
                        .any(|k| m.get(*k).and_then(|v| v.as_str()) == Some(want))
                })
            })
            .ok_or_else(|| {
                let names: Vec<String> = schema_seq.iter().map(object_name).collect();
                format!(
                    "schema object '{want}' not found; this document has: {}",
                    names.join(", ")
                )
            })?,
    };
    let schema0 = schema_seq
        .get(idx)
        .and_then(|v| v.as_mapping())
        .ok_or_else(|| {
            "ODCS 'schema' array is empty or its first entry is not a mapping".to_string()
        })?;

    // Contract name: dataProduct › schema object name › root name (the order
    // existing imports already use).
    let name = doc
        .get("dataProduct")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| schema0.get("name").and_then(|v| v.as_str()))
        .or_else(|| doc.get("name").and_then(|v| v.as_str()))
        .unwrap_or("imported_contract")
        .to_string();

    let description = description_text(doc.get("description"))
        .or_else(|| description_text(schema0.get("description")));

    let props = schema0
        .get("properties")
        .and_then(|v| v.as_sequence())
        .filter(|p| !p.is_empty())
        .ok_or_else(|| {
            format!(
                "ODCS schema[{idx}] ('{}') has no properties; nothing to validate. \
                 Add schema[{idx}].properties[] with a name and logicalType per field",
                schema0.get("name").and_then(|v| v.as_str()).unwrap_or("?")
            )
        })?;
    let entities = unflatten_odcs_properties(props)?;
    let quality = extract_quality_rules_from_props(props);

    let mut warnings = Vec::new();
    let bare_bounds = bare_min_max_fields(props);
    if !bare_bounds.is_empty() {
        warnings.push(format!(
            "bare 'minimum'/'maximum' on {} are not part of the ODCS v3.x schema \
             (SchemaBaseProperty has no such field; only logicalTypeOptions is open for \
             implementation metadata) and are ignored. Use logicalTypeOptions.minimum / \
             logicalTypeOptions.maximum instead",
            bare_bounds.join(", ")
        ));
    }
    // The note is for the default (first object). An explicit schema_object
    // means the caller already chose, so it is not repeated.
    if schema_seq.len() > 1 && schema_object.is_none() {
        let used = schema0
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("schema[0]");
        let skipped: Vec<String> = schema_seq
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != idx)
            .map(|(_, o)| object_name(o))
            .collect();
        warnings.push(format!(
            "ODCS schema has {} objects; imported '{}' (schema[{}]) and ignored: {}. \
             Pick another with schema_object (--schema-object on the CLI)",
            schema_seq.len(),
            used,
            idx,
            skipped.join(", ")
        ));
    }
    let key_cols: Vec<&str> = props
        .iter()
        .filter_map(|p| p.as_mapping())
        .filter(|m| m.get("primaryKey").and_then(|v| v.as_bool()) == Some(true))
        .filter_map(|m| m.get("name").and_then(|v| v.as_str()))
        .collect();
    if key_cols.len() > 1 {
        warnings.push(format!(
            "composite primary key ({}): each column is required, but uniqueness of the \
             combination is not enforced (uniqueness rules cover one field)",
            key_cols.join(", ")
        ));
    }
    let has_relationships = schema0.contains_key("relationships")
        || props
            .iter()
            .filter_map(|p| p.as_mapping())
            .any(|m| m.contains_key("relationships"));
    if has_relationships {
        warnings.push(
            "relationships (foreign keys) are not enforced: a contract validates one object's \
             events and has no lookup into another"
                .to_string(),
        );
    }

    let compliance_mode = root_extension(doc, "x-contractgate-compliance-mode")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let contract = Contract {
        version: version.clone(),
        name,
        description,
        compliance_mode,
        egress_leakage_mode: EgressLeakageMode::Off,
        envelope: None,
        null_as_absent: false,
        ontology: Ontology { entities },
        glossary: vec![],
        metrics: vec![],
        quality,
        on_fail: crate::contract::OnFailMode::Quarantine,
        on_fail_locked: false,
        quarantine_guard: crate::contract::QuarantineGuardConfig::default(),
        cross_field: Vec::new(),
    };

    let yaml_content = serde_yaml::to_string(&contract)
        .map_err(|e| format!("failed to serialize reconstructed Contract: {e}"))?;

    Ok(ImportResult {
        version,
        yaml_content,
        import_source: ImportSource::OdcsStripped,
        warnings,
    })
}

/// Collect quality rules across `schema[0].properties[]`.  The dot-notation
/// property name is stamped onto each rule; `unique: true` adds a batch
/// uniqueness rule when `quality[]` didn't already declare one.
fn extract_quality_rules_from_props(props: &[Value]) -> Vec<QualityRule> {
    let mut all_rules: Vec<QualityRule> = Vec::new();
    let pk_count = props
        .iter()
        .filter_map(|p| p.as_mapping())
        .filter(|m| m.get("primaryKey").and_then(|v| v.as_bool()) == Some(true))
        .count();
    for p in props {
        let Some(m) = p.as_mapping() else { continue };
        let Some(name) = m.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut rules = m
            .get("quality")
            .and_then(|v| v.as_sequence())
            .map(|q| odcs_quality_to_rules(name, q))
            .unwrap_or_default();
        // `primaryKey` on its own implies unique when it is the only key
        // column; a composite key has no single-column uniqueness.
        let unique = m.get("unique").and_then(|v| v.as_bool()) == Some(true)
            || (m.get("primaryKey").and_then(|v| v.as_bool()) == Some(true) && pk_count == 1);
        if unique
            && !rules
                .iter()
                .any(|r| r.rule_type == QualityRuleType::Uniqueness)
        {
            rules.push(QualityRule {
                field: name.to_string(),
                rule_type: QualityRuleType::Uniqueness,
                description: None,
                max_age_seconds: None,
                scope: Some(UniqueScope::Batch),
                threshold: None,
            });
        }
        all_rules.extend(rules);
    }
    all_rules
}

/// Convert an ODCS `properties` list into field definitions.
///
/// Each property `name` is a literal column name. Dots and brackets stay in
/// the name (`Rate.x`, `Amount [A]`). They are not a nested path. Real
/// nesting comes from a property with `logicalType: object` and its own
/// `properties` list, or from `items` on an array. DataContractGate's own
/// exports still round-trip nested objects in Mode A, because that path
/// reads the embedded ontology rather than these names.
fn unflatten_odcs_properties(props: &[Value]) -> Result<Vec<FieldDefinition>, String> {
    let mut fields = Vec::new();
    for p in props {
        let m = p
            .as_mapping()
            .ok_or_else(|| "ODCS property entry is not a mapping".to_string())?;
        let name = m
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "ODCS property missing 'name'".to_string())?;
        fields.push(odcs_prop_to_field(m, name)?);
    }
    Ok(fields)
}

/// Property (and nested object/array item) names that set `minimum` or
/// `maximum` directly on the property, rather than under
/// `logicalTypeOptions`. The official ODCS v3.x `SchemaBaseProperty` schema
/// has `unevaluatedProperties: false` and does not list `minimum` /
/// `maximum` among its allowed keys (only the open `logicalTypeOptions`
/// object carries that kind of metadata), so a bare `minimum` / `maximum`
/// is silently dropped by this importer and should be flagged.
fn bare_min_max_fields(props: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    collect_bare_min_max(props, &mut out);
    out
}

fn collect_bare_min_max(props: &[Value], out: &mut Vec<String>) {
    for p in props {
        let Some(m) = p.as_mapping() else { continue };
        let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("item");
        if m.contains_key("minimum") || m.contains_key("maximum") {
            out.push(name.to_string());
        }
        if let Some(nested) = m.get("properties").and_then(|v| v.as_sequence()) {
            collect_bare_min_max(nested, out);
        }
        if let Some(item) = m.get("items") {
            collect_bare_min_max(std::slice::from_ref(item), out);
        }
    }
}

fn yaml_to_json_values(seq: &[Value]) -> Vec<serde_json::Value> {
    seq.iter()
        .map(|v| match v {
            // ODCS v3.2 enum form: `- value: x`
            Value::Mapping(m) if m.contains_key("value") => {
                m.get("value").cloned().unwrap_or(Value::Null)
            }
            other => other.clone(),
        })
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect()
}

/// One ODCS v3.2 enum entry: a scalar, or an `EnumValue` object
/// (`value` plus optional `label` / `description`). Metadata is not part of
/// the allowed value. Nested objects and arrays are not allowed values.
fn odcs_enum_item(v: &Value) -> Option<serde_json::Value> {
    let raw = match v {
        Value::Mapping(m) => m.get("value")?.clone(),
        Value::Sequence(_) => return None,
        other => other.clone(),
    };
    let json = match raw {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(b),
        Value::String(s) => serde_json::Value::String(s),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_json::Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                serde_json::Value::Number(u.into())
            } else {
                serde_json::to_value(n).ok()?
            }
        }
        other => {
            let json = serde_json::to_value(other).ok()?;
            if json.is_object() || json.is_array() {
                return None;
            }
            json
        }
    };
    Some(json)
}

/// Property-level `enum` from ODCS v3.2.0 (and the same list when a producer
/// still puts it on `logicalTypeOptions` or a custom property named `enum`).
///
/// Official items are `{ value: ... }`. Scalar lists are accepted as well:
/// string, number, and boolean entries, which `datacontract` import/export
/// still writes. An empty list is treated as absent so a later
/// `invalidValues` / `validValues` rule can still fill the constraint.
fn parse_odcs_enum(v: Option<&Value>) -> Option<Vec<serde_json::Value>> {
    let seq = v.and_then(|v| v.as_sequence())?;
    let values: Vec<serde_json::Value> = seq.iter().filter_map(odcs_enum_item).collect();
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

/// Parse a single ODCS property mapping into a CG `FieldDefinition`.
/// ODCS-native fields are read first; `x-cg-*` customProperties override.
fn odcs_prop_to_field(m: &Mapping, full_name: &str) -> Result<FieldDefinition, String> {
    let logical = custom_prop_value(m, "x-cg-type")
        .and_then(|v| v.as_str())
        .or_else(|| m.get("logicalType").and_then(|v| v.as_str()));
    // No logicalType (it is optional in practice): fall back to the SQL-ish
    // physicalType, then to string.
    let field_type = match logical {
        Some(l) => logical_to_field_type(l),
        None => m
            .get("physicalType")
            .and_then(|v| v.as_str())
            .map(physical_to_field_type)
            .unwrap_or(FieldType::String),
    };

    // A primary key column is never null.
    let required = m.get("required").and_then(|v| v.as_bool()).unwrap_or(false)
        || m.get("primaryKey").and_then(|v| v.as_bool()) == Some(true);

    // ── ODCS-native constraints ──────────────────────────────────────────────
    let opts = m.get("logicalTypeOptions").and_then(|v| v.as_mapping());
    let opt = |k: &str| opts.and_then(|o| o.get(k));
    let mut pattern = opt("pattern").and_then(|v| v.as_str()).map(String::from);
    let mut min_length = opt("minLength")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let mut max_length = opt("maxLength")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    // `physicalType: varchar(18)` (or `char`, `nvarchar`, ...) sets a max
    // length too, when `logicalTypeOptions.maxLength` did not already set
    // one. Types with a numeric arg that already map to a non-string
    // FieldType (`decimal(10,2)`, `numeric(10,2)`) are matched by
    // `physical_to_field_type` before reaching the default String case, so
    // this only fires for genuinely string-ish physical types.
    if max_length.is_none() && field_type == FieldType::String {
        max_length = m
            .get("physicalType")
            .and_then(|v| v.as_str())
            .and_then(physical_type_length);
    }
    // Date bounds are strings in ODCS; only numeric bounds map to CG min/max.
    let mut min = opt("minimum").and_then(|v| v.as_f64());
    let mut max = opt("maximum").and_then(|v| v.as_f64());
    let mut format = opt("format").and_then(|v| v.as_str()).map(String::from);
    let mut distribution: Option<Distribution> = None;
    if field_type == FieldType::Date && format.as_deref() == Some(CG_DATE_FORMAT) {
        format = None; // CG's built-in date format
    }
    // Precedence matches datacontract-cli v1.2.0: property `enum`, then
    // `logicalTypeOptions.enum`, then a custom property named `enum`, then
    // the ODCS v3.1 `invalidValues` / `validValues` rule. `x-cg-enum` still
    // wins below, so a DataContractGate export re-imports losslessly.
    let mut allowed_values = parse_odcs_enum(m.get("enum"))
        .or_else(|| parse_odcs_enum(opt("enum")))
        .or_else(|| parse_odcs_enum(custom_prop_value(m, "enum")));
    // invalidValues library rules carry validValues / pattern (ODCS v3.1 has
    // no property-level enum).
    if let Some(qs) = m.get("quality").and_then(|v| v.as_sequence()) {
        for q in qs.iter().filter_map(|q| q.as_mapping()) {
            if q.get("metric").and_then(|v| v.as_str()) != Some("invalidValues") {
                continue;
            }
            let Some(args) = q.get("arguments").and_then(|v| v.as_mapping()) else {
                continue;
            };
            if allowed_values.is_none() {
                allowed_values = args
                    .get("validValues")
                    .and_then(|v| v.as_sequence())
                    .map(|s| yaml_to_json_values(s));
            }
            if pattern.is_none() {
                pattern = args
                    .get("pattern")
                    .and_then(|v| v.as_str())
                    .map(String::from);
            }
        }
    }

    // ── x-cg-* customProperties win ──────────────────────────────────────────
    if let Some(customs) = m.get("customProperties").and_then(|v| v.as_sequence()) {
        for cp in customs {
            let Some(cp_map) = cp.as_mapping() else {
                continue;
            };
            let Some(prop_key) = cp_map.get("property").and_then(|v| v.as_str()) else {
                continue;
            };
            let val = cp_map.get("value");
            match prop_key {
                "x-cg-pattern" => {
                    pattern = val.and_then(|v| v.as_str()).map(String::from);
                }
                "x-cg-enum" => {
                    if let Some(seq) = val.and_then(|v| v.as_sequence()) {
                        allowed_values = Some(yaml_to_json_values(seq));
                    }
                }
                "x-cg-min" => min = val.and_then(|v| v.as_f64()),
                "x-cg-max" => max = val.and_then(|v| v.as_f64()),
                "x-cg-min-length" => {
                    min_length = val.and_then(|v| v.as_u64()).map(|n| n as usize);
                }
                "x-cg-max-length" => {
                    max_length = val.and_then(|v| v.as_u64()).map(|n| n as usize);
                }
                "x-cg-format" => format = val.and_then(|v| v.as_str()).map(String::from),
                // Synth-only hint; a bad value is an error, not silently dropped.
                "x-cg-distribution" => {
                    if let Some(v) = val.filter(|v| !v.is_null()) {
                        distribution = Some(Distribution::from_value(v).map_err(|e| {
                            format!("property '{full_name}': x-cg-distribution: {e}")
                        })?);
                    }
                }
                // Transform kind/style not reconstructed in Mode B —
                // transform secrets (salt) are absent; review required (D-002).
                _ => {}
            }
        }
    }

    // ODCS v3 nests object fields natively under `properties[]` and array
    // element schemas under `items`; convert both recursively.
    let properties = match m.get("properties").and_then(|v| v.as_sequence()) {
        Some(seq) if field_type == FieldType::Object => Some(unflatten_odcs_properties(seq)?),
        _ => None,
    };
    let items = match m.get("items").and_then(|v| v.as_mapping()) {
        Some(im) if field_type == FieldType::Array => {
            let item_name = im.get("name").and_then(|v| v.as_str()).unwrap_or("item");
            Some(Box::new(odcs_prop_to_field(im, item_name)?))
        }
        _ => None,
    };

    Ok(FieldDefinition {
        nullable: false,
        strict_object: false,
        distribution,
        name: full_name.to_string(),
        field_type,
        required,
        pattern,
        allowed_values,
        min,
        max,
        min_length,
        max_length,
        properties,
        items,
        transform: None,
        format,
    })
}

// ---------------------------------------------------------------------------
// Import request / response API types (wired in main.rs)
// ---------------------------------------------------------------------------

/// Request body for `POST /contracts/import`.
#[derive(Debug, serde::Deserialize)]
pub struct ImportOdcsRequest {
    /// Raw ODCS YAML document.
    pub odcs_yaml: String,
    /// For a document with several `schema` objects: which one to import, by
    /// name. The first when absent.
    #[serde(default)]
    pub schema_object: Option<String>,
    /// Optional contract identity name override.  When absent, the importer
    /// reads `dataProduct` (or `schema[0].name`) from the ODCS document.
    #[serde(default)]
    pub name_override: Option<String>,
    /// Import as a new version on this existing contract (must be owned by
    /// the caller). Alias: `contract_id`.
    #[serde(default)]
    pub target_contract_id: Option<uuid::Uuid>,
    /// Alias of `target_contract_id`.
    #[serde(default)]
    pub contract_id: Option<uuid::Uuid>,
    /// Org id for multi-tenant scoping (passed through from the auth layer).
    #[serde(default)]
    #[allow(dead_code)]
    pub org_id: Option<uuid::Uuid>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn v_str(s: impl Into<String>) -> Value {
    Value::String(s.into())
}

fn custom_prop(key: &str, value: Value) -> Value {
    let mut m = Mapping::new();
    m.insert(v_str("property"), v_str(key));
    m.insert(v_str("value"), value);
    Value::Mapping(m)
}

fn num(v: f64) -> Value {
    serde_yaml::to_value(v).unwrap_or(Value::Null)
}

fn json_seq(vals: &[serde_json::Value]) -> Value {
    Value::Sequence(
        vals.iter()
            .map(|v| serde_yaml::to_value(v).unwrap_or(Value::Null))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HEADER: &str = "\
kind: DataContract
id: fx
version: \"1.0.0\"
status: active
schema:
  - name: fx
    properties:
";

    fn imported(yaml: &str) -> Contract {
        let result = import_odcs(yaml).unwrap_or_else(|err| panic!("import: {err}"));
        serde_yaml::from_str(&result.yaml_content).unwrap_or_else(|err| panic!("contract: {err}"))
    }

    fn field_named(yaml_body: &str) -> FieldDefinition {
        let contract = imported(&format!("apiVersion: v3.2.0\n{HEADER}{yaml_body}"));
        contract
            .ontology
            .entities
            .into_iter()
            .next()
            .expect("one field")
    }

    fn allowed(body: &str) -> Option<Vec<serde_json::Value>> {
        field_named(body).allowed_values
    }

    #[test]
    fn v31_and_v32_api_versions_import() {
        for api in ["v3.1.0", "v3.2.0", "v3.0.2"] {
            let yaml = format!(
                "apiVersion: {api}\n{HEADER}      - name: id\n        logicalType: string\n"
            );
            let contract = imported(&yaml);
            assert_eq!(contract.ontology.entities[0].name, "id", "{api}");
        }
    }

    #[test]
    fn missing_api_version_still_imports() {
        let yaml = format!("{HEADER}      - name: id\n        logicalType: string\n");
        let contract = imported(&yaml);
        assert_eq!(contract.ontology.entities[0].name, "id");
    }

    #[test]
    fn non_string_and_non_v3_api_versions_are_rejected() {
        let bad_type =
            format!("apiVersion: true\n{HEADER}      - name: id\n        logicalType: string\n");
        let type_err = match import_odcs(&bad_type) {
            Err(err) => err,
            Ok(_) => panic!("bool apiVersion must be rejected"),
        };
        assert!(type_err.contains("must be a string"), "{type_err}");

        let bad_major = format!(
            "apiVersion: \"2.2.2\"\n{HEADER}      - name: id\n        logicalType: string\n"
        );
        let major_err = match import_odcs(&bad_major) {
            Err(err) => err,
            Ok(_) => panic!("v2.2.2 must be rejected"),
        };
        assert!(
            major_err.contains("unsupported ODCS apiVersion"),
            "{major_err}"
        );
        assert!(major_err.contains("v3.1.0"), "{major_err}");
        assert!(major_err.contains("v3.2.0"), "{major_err}");
    }

    #[test]
    fn scalar_string_enum_and_value_objects_map_to_field_enum() {
        assert_eq!(
            allowed("      - name: currency\n        logicalType: string\n        enum: [\"USD\", \"EUR\", \"GBP\"]\n"),
            Some(vec![json!("USD"), json!("EUR"), json!("GBP")])
        );
        assert_eq!(
            allowed(
                "      - name: currency\n        logicalType: string\n        enum:\n          - value: USD\n            label: US Dollar\n          - value: EUR\n            description: Euro\n"
            ),
            Some(vec![json!("USD"), json!("EUR")])
        );
    }

    #[test]
    fn v31_property_enum_is_accepted() {
        let yaml = format!(
            "apiVersion: v3.1.0\n{HEADER}      - name: currency\n        logicalType: string\n        enum:\n          - USD\n          - EUR\n"
        );
        let contract = imported(&yaml);
        assert_eq!(
            contract.ontology.entities[0].allowed_values,
            Some(vec![json!("USD"), json!("EUR")])
        );
    }

    #[test]
    fn empty_enum_array_is_absent_and_falls_through_to_valid_values() {
        assert_eq!(
            allowed("      - name: status\n        logicalType: string\n        enum: []\n"),
            None
        );
        assert_eq!(
            allowed(
                "      - name: status\n        logicalType: string\n        enum: []\n        quality:\n          - metric: invalidValues\n            arguments:\n              validValues: [open, closed]\n"
            ),
            Some(vec![json!("open"), json!("closed")])
        );
        assert_eq!(
            allowed(
                "      - name: status\n        logicalType: string\n        enum:\n          - label: ignored\n          - value:\n              nested: true\n        quality:\n          - metric: invalidValues\n            arguments:\n              validValues: [kept]\n"
            ),
            Some(vec![json!("kept")])
        );
    }

    #[test]
    fn mixed_and_duplicate_enum_values_keep_order() {
        assert_eq!(
            allowed(
                "      - name: status\n        logicalType: string\n        enum:\n          - pending\n          - value: pending\n            label: Pending\n          - value: shipped\n          - value:\n              nested: drop\n          - cancelled\n          - cancelled\n"
            ),
            Some(vec![
                json!("pending"),
                json!("pending"),
                json!("shipped"),
                json!("cancelled"),
                json!("cancelled"),
            ])
        );
    }

    #[test]
    fn integer_and_boolean_enum_values_keep_their_types() {
        assert_eq!(
            allowed(
                "      - name: priority\n        logicalType: integer\n        enum:\n          - value: 1\n          - value: 2\n"
            ),
            Some(vec![json!(1), json!(2)])
        );
        assert_eq!(
            allowed(
                "      - name: active\n        logicalType: boolean\n        enum: [true, false]\n"
            ),
            Some(vec![json!(true), json!(false)])
        );
    }

    #[test]
    fn property_enum_beats_quality_valid_values_and_option_fallbacks() {
        assert_eq!(
            allowed(
                "      - name: currency\n        logicalType: string\n        enum: [\"USD\"]\n        logicalTypeOptions:\n          enum: [\"EUR\"]\n        quality:\n          - metric: invalidValues\n            arguments:\n              validValues: [\"GBP\"]\n        customProperties:\n          - property: enum\n            value: [\"JPY\"]\n"
            ),
            Some(vec![json!("USD")])
        );
        assert_eq!(
            allowed(
                "      - name: channel\n        logicalType: string\n        logicalTypeOptions:\n          enum: [web, mobile]\n        quality:\n          - metric: invalidValues\n            arguments:\n              validValues: [store]\n"
            ),
            Some(vec![json!("web"), json!("mobile")])
        );
        assert_eq!(
            allowed(
                "      - name: region\n        logicalType: string\n        customProperties:\n          - property: enum\n            value: [us, eu]\n"
            ),
            Some(vec![json!("us"), json!("eu")])
        );
    }

    #[test]
    fn x_cg_enum_beats_property_enum_and_valid_values() {
        assert_eq!(
            allowed(
                "      - name: winner\n        logicalType: string\n        enum: [property]\n        quality:\n          - metric: invalidValues\n            arguments:\n              validValues: [quality]\n        customProperties:\n          - property: x-cg-enum\n            value: [extension]\n"
            ),
            Some(vec![json!("extension")])
        );
    }

    #[test]
    fn property_enum_fills_when_quality_rule_has_pattern_only() {
        let field = field_named(
            "      - name: code\n        logicalType: string\n        enum: [\"A\", \"B\"]\n        quality:\n          - metric: invalidValues\n            arguments:\n              pattern: \"^[A-Z]$\"\n",
        );
        assert_eq!(field.allowed_values, Some(vec![json!("A"), json!("B")]));
        assert_eq!(field.pattern.as_deref(), Some("^[A-Z]$"));
    }

    #[test]
    fn quality_valid_values_apply_when_no_property_enum_is_present() {
        let yaml = format!(
            "apiVersion: v3.1.0\n{HEADER}      - name: status\n        logicalType: string\n        quality:\n          - metric: invalidValues\n            arguments:\n              validValues: [open, shipped]\n"
        );
        let contract = imported(&yaml);
        assert_eq!(
            contract.ontology.entities[0].allowed_values,
            Some(vec![json!("open"), json!("shipped")])
        );
    }

    #[test]
    fn nested_property_enum_is_imported() {
        let yaml = format!(
            "apiVersion: v3.2.0\n{HEADER}      - name: price\n        logicalType: object\n        properties:\n          - name: currency\n            logicalType: string\n            enum:\n              - value: USD\n              - value: EUR\n"
        );
        let contract = imported(&yaml);
        let nested = contract.ontology.entities[0]
            .properties
            .as_ref()
            .expect("nested");
        assert_eq!(
            nested[0].allowed_values,
            Some(vec![json!("USD"), json!("EUR")])
        );
    }

    // ---- JSON Schema detection in yaml_content (RFC scope B.2) ---------------

    #[test]
    fn looks_like_json_schema_detects_type_object_and_schema_dollar() {
        assert!(looks_like_json_schema(
            "{\"type\": \"object\", \"properties\": {\"id\": {\"type\": \"string\"}}}"
        ));
        assert!(looks_like_json_schema(
            "type: object\nproperties:\n  id:\n    type: string\n"
        ));
        assert!(looks_like_json_schema(
            "$schema: \"https://json-schema.org/draft/2020-12/schema\"\ntype: object\n"
        ));
    }

    #[test]
    fn looks_like_json_schema_defers_to_native_ontology() {
        assert!(!looks_like_json_schema(
            "version: \"1.0\"\nname: x\nontology:\n  entities: []\n"
        ));
    }

    #[test]
    fn looks_like_json_schema_defers_to_odcs() {
        let odcs_doc =
            format!("apiVersion: v3.1.0\n{HEADER}      - name: id\n        logicalType: string\n");
        assert!(!looks_like_json_schema(&odcs_doc));
    }

    #[test]
    fn normalize_converts_plain_json_schema_in_yaml_content() {
        let schema = "type: object\nrequired: [id]\nproperties:\n  id:\n    type: string\n";
        let (native, warnings) = normalize_contract_yaml(schema).expect("conversion must succeed");
        assert!(warnings.is_empty());
        let contract: Contract = serde_yaml::from_str(&native).expect("valid native YAML");
        assert_eq!(contract.ontology.entities[0].name, "id");
        assert!(contract.ontology.entities[0].required);
    }

    #[test]
    fn normalize_rejects_json_schema_mixed_with_top_level_name_and_version() {
        // Exactly the live bug shape: a plain JSON Schema with `name`/
        // `version` added so it would (previously) clear the old
        // `Contract` parse and silently pass every event.
        let doc =
            "name: invoice\nversion: \"1.0\"\ntype: object\nproperties:\n  id:\n    type: string\n";
        let err = normalize_contract_yaml(doc).unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
    }

    #[test]
    fn normalize_leaves_native_yaml_untouched() {
        let native = "version: \"1.0\"\nname: x\nontology:\n  entities:\n    - name: id\n      type: string\n";
        let (out, warnings) = normalize_contract_yaml(native).unwrap();
        assert_eq!(out.as_ref(), native);
        assert!(warnings.is_empty());
    }

    #[test]
    fn normalize_rejects_unsupported_json_schema_keywords_with_pointer() {
        let doc = "type: object\nproperties:\n  a:\n    oneOf:\n      - type: string\n      - type: integer\n";
        let err = normalize_contract_yaml(doc).unwrap_err();
        assert!(err.contains("/properties/a/oneOf"), "{err}");
    }
}
