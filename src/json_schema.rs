//! JSON Schema → native DataContractGate YAML importer.
//!
//! Converts a standalone JSON Schema document (the kind an LLM structured
//! output call or a Pydantic model already emits) into a native `Contract`,
//! so the one shared validation engine (`validation.rs`) runs against it —
//! no second validator, no silently-accepted subset.
//!
//! Only a deliberately bounded subset of JSON Schema is supported (see the
//! `README`-style mapping table in the project scope doc). Anything outside
//! that subset is rejected with the JSON Pointer(s) of the offending
//! keyword(s) rather than silently ignored — a schema that declares
//! `additionalProperties: false` or `oneOf` must never be converted into a
//! contract that quietly accepts data the original schema forbids.
//!
//! ## Supported subset
//!
//! - Root `type: object` with `properties` / `required`.
//! - `string`, `integer`, `number`, `boolean`, nested `object`, `array`
//!   (single `items` schema, recursive).
//! - `enum` / scalar `const` (string, number, boolean only).
//! - `minimum` / `maximum` (and the numeric, non-legacy `exclusiveMinimum` /
//!   `exclusiveMaximum` on integers only).
//! - `minLength`, `maxLength`, `pattern` (compiled as a Rust regex; a
//!   pattern using lookaround or backreferences is rejected, not silently
//!   downgraded).
//! - `format`: `email`, `uuid`, `uri`, `url` are enforced; `date` and
//!   `date-time` map to the native `date` / `timestamp` types; any other
//!   format is carried as metadata only (not enforced) and produces a
//!   warning so a caller never assumes it is checked.
//! - Local `$ref` to `#/$defs/...` or `#/definitions/...` (non-recursive).
//!   A single-entry `allOf: [{"$ref": ...}]` — the common Pydantic v1
//!   "ref plus sibling description" idiom — is treated as that `$ref`.
//! - Nullable idioms: `type: [T, "null"]`, or `anyOf: [{...}, {"type":
//!   "null"}]` with exactly one non-null branch.
//! - Root `additionalProperties: false` → `compliance_mode: true`. A nested
//!   object's own `additionalProperties: false` → that field's
//!   `strict_object: true` (RFC-004's `compliance_mode` only ever looked at
//!   top-level keys; `strict_object` is the per-field, nested analogue).
//!
//! Everything else — general `oneOf`/`anyOf`/`allOf`, `not`, `if`/`then`/
//! `else`, `dependentRequired`/`dependentSchemas`, `patternProperties`,
//! schema-valued `additionalProperties`, `minItems`/`maxItems`/
//! `uniqueItems`/`prefixItems`, `minProperties`/`maxProperties`,
//! `minContains`/`maxContains`, `additionalItems`, `multipleOf`,
//! `$dynamicRef`/`$recursiveRef`, remote or recursive `$ref`, boolean
//! subschemas, and multi-type unions other than nullable — is rejected.
//! More generally: every keyword on every schema node (root, `properties`,
//! `items`, `$defs`/`definitions` entries, `anyOf`/`allOf` branches) is
//! checked against an allowlist of handled keywords plus annotations; a
//! keyword this importer has no explicit opinion on is rejected too, not
//! silently ignored.

use crate::contract::{Contract, EgressLeakageMode, FieldDefinition, FieldType, Ontology};
use serde_json::{Map, Value};

/// Maximum nesting depth (objects-within-objects, arrays-within-arrays)
/// the converter will walk. Guards against pathological or adversarial
/// input; real-world LLM schemas rarely nest more than 4-5 levels deep.
pub const MAX_DEPTH: usize = 12;

/// Maximum number of fields (properties + array item definitions,
/// counted once per schema node converted) the converter will produce.
/// Guards against a schema that is technically shallow but extremely wide,
/// or a `$ref` reused many times.
pub const MAX_FIELDS: usize = 500;

/// Maximum number of `$ref` resolutions across the whole conversion.
/// A second, independent cap from `MAX_FIELDS` so a `$ref` chain that
/// resolves to small-but-numerous subtrees still can't blow up the work
/// done per request.
pub const MAX_REF_EXPANSIONS: usize = 2000;

/// Successful conversion result: native YAML plus any non-fatal notes
/// (unenforced formats, etc.) the caller should surface to the user.
#[derive(Debug)]
pub struct JsonSchemaImport {
    pub yaml_content: String,
    pub warnings: Vec<String>,
}

/// One unsupported construct found during conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    /// JSON Pointer into the *input* schema (e.g. `/properties/amount`).
    pub pointer: String,
    /// Human-readable reason, written so it stands on its own in an error list.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertError {
    /// The document isn't shaped like a convertible object schema at all:
    /// not a JSON object, or a root type other than `object`.
    NotObjectSchema(String),
    /// One or more keywords/constructs outside the v1 supported subset.
    /// Never partially applied: the whole document is rejected.
    Unsupported(Vec<Unsupported>),
}

impl ConvertError {
    /// A single human-readable message suitable for a 400 response body.
    /// Every pointer is listed so the caller can fix every problem in one
    /// pass instead of playing whack-a-mole with repeated submissions.
    pub fn to_message(&self) -> String {
        match self {
            ConvertError::NotObjectSchema(s) => s.clone(),
            ConvertError::Unsupported(items) => {
                let list = items
                    .iter()
                    .map(|u| format!("{} ({})", u.pointer, u.reason))
                    .collect::<Vec<_>>()
                    .join("; ");
                format!(
                    "This JSON Schema uses constructs the importer's supported subset does not \
                     cover: {list}. Remove or simplify them, or write the contract directly as \
                     native DataContractGate YAML. See docs/integrations/openai-anthropic-structured-output.md \
                     for the supported subset."
                )
            }
        }
    }
}

// ---------------------------------------------------------------------------
// LLM wrapper unwrapping (RFC scope B.7)
// ---------------------------------------------------------------------------

/// Unwrap a schema posted in one of the common LLM tool/structured-output
/// envelopes, so a caller can paste exactly what they already have on hand
/// into the importer:
///   - OpenAI chat completions `response_format`:
///     `{"type":"json_schema","json_schema":{"name":...,"schema":{...}}}`
///   - OpenAI Responses API: `{"text":{"format":{"type":"json_schema","schema":{...}}}}`
///   - Anthropic tool definition: `{"name":...,"input_schema":{"type":"object",...}}`
///
/// Returns the inner schema when a wrapper is recognized; otherwise returns
/// `v` unchanged so a raw schema passes straight through.
pub fn unwrap_llm_schema_wrapper(v: &Value) -> &Value {
    if let Some(schema) = v.pointer("/json_schema/schema") {
        return schema;
    }
    if let Some(schema) = v.pointer("/text/format/schema") {
        return schema;
    }
    if let Some(schema) = v.pointer("/format/schema") {
        return schema;
    }
    if let Some(schema) = v.pointer("/input_schema") {
        if schema.get("type").and_then(Value::as_str) == Some("object") {
            return schema;
        }
    }
    v
}

// ---------------------------------------------------------------------------
// Conversion context
// ---------------------------------------------------------------------------

struct Ctx<'a> {
    /// Root document — needed to resolve `#/$defs/...` / `#/definitions/...`.
    root: &'a Value,
    field_count: usize,
    field_limit_hit: bool,
    ref_expansions: usize,
    ref_expansion_limit_hit: bool,
    /// `$ref` strings currently being resolved, for cycle detection.
    ref_stack: Vec<String>,
    depth_limit_hit: bool,
    warnings: Vec<String>,
    unsupported: Vec<Unsupported>,
}

impl<'a> Ctx<'a> {
    fn reject(&mut self, pointer: &str, reason: impl Into<String>) {
        self.unsupported.push(Unsupported {
            pointer: pointer.to_string(),
            reason: reason.into(),
        });
    }

    fn warn(&mut self, message: impl Into<String>) {
        self.warnings.push(message.into());
    }

    /// `true` when it is still safe to add more fields; records a single
    /// rejection the first time the cap is hit so repeated calls don't
    /// spam the same pointer.
    fn take_field_budget(&mut self, pointer: &str) -> bool {
        if self.field_count >= MAX_FIELDS {
            if !self.field_limit_hit {
                self.field_limit_hit = true;
                self.reject(
                    pointer,
                    format!("schema expands to more than {MAX_FIELDS} fields"),
                );
            }
            return false;
        }
        self.field_count += 1;
        true
    }
}

/// Keys that are pure annotations — always ignored, never cause a reject.
const ANNOTATION_KEYS: &[&str] = &[
    "title",
    "description",
    "default",
    "examples",
    "example",
    "$id",
    "$schema",
    "$comment",
    "deprecated",
    "readOnly",
    "writeOnly",
    "contentEncoding",
    "contentMediaType",
];

/// Keywords this importer's v1 subset never supports, regardless of
/// context. Checked against every schema node that reaches
/// [`resolve_field`] / [`convert_object_properties`].
const REJECTED_KEYS: &[(&str, &str)] = &[
    ("not", "`not` is not supported in v1"),
    (
        "if",
        "`if`/`then`/`else` conditionals are not supported in v1",
    ),
    (
        "then",
        "`if`/`then`/`else` conditionals are not supported in v1",
    ),
    (
        "else",
        "`if`/`then`/`else` conditionals are not supported in v1",
    ),
    (
        "dependentRequired",
        "`dependentRequired` is not supported in v1",
    ),
    (
        "dependentSchemas",
        "`dependentSchemas` is not supported in v1",
    ),
    ("dependencies", "`dependencies` is not supported in v1"),
    (
        "patternProperties",
        "`patternProperties` is not supported in v1",
    ),
    ("minItems", "`minItems` is not supported in v1"),
    ("maxItems", "`maxItems` is not supported in v1"),
    ("uniqueItems", "`uniqueItems` is not supported in v1"),
    (
        "prefixItems",
        "`prefixItems` (tuple validation) is not supported in v1",
    ),
    ("multipleOf", "`multipleOf` is not supported in v1"),
    ("propertyNames", "`propertyNames` is not supported in v1"),
    ("contains", "`contains` is not supported in v1"),
    (
        "unevaluatedProperties",
        "`unevaluatedProperties` is not supported in v1",
    ),
    (
        "unevaluatedItems",
        "`unevaluatedItems` is not supported in v1",
    ),
    ("oneOf", "general `oneOf` is not supported in v1"),
    ("minProperties", "`minProperties` is not supported in v1"),
    ("maxProperties", "`maxProperties` is not supported in v1"),
    ("minContains", "`minContains` is not supported in v1"),
    ("maxContains", "`maxContains` is not supported in v1"),
    (
        "additionalItems",
        "`additionalItems` is not supported in v1",
    ),
    ("$dynamicRef", "`$dynamicRef` is not supported in v1"),
    ("$recursiveRef", "`$recursiveRef` is not supported in v1"),
];

/// Keywords the converter actually understands on a schema-object node, plus
/// the definition containers and the no-validation-effect `$anchor`. Any key
/// on a schema node that is neither here, in [`ANNOTATION_KEYS`], nor in
/// [`REJECTED_KEYS`] (which gets its own, more specific message) is an
/// unrecognized keyword and must be rejected — silently ignoring it would
/// let a contract quietly accept data the original schema forbids.
const ALLOWED_SCHEMA_KEYS: &[&str] = &[
    "type",
    "properties",
    "required",
    "items",
    "enum",
    "const",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "format",
    "additionalProperties",
    "$ref",
    "anyOf",
    "allOf",
    "$defs",
    "definitions",
    "$anchor",
];

fn reject_known_unsupported_keywords(obj: &Map<String, Value>, pointer: &str, ctx: &mut Ctx) {
    for (key, reason) in REJECTED_KEYS {
        if obj.contains_key(*key) {
            ctx.reject(&format!("{pointer}/{key}"), *reason);
        }
    }
}

/// Reject any key on this schema node that the importer doesn't recognize at
/// all — neither handled, nor an annotation, nor already covered by
/// [`REJECTED_KEYS`]'s more specific message. This is what turns "silently
/// ignored" into "rejected with a pointer" for keywords nobody has written a
/// dedicated check for yet.
fn reject_unrecognized_keywords(obj: &Map<String, Value>, pointer: &str, ctx: &mut Ctx) {
    for key in obj.keys() {
        if ALLOWED_SCHEMA_KEYS.contains(&key.as_str()) || ANNOTATION_KEYS.contains(&key.as_str()) {
            continue;
        }
        if REJECTED_KEYS.iter().any(|(k, _)| k == key) {
            continue;
        }
        ctx.reject(
            &format!("{pointer}/{key}"),
            format!("`{key}` is not a keyword this importer's v1 supported subset understands"),
        );
    }
}

/// Combined keyword gate for a schema-object node: the keywords with a
/// specific "why" ([`reject_known_unsupported_keywords`]) plus the
/// catch-all for anything else unrecognized
/// ([`reject_unrecognized_keywords`]).
fn check_keywords(obj: &Map<String, Value>, pointer: &str, ctx: &mut Ctx) {
    reject_known_unsupported_keywords(obj, pointer, ctx);
    reject_unrecognized_keywords(obj, pointer, ctx);
}

/// Reject any key on this node outside `allowed` (always on the allowlist:
/// pure annotations) — used wherever a node resolves entirely through a
/// `$ref`/`allOf` idiom and never reaches [`build_field_from_type`]. Those
/// idioms' own validation keywords (`type`, `pattern`, `enum`, `minimum`,
/// ...) are already on [`ALLOWED_SCHEMA_KEYS`] and so pass `check_keywords`
/// without complaint, but a sibling like `pattern` next to `$ref` is never
/// actually read — silently dropping it would convert a schema into a
/// contract weaker than what it declares, so it must be rejected instead.
fn check_sibling_keywords(
    obj: &Map<String, Value>,
    pointer: &str,
    ctx: &mut Ctx,
    allowed: &[&str],
) {
    for key in obj.keys() {
        if allowed.contains(&key.as_str()) || ANNOTATION_KEYS.contains(&key.as_str()) {
            continue;
        }
        ctx.reject(
            &format!("{pointer}/{key}"),
            format!(
                "`{key}` alongside `{}` is not supported in v1; this keyword would be silently \
                 dropped since the schema resolves entirely through the reference",
                allowed[0]
            ),
        );
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Convert a parsed JSON Schema document into a native `Contract`, returning
/// its serialized YAML plus any non-fatal warnings.
///
/// `name` and `version` fill the native contract's required top-level
/// fields; a JSON Schema root has neither.
pub fn convert(
    name: &str,
    version: &str,
    schema: &Value,
) -> Result<JsonSchemaImport, ConvertError> {
    let obj = schema.as_object().ok_or_else(|| {
        ConvertError::NotObjectSchema("JSON Schema document must be a JSON object".into())
    })?;

    let type_tag = obj.get("type").and_then(Value::as_str);
    let has_properties = obj.contains_key("properties");
    if !(type_tag == Some("object") || (type_tag.is_none() && has_properties)) {
        return Err(ConvertError::NotObjectSchema(format!(
            "JSON Schema root must describe an object (`type: object` with `properties`); \
             this schema's root type is `{}`. The importer only converts object schemas — \
             array, scalar, and boolean root schemas are rejected.",
            type_tag.unwrap_or("undeclared")
        )));
    }

    let mut ctx = Ctx {
        root: schema,
        field_count: 0,
        field_limit_hit: false,
        ref_expansions: 0,
        ref_expansion_limit_hit: false,
        ref_stack: Vec::new(),
        depth_limit_hit: false,
        warnings: Vec::new(),
        unsupported: Vec::new(),
    };

    check_keywords(obj, "", &mut ctx);
    if obj.contains_key("anyOf") || obj.contains_key("allOf") {
        // The root itself being an anyOf/allOf wrapper around an object
        // schema is not part of the recommended v1 subset — only
        // property-level occurrences of the nullable/ref idioms are.
        ctx.reject(
            "",
            "`anyOf`/`allOf` at the schema root is not supported in v1",
        );
    }

    let compliance_mode = additional_properties_closed("", obj, &mut ctx);
    let entities = convert_object_properties(obj, "", 0, &mut ctx);

    if !ctx.unsupported.is_empty() {
        return Err(ConvertError::Unsupported(ctx.unsupported));
    }

    let contract = Contract {
        version: version.to_string(),
        name: name.to_string(),
        description: obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        compliance_mode,
        ontology: Ontology { entities },
        glossary: Vec::new(),
        metrics: Vec::new(),
        quality: Vec::new(),
        egress_leakage_mode: EgressLeakageMode::Off,
        envelope: None,
        null_as_absent: false,
        on_fail: crate::contract::OnFailMode::Quarantine,
        on_fail_locked: false,
        quarantine_guard: crate::contract::QuarantineGuardConfig::default(),
        cross_field: Vec::new(),
    };

    let yaml_content = serde_yaml::to_string(&contract)
        .map_err(|e| ConvertError::NotObjectSchema(format!("internal YAML error: {e}")))?;

    Ok(JsonSchemaImport {
        yaml_content,
        warnings: ctx.warnings,
    })
}

// ---------------------------------------------------------------------------
// additionalProperties
// ---------------------------------------------------------------------------

/// `true` when this object schema node is closed to undeclared properties
/// (`additionalProperties: false`). Absent or `true` means open. A
/// schema-valued `additionalProperties` (a sub-schema applied to extra
/// properties) is outside the v1 subset.
fn additional_properties_closed(pointer: &str, obj: &Map<String, Value>, ctx: &mut Ctx) -> bool {
    match obj.get("additionalProperties") {
        None => false,
        Some(Value::Bool(b)) => !*b,
        Some(_) => {
            ctx.reject(
                &format!("{pointer}/additionalProperties"),
                "schema-valued `additionalProperties` is not supported in v1; use `true` or `false`",
            );
            false
        }
    }
}

// ---------------------------------------------------------------------------
// $ref resolution
// ---------------------------------------------------------------------------

/// Resolve a local `#/$defs/...` or `#/definitions/...` pointer against the
/// root document. Remote refs (anything else) and refs already on the
/// current resolution stack (recursive refs) are rejected by the caller.
fn resolve_local_ref<'a>(ctx: &Ctx<'a>, ref_str: &str) -> Option<&'a Value> {
    if let Some(rest) = ref_str.strip_prefix("#/") {
        return ctx.root.pointer(&format!("/{rest}"));
    }
    None
}

fn is_local_ref(ref_str: &str) -> bool {
    ref_str.starts_with("#/$defs/") || ref_str.starts_with("#/definitions/")
}

// ---------------------------------------------------------------------------
// Property / item resolution
// ---------------------------------------------------------------------------

/// Walk an object schema's `properties` (+ `required`) into `FieldDefinition`s.
fn convert_object_properties(
    obj: &Map<String, Value>,
    pointer: &str,
    depth: usize,
    ctx: &mut Ctx,
) -> Vec<FieldDefinition> {
    let Some(properties) = obj.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };

    let required_fields: std::collections::HashSet<&str> = obj
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut out = Vec::with_capacity(properties.len());
    for (field_name, field_schema) in properties {
        let prop_pointer = format!("{pointer}/properties/{}", escape_pointer_token(field_name));
        if field_name.contains('.') || field_name.contains('[') {
            ctx.reject(
                &prop_pointer,
                "field names containing '.' or '[' have special fallback lookup behavior in the \
                 validator and are not supported from this importer; rename the property",
            );
            continue;
        }
        let required = required_fields.contains(field_name.as_str());
        if let Some(field) = resolve_field(
            field_name,
            field_schema,
            required,
            &prop_pointer,
            depth,
            ctx,
        ) {
            out.push(field);
        }
    }
    out
}

/// JSON Pointer token-escape (`~0` for `~`, `~1` for `/`), per RFC 6901.
fn escape_pointer_token(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

/// Resolve one property/item's schema into a `FieldDefinition`, handling
/// `$ref`, the single-entry `allOf` ref idiom, the nullable `anyOf`/`type`
/// array idioms, and then the plain type dispatch. Returns `None` only when
/// the field is being dropped because a budget was exhausted (the caller
/// already recorded why); any other problem is recorded in `ctx.unsupported`
/// and a placeholder field is still returned so sibling fields keep getting
/// checked in the same pass.
fn resolve_field(
    name: &str,
    schema: &Value,
    required: bool,
    pointer: &str,
    depth: usize,
    ctx: &mut Ctx,
) -> Option<FieldDefinition> {
    if depth > MAX_DEPTH {
        if !ctx.depth_limit_hit {
            ctx.depth_limit_hit = true;
            ctx.reject(pointer, format!("exceeds max nesting depth ({MAX_DEPTH})"));
        }
        return None;
    }
    if !ctx.take_field_budget(pointer) {
        return None;
    }

    match schema {
        Value::Bool(_) => {
            ctx.reject(
                pointer,
                "boolean subschemas (`true`/`false`) are not supported in v1",
            );
            Some(placeholder_field(name, required))
        }
        Value::Object(obj) => resolve_object_schema(name, obj, required, pointer, depth, ctx),
        _ => {
            ctx.reject(pointer, "schema must be a JSON object");
            Some(placeholder_field(name, required))
        }
    }
}

fn placeholder_field(name: &str, required: bool) -> FieldDefinition {
    FieldDefinition {
        nullable: false,
        strict_object: false,
        distribution: None,
        name: name.to_string(),
        field_type: FieldType::Any,
        required,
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
    }
}

fn resolve_object_schema(
    name: &str,
    obj: &Map<String, Value>,
    required: bool,
    pointer: &str,
    depth: usize,
    ctx: &mut Ctx,
) -> Option<FieldDefinition> {
    // Every keyword on this node is checked up front, before any of the
    // $ref/allOf/anyOf early returns below — so an unrecognized or
    // explicitly-unsupported sibling keyword never slips through un-checked
    // just because this node happened to take one of those paths.
    check_keywords(obj, pointer, ctx);

    // --- $ref (and the single-entry allOf-wraps-a-ref idiom) ---
    if obj.contains_key("$ref") {
        check_sibling_keywords(obj, pointer, ctx, &["$ref", "$anchor"]);
        let ref_val = obj.get("$ref").unwrap();
        return resolve_ref_field(name, ref_val, required, pointer, depth, ctx);
    }
    if let Some(Value::Array(items)) = obj.get("allOf") {
        if items.len() == 1 {
            if let Some(inner) = items[0].as_object() {
                if inner.contains_key("$ref") {
                    check_sibling_keywords(obj, pointer, ctx, &["allOf", "$anchor"]);
                    let inner_pointer = format!("{pointer}/allOf/0");
                    check_sibling_keywords(inner, &inner_pointer, ctx, &["$ref", "$anchor"]);
                    return resolve_ref_field(
                        name,
                        inner.get("$ref").unwrap(),
                        required,
                        &inner_pointer,
                        depth,
                        ctx,
                    );
                }
            }
        }
        ctx.reject(
            &format!("{pointer}/allOf"),
            "general `allOf` is not supported in v1 (only a single-entry `allOf: [{\"$ref\": ...}]` is)",
        );
        return Some(placeholder_field(name, required));
    }

    // --- nullable anyOf idiom ---
    if let Some(Value::Array(branches)) = obj.get("anyOf") {
        return resolve_nullable_anyOf(name, obj, branches, required, pointer, depth, ctx);
    }

    // --- nullable type-array idiom, or a plain scalar type string ---
    let (base_type_tag, nullable) = match obj.get("type") {
        Some(Value::String(s)) => (Some(s.as_str()), false),
        Some(Value::Array(types)) => match nullable_from_type_array(types) {
            Ok(tag) => (tag, true),
            Err(reason) => {
                ctx.reject(&format!("{pointer}/type"), reason);
                return Some(placeholder_field(name, required));
            }
        },
        Some(_) => {
            ctx.reject(
                &format!("{pointer}/type"),
                "`type` must be a string or an array",
            );
            return Some(placeholder_field(name, required));
        }
        None => (None, false),
    };

    build_field_from_type(
        name,
        obj,
        base_type_tag,
        nullable,
        required,
        pointer,
        depth,
        ctx,
    )
}

#[allow(non_snake_case)]
fn resolve_nullable_anyOf(
    name: &str,
    obj: &Map<String, Value>,
    branches: &[Value],
    required: bool,
    pointer: &str,
    depth: usize,
    ctx: &mut Ctx,
) -> Option<FieldDefinition> {
    if branches.len() != 2 {
        ctx.reject(
            &format!("{pointer}/anyOf"),
            "general `anyOf` is not supported in v1 (only the 2-branch nullable idiom is: \
             `anyOf: [{...}, {\"type\": \"null\"}]`)",
        );
        return Some(placeholder_field(name, required));
    }
    let is_null_branch = |v: &Value| {
        v.as_object().map(|o| o.len() == 1) == Some(true)
            && v.get("type").and_then(Value::as_str) == Some("null")
    };
    let (null_idx, other_idx) = if is_null_branch(&branches[0]) {
        (0, 1)
    } else if is_null_branch(&branches[1]) {
        (1, 0)
    } else {
        ctx.reject(
            &format!("{pointer}/anyOf"),
            "general `anyOf` is not supported in v1 (only the 2-branch nullable idiom is: \
             `anyOf: [{...}, {\"type\": \"null\"}]`)",
        );
        return Some(placeholder_field(name, required));
    };
    let _ = null_idx;

    let mut field = resolve_field(
        name,
        &branches[other_idx],
        required,
        &format!("{pointer}/anyOf/{other_idx}"),
        depth,
        ctx,
    )?;
    field.nullable = true;
    // A sibling `description` next to `anyOf` is an annotation; anything
    // else sitting beside `anyOf` at this level is unusual enough that we
    // don't attempt to merge it in.
    for key in obj.keys() {
        if key != "anyOf" && key != "description" && !ANNOTATION_KEYS.contains(&key.as_str()) {
            ctx.reject(
                pointer,
                format!("`{key}` alongside a nullable `anyOf` is not supported in v1"),
            );
        }
    }
    Some(field)
}

/// From a JSON Schema `type` array, return `Ok(Some(tag))` for the single
/// non-null type tag in a 2-element `[T, "null"]` / `["null", T]` array, or
/// `Err(reason)` for anything else (no `"null"` entry, more than one
/// non-null entry, or more than 2 entries total).
fn nullable_from_type_array(types: &[Value]) -> Result<Option<&str>, &'static str> {
    let tags: Vec<&str> = types.iter().filter_map(Value::as_str).collect();
    if tags.len() != types.len() {
        return Err("`type` array must contain only strings");
    }
    if !tags.contains(&"null") {
        return Err("multi-type unions are not supported in v1 except the nullable idiom (`type: [T, \"null\"]`)");
    }
    let non_null: Vec<&str> = tags.iter().copied().filter(|t| *t != "null").collect();
    if non_null.len() != 1 {
        return Err("multi-type unions are not supported in v1 except the nullable idiom (`type: [T, \"null\"]`)");
    }
    Ok(Some(non_null[0]))
}

fn resolve_ref_field(
    name: &str,
    ref_val: &Value,
    required: bool,
    pointer: &str,
    depth: usize,
    ctx: &mut Ctx,
) -> Option<FieldDefinition> {
    let Some(ref_str) = ref_val.as_str() else {
        ctx.reject(&format!("{pointer}/$ref"), "`$ref` must be a string");
        return Some(placeholder_field(name, required));
    };
    if !is_local_ref(ref_str) {
        ctx.reject(
            &format!("{pointer}/$ref"),
            format!("remote or non-local `$ref` ('{ref_str}') is not supported; only #/$defs/... and #/definitions/... are resolved"),
        );
        return Some(placeholder_field(name, required));
    }
    if ctx.ref_stack.iter().any(|r| r == ref_str) {
        ctx.reject(
            &format!("{pointer}/$ref"),
            format!("recursive `$ref` ('{ref_str}') is not supported"),
        );
        return Some(placeholder_field(name, required));
    }
    ctx.ref_expansions += 1;
    if ctx.ref_expansions > MAX_REF_EXPANSIONS {
        if !ctx.ref_expansion_limit_hit {
            ctx.ref_expansion_limit_hit = true;
            ctx.reject(
                pointer,
                format!("schema resolves more than {MAX_REF_EXPANSIONS} `$ref`s"),
            );
        }
        return None;
    }
    let Some(target) = resolve_local_ref(ctx, ref_str) else {
        ctx.reject(
            &format!("{pointer}/$ref"),
            format!("`$ref` target '{ref_str}' was not found in `$defs`/`definitions`"),
        );
        return Some(placeholder_field(name, required));
    };

    ctx.ref_stack.push(ref_str.to_string());
    let result = resolve_field(name, target, required, pointer, depth + 1, ctx);
    ctx.ref_stack.pop();
    result
}

#[allow(clippy::too_many_arguments)]
fn build_field_from_type(
    name: &str,
    obj: &Map<String, Value>,
    type_tag: Option<&str>,
    nullable: bool,
    required: bool,
    pointer: &str,
    depth: usize,
    ctx: &mut Ctx,
) -> Option<FieldDefinition> {
    let has_properties = obj.contains_key("properties");
    let allowed_values = scalar_enum_or_const(obj, pointer, ctx);

    let resolved_tag: Option<&str> =
        type_tag.or(if has_properties { Some("object") } else { None });

    let (field_type, properties, items, strict_object) = match resolved_tag {
        Some("string") => (FieldType::String, None, None, false),
        Some("integer") => (FieldType::Integer, None, None, false),
        Some("number") => (FieldType::Float, None, None, false),
        Some("boolean") => (FieldType::Boolean, None, None, false),
        Some("object") => {
            let strict = additional_properties_closed(pointer, obj, ctx);
            let props = convert_object_properties(obj, pointer, depth + 1, ctx);
            (FieldType::Object, Some(props), None, strict)
        }
        Some("array") => {
            reject_array_only_keywords(obj, pointer, ctx);
            let item_field = match obj.get("items") {
                None => placeholder_field("item", true),
                Some(Value::Array(_)) => {
                    ctx.reject(
                        &format!("{pointer}/items"),
                        "`items` as an array (tuple validation) is not supported in v1; use a single schema",
                    );
                    placeholder_field("item", true)
                }
                Some(items_schema) => resolve_field(
                    "item",
                    items_schema,
                    true,
                    &format!("{pointer}/items"),
                    depth + 1,
                    ctx,
                )
                .unwrap_or_else(|| placeholder_field("item", true)),
            };
            (FieldType::Array, None, Some(Box::new(item_field)), false)
        }
        Some("null") => {
            ctx.reject(
                pointer,
                "`type: null` on its own is not supported; use the nullable idiom on a typed field instead",
            );
            (FieldType::Any, None, None, false)
        }
        Some(other) => {
            ctx.reject(pointer, format!("unknown JSON Schema `type`: '{other}'"));
            (FieldType::Any, None, None, false)
        }
        None => (FieldType::Any, None, None, false),
    };

    let (field_type, format) = apply_format(field_type, obj, pointer, ctx);

    let pattern = match obj.get("pattern").and_then(Value::as_str) {
        Some(p) => match regex::Regex::new(p) {
            Ok(_) => Some(p.to_string()),
            Err(e) => {
                ctx.reject(
                    &format!("{pointer}/pattern"),
                    format!("pattern does not compile as a Rust regex: {e}"),
                );
                None
            }
        },
        None => None,
    };

    let min_length = obj
        .get("minLength")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let max_length = obj
        .get("maxLength")
        .and_then(Value::as_u64)
        .map(|v| v as usize);

    let (min, max) = numeric_bounds(&field_type, obj, pointer, ctx);

    Some(FieldDefinition {
        nullable,
        strict_object,
        distribution: None,
        name: name.to_string(),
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

fn reject_array_only_keywords(obj: &Map<String, Value>, pointer: &str, ctx: &mut Ctx) {
    // minItems/maxItems/uniqueItems/prefixItems are already covered by
    // `REJECTED_KEYS` via `reject_known_unsupported_keywords`, called
    // before type dispatch — nothing array-specific left to check here
    // beyond that shared list. Kept as a named hook so array-only
    // additions have an obvious home.
    let _ = (obj, pointer, ctx);
}

/// `enum` (scalar entries only) or scalar `const` (turned into a 1-element
/// enum). Non-scalar or null entries are rejected, not silently dropped.
fn scalar_enum_or_const(
    obj: &Map<String, Value>,
    pointer: &str,
    ctx: &mut Ctx,
) -> Option<Vec<Value>> {
    if let Some(const_val) = obj.get("const") {
        return match const_val {
            Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(vec![const_val.clone()]),
            _ => {
                ctx.reject(
                    &format!("{pointer}/const"),
                    "`const` must be a scalar string, number, or boolean",
                );
                None
            }
        };
    }
    let arr = obj.get("enum").and_then(Value::as_array)?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, v) in arr.iter().enumerate() {
        match v {
            Value::String(_) | Value::Number(_) | Value::Bool(_) => out.push(v.clone()),
            _ => {
                ctx.reject(
                    &format!("{pointer}/enum/{i}"),
                    "`enum` entries must be scalar strings, numbers, or booleans",
                );
            }
        }
    }
    Some(out)
}

/// `format`: enforce the known set, map `date`/`date-time` to native
/// types, warn (don't enforce) on anything else.
fn apply_format(
    field_type: FieldType,
    obj: &Map<String, Value>,
    pointer: &str,
    ctx: &mut Ctx,
) -> (FieldType, Option<String>) {
    let Some(fmt) = obj.get("format").and_then(Value::as_str) else {
        return (field_type, None);
    };
    if field_type != FieldType::String {
        // `format` only means something on a string schema; ignore it
        // elsewhere rather than reject (annotation-only in that context).
        return (field_type, None);
    }
    match fmt {
        "email" | "uuid" | "uri" | "url" => (field_type, Some(fmt.to_string())),
        "date" => (FieldType::Date, None),
        "date-time" => (FieldType::Timestamp, None),
        other => {
            ctx.warn(format!(
                "{pointer}/format: '{other}' is not enforced by the engine (only email, uuid, uri, \
                 url, date, date-time are checked); it is carried as metadata only"
            ));
            (field_type, Some(other.to_string()))
        }
    }
}

fn numeric_bounds(
    field_type: &FieldType,
    obj: &Map<String, Value>,
    pointer: &str,
    ctx: &mut Ctx,
) -> (Option<f64>, Option<f64>) {
    if *field_type != FieldType::Integer && *field_type != FieldType::Float {
        return (None, None);
    }
    let minimum = obj.get("minimum").and_then(Value::as_f64);
    let maximum = obj.get("maximum").and_then(Value::as_f64);

    let excl_min = match obj.get("exclusiveMinimum") {
        None => None,
        Some(Value::Number(n)) => n.as_f64(),
        Some(_) => {
            ctx.reject(
                &format!("{pointer}/exclusiveMinimum"),
                "legacy boolean `exclusiveMinimum` (draft-04 style) is not supported; use the numeric form",
            );
            None
        }
    };
    let excl_max = match obj.get("exclusiveMaximum") {
        None => None,
        Some(Value::Number(n)) => n.as_f64(),
        Some(_) => {
            ctx.reject(
                &format!("{pointer}/exclusiveMaximum"),
                "legacy boolean `exclusiveMaximum` (draft-04 style) is not supported; use the numeric form",
            );
            None
        }
    };

    let is_integer = *field_type == FieldType::Integer;

    let min = match (minimum, excl_min) {
        (m, Some(e)) if !is_integer => {
            if m.is_none() {
                ctx.reject(
                    &format!("{pointer}/exclusiveMinimum"),
                    "exclusive bounds are only supported on integer fields in v1",
                );
            }
            let _ = e;
            m
        }
        (m, Some(e)) => {
            let from_excl = e + 1.0;
            Some(m.map_or(from_excl, |m| m.max(from_excl)))
        }
        (m, None) => m,
    };
    let max = match (maximum, excl_max) {
        (m, Some(e)) if !is_integer => {
            if m.is_none() {
                ctx.reject(
                    &format!("{pointer}/exclusiveMaximum"),
                    "exclusive bounds are only supported on integer fields in v1",
                );
            }
            let _ = e;
            m
        }
        (m, Some(e)) => {
            let from_excl = e - 1.0;
            Some(m.map_or(from_excl, |m| m.min(from_excl)))
        }
        (m, None) => m,
    };

    (min, max)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::odcs::parse_contract_yaml;
    use serde_json::json;

    fn convert_ok(schema: Value) -> (Contract, Vec<String>) {
        let result = convert("t", "1.0", &schema).unwrap_or_else(|e| {
            panic!("expected conversion to succeed, got: {:?}", e.to_message())
        });
        let contract = parse_contract_yaml(&result.yaml_content).expect("valid native YAML");
        (contract, result.warnings)
    }

    fn convert_err(schema: Value) -> ConvertError {
        match convert("t", "1.0", &schema) {
            Ok(r) => panic!("expected conversion to fail, got YAML:\n{}", r.yaml_content),
            Err(e) => e,
        }
    }

    fn field<'a>(c: &'a Contract, name: &str) -> &'a FieldDefinition {
        c.ontology
            .entities
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("field '{name}' not found"))
    }

    // ---- basic types / required --------------------------------------------

    #[test]
    fn basic_types_and_required_default() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "required": ["id"],
            "properties": {
                "id": {"type": "string"},
                "count": {"type": "integer"},
                "amount": {"type": "number"},
                "active": {"type": "boolean"}
            }
        }));
        assert!(field(&c, "id").required, "listed in `required`");
        assert!(
            !field(&c, "count").required,
            "JSON Schema fields are optional unless required"
        );
        assert_eq!(field(&c, "id").field_type, FieldType::String);
        assert_eq!(field(&c, "count").field_type, FieldType::Integer);
        assert_eq!(field(&c, "amount").field_type, FieldType::Float);
        assert_eq!(field(&c, "active").field_type, FieldType::Boolean);
    }

    // ---- nested objects / arrays ---------------------------------------------

    #[test]
    fn nested_object_recurses() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "address": {
                    "type": "object",
                    "required": ["city"],
                    "properties": {
                        "city": {"type": "string"},
                        "zip": {"type": "string"}
                    }
                }
            }
        }));
        let addr = field(&c, "address");
        assert_eq!(addr.field_type, FieldType::Object);
        let props = addr.properties.as_ref().unwrap();
        assert_eq!(props.len(), 2);
        assert!(props.iter().find(|f| f.name == "city").unwrap().required);
    }

    #[test]
    fn array_of_objects_recurses_fully() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "lines": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["sku"],
                        "properties": {
                            "sku": {"type": "string"},
                            "qty": {"type": "integer", "minimum": 1}
                        }
                    }
                }
            }
        }));
        let lines = field(&c, "lines");
        assert_eq!(lines.field_type, FieldType::Array);
        let item = lines.items.as_ref().unwrap();
        assert_eq!(item.field_type, FieldType::Object);
        let props = item.properties.as_ref().unwrap();
        assert!(props.iter().find(|f| f.name == "sku").unwrap().required);
        assert_eq!(
            props.iter().find(|f| f.name == "qty").unwrap().min,
            Some(1.0)
        );
    }

    #[test]
    fn nested_arrays_recurse() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "grid": {
                    "type": "array",
                    "items": {"type": "array", "items": {"type": "integer"}}
                }
            }
        }));
        let grid = field(&c, "grid");
        let row = grid.items.as_ref().unwrap();
        assert_eq!(row.field_type, FieldType::Array);
        let cell = row.items.as_ref().unwrap();
        assert_eq!(cell.field_type, FieldType::Integer);
    }

    // ---- enum / const ---------------------------------------------------------

    #[test]
    fn enum_and_const_map_to_allowed_values() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "status": {"type": "string", "enum": ["a", "b"]},
                "kind": {"type": "string", "const": "widget"}
            }
        }));
        assert_eq!(
            field(&c, "status").allowed_values.as_ref().unwrap().len(),
            2
        );
        assert_eq!(
            field(&c, "kind").allowed_values.as_ref().unwrap(),
            &vec![json!("widget")]
        );
    }

    #[test]
    fn enum_with_non_scalar_entry_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "tags": {"type": "string", "enum": ["a", ["nested"]]}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.pointer.contains("/enum/1")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    // ---- constraints ------------------------------------------------------------

    #[test]
    fn string_and_numeric_constraints_pass_through() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "code": {"type": "string", "pattern": "^[A-Z]{3}$", "minLength": 3, "maxLength": 3},
                "amount": {"type": "number", "minimum": 0.0, "maximum": 100.0}
            }
        }));
        assert_eq!(field(&c, "code").pattern.as_deref(), Some("^[A-Z]{3}$"));
        assert_eq!(field(&c, "code").min_length, Some(3));
        assert_eq!(field(&c, "code").max_length, Some(3));
        assert_eq!(field(&c, "amount").min, Some(0.0));
        assert_eq!(field(&c, "amount").max, Some(100.0));
    }

    #[test]
    fn exclusive_bounds_on_integer_become_inclusive() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "qty": {"type": "integer", "exclusiveMinimum": 0, "exclusiveMaximum": 10}
            }
        }));
        assert_eq!(field(&c, "qty").min, Some(1.0));
        assert_eq!(field(&c, "qty").max, Some(9.0));
    }

    #[test]
    fn exclusive_bounds_on_number_are_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "amount": {"type": "number", "exclusiveMinimum": 0.0}
            }
        }));
        assert!(matches!(err, ConvertError::Unsupported(_)));
    }

    #[test]
    fn unsupported_regex_pattern_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                // lookahead — not supported by Rust's `regex` crate
                "code": {"type": "string", "pattern": "^(?=.*[A-Z]).+$"}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.pointer.ends_with("/pattern")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    // ---- formats ------------------------------------------------------------------

    #[test]
    fn known_formats_are_enforced_as_format_metadata() {
        let (c, warnings) = convert_ok(json!({
            "type": "object",
            "properties": {
                "email": {"type": "string", "format": "email"},
                "id": {"type": "string", "format": "uuid"}
            }
        }));
        assert_eq!(field(&c, "email").format.as_deref(), Some("email"));
        assert_eq!(field(&c, "id").format.as_deref(), Some("uuid"));
        assert!(warnings.is_empty());
    }

    #[test]
    fn date_and_date_time_formats_map_to_native_types() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "day": {"type": "string", "format": "date"},
                "at": {"type": "string", "format": "date-time"}
            }
        }));
        assert_eq!(field(&c, "day").field_type, FieldType::Date);
        assert_eq!(field(&c, "at").field_type, FieldType::Timestamp);
    }

    #[test]
    fn unknown_format_warns_but_does_not_reject() {
        let (c, warnings) = convert_ok(json!({
            "type": "object",
            "properties": {
                "ip": {"type": "string", "format": "ipv4"}
            }
        }));
        assert_eq!(field(&c, "ip").field_type, FieldType::String);
        assert_eq!(field(&c, "ip").format.as_deref(), Some("ipv4"));
        assert!(warnings.iter().any(|w| w.contains("ipv4")));
    }

    // ---- $ref -----------------------------------------------------------------

    #[test]
    fn local_ref_to_defs_resolves() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "$defs": {
                "Address": {
                    "type": "object",
                    "required": ["city"],
                    "properties": {"city": {"type": "string"}}
                }
            },
            "properties": {
                "home": {"$ref": "#/$defs/Address"}
            }
        }));
        let home = field(&c, "home");
        assert_eq!(home.field_type, FieldType::Object);
        assert!(home.properties.as_ref().unwrap()[0].required);
    }

    #[test]
    fn local_ref_to_definitions_resolves() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "definitions": {
                "Id": {"type": "string", "minLength": 1}
            },
            "properties": {
                "user_id": {"$ref": "#/definitions/Id"}
            }
        }));
        assert_eq!(field(&c, "user_id").field_type, FieldType::String);
        assert_eq!(field(&c, "user_id").min_length, Some(1));
    }

    #[test]
    fn single_entry_allof_ref_idiom_resolves() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "$defs": {"Id": {"type": "string"}},
            "properties": {
                "id": {"allOf": [{"$ref": "#/$defs/Id"}], "description": "the id"}
            }
        }));
        assert_eq!(field(&c, "id").field_type, FieldType::String);
    }

    #[test]
    fn remote_ref_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "thing": {"$ref": "https://example.com/schema.json"}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.reason.contains("remote")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn ref_with_pattern_sibling_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "$defs": {"Str": {"type": "string"}},
            "properties": {
                "code": {"$ref": "#/$defs/Str", "pattern": "^[A-Za-z]{1,10}$"}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items
                        .iter()
                        .any(|u| u.pointer == "/properties/code/pattern"),
                    "expected a rejection pointing at /properties/code/pattern, got {items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn ref_with_enum_sibling_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "$defs": {"Str": {"type": "string"}},
            "properties": {
                "status": {"$ref": "#/$defs/Str", "enum": ["a", "b"]}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items.iter().any(|u| u.pointer == "/properties/status/enum"),
                    "expected a rejection pointing at /properties/status/enum, got {items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn ref_with_minimum_sibling_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "$defs": {"Num": {"type": "integer"}},
            "properties": {
                "count": {"$ref": "#/$defs/Num", "minimum": 1}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items
                        .iter()
                        .any(|u| u.pointer == "/properties/count/minimum"),
                    "expected a rejection pointing at /properties/count/minimum, got {items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn allof_ref_idiom_with_sibling_constraint_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "$defs": {"Id": {"type": "string"}},
            "properties": {
                "id": {"allOf": [{"$ref": "#/$defs/Id"}], "minLength": 3}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items
                        .iter()
                        .any(|u| u.pointer == "/properties/id/minLength"),
                    "expected a rejection pointing at /properties/id/minLength, got {items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn allof_ref_idiom_with_inner_sibling_constraint_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "$defs": {"Id": {"type": "string"}},
            "properties": {
                "id": {"allOf": [{"$ref": "#/$defs/Id", "pattern": "^[0-9]+$"}]}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items.iter().any(|u| u.pointer == "/properties/id/allOf/0/pattern"),
                    "expected a rejection pointing at /properties/id/allOf/0/pattern, got {items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn ref_with_description_is_still_accepted() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "$defs": {"Id": {"type": "string"}},
            "properties": {
                "id": {"$ref": "#/$defs/Id", "description": "the id"}
            }
        }));
        assert_eq!(field(&c, "id").field_type, FieldType::String);
    }

    #[test]
    fn recursive_ref_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "$defs": {
                "Node": {
                    "type": "object",
                    "properties": {
                        "child": {"$ref": "#/$defs/Node"}
                    }
                }
            },
            "properties": {
                "root": {"$ref": "#/$defs/Node"}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.reason.contains("recursive")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    // ---- nullable ---------------------------------------------------------------

    #[test]
    fn nullable_via_type_array() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "middle_name": {"type": ["string", "null"]}
            }
        }));
        let f = field(&c, "middle_name");
        assert!(f.nullable);
        assert_eq!(f.field_type, FieldType::String);
    }

    #[test]
    fn nullable_via_any_of() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "middle_name": {"anyOf": [{"type": "string"}, {"type": "null"}]}
            }
        }));
        let f = field(&c, "middle_name");
        assert!(f.nullable);
        assert_eq!(f.field_type, FieldType::String);
    }

    #[test]
    fn nullable_any_of_order_independent() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "middle_name": {"anyOf": [{"type": "null"}, {"type": "string"}]}
            }
        }));
        assert!(field(&c, "middle_name").nullable);
    }

    #[test]
    fn multi_type_non_null_union_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "weird": {"type": ["string", "integer"]}
            }
        }));
        assert!(matches!(err, ConvertError::Unsupported(_)));
    }

    // ---- additionalProperties / compliance_mode / strict_object -----------------

    #[test]
    fn root_additional_properties_false_sets_compliance_mode() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {"id": {"type": "string"}}
        }));
        assert!(c.compliance_mode);
    }

    #[test]
    fn root_additional_properties_absent_or_true_leaves_compliance_mode_off() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {"id": {"type": "string"}}
        }));
        assert!(!c.compliance_mode);

        let (c2, _) = convert_ok(json!({
            "type": "object",
            "additionalProperties": true,
            "properties": {"id": {"type": "string"}}
        }));
        assert!(!c2.compliance_mode);
    }

    #[test]
    fn nested_additional_properties_false_sets_strict_object() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "properties": {
                "meta": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {"env": {"type": "string"}}
                }
            }
        }));
        assert!(field(&c, "meta").strict_object);
        assert!(
            !c.compliance_mode,
            "nested flag must not leak into the root"
        );
    }

    #[test]
    fn schema_valued_additional_properties_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "additionalProperties": {"type": "string"},
            "properties": {"id": {"type": "string"}}
        }));
        assert!(matches!(err, ConvertError::Unsupported(_)));
    }

    // ---- root shape -----------------------------------------------------------------

    #[test]
    fn array_root_is_rejected_as_not_object() {
        let err = convert(
            "t",
            "1.0",
            &json!({"type": "array", "items": {"type": "string"}}),
        )
        .unwrap_err();
        assert!(matches!(err, ConvertError::NotObjectSchema(_)));
    }

    #[test]
    fn scalar_root_is_rejected_as_not_object() {
        let err = convert("t", "1.0", &json!({"type": "string"})).unwrap_err();
        assert!(matches!(err, ConvertError::NotObjectSchema(_)));
    }

    #[test]
    fn boolean_root_is_rejected_as_not_object() {
        let err = convert("t", "1.0", &json!(true)).unwrap_err();
        assert!(matches!(err, ConvertError::NotObjectSchema(_)));
    }

    // ---- rejected keywords ------------------------------------------------------------

    #[test]
    fn one_of_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "payment": {"oneOf": [{"type": "string"}, {"type": "integer"}]}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.pointer.ends_with("/oneOf")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn general_multi_entry_allof_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "thing": {"allOf": [{"type": "string"}, {"minLength": 1}]}
            }
        }));
        assert!(matches!(err, ConvertError::Unsupported(_)));
    }

    #[test]
    fn multiple_of_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {"n": {"type": "integer", "multipleOf": 5}}
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.pointer.ends_with("/multipleOf")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn pattern_properties_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "bag": {"type": "object", "patternProperties": {"^x-": {"type": "string"}}}
            }
        }));
        assert!(matches!(err, ConvertError::Unsupported(_)));
    }

    #[test]
    fn min_items_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "tags": {"type": "array", "items": {"type": "string"}, "minItems": 1}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items.iter().any(|u| u.pointer.ends_with("/minItems")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn min_properties_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "minProperties": 1,
            "properties": {"id": {"type": "string"}}
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items.iter().any(|u| u.pointer == "/minProperties"),
                    "{items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn max_properties_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "bag": {"type": "object", "maxProperties": 5, "properties": {"id": {"type": "string"}}}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items
                        .iter()
                        .any(|u| u.pointer == "/properties/bag/maxProperties"),
                    "{items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn additional_items_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "tags": {"type": "array", "items": {"type": "string"}, "additionalItems": false}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items
                        .iter()
                        .any(|u| u.pointer == "/properties/tags/additionalItems"),
                    "{items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn arbitrary_unknown_keyword_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "amount": {"type": "number", "totallyMadeUpKeyword": 42}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items
                        .iter()
                        .any(|u| u.pointer == "/properties/amount/totallyMadeUpKeyword"),
                    "{items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn defs_container_and_annotations_are_still_accepted() {
        let (c, _) = convert_ok(json!({
            "type": "object",
            "title": "Order",
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": {
                "Address": {
                    "type": "object",
                    "description": "a mailing address",
                    "properties": {"city": {"type": "string"}}
                }
            },
            "properties": {
                "home": {"$ref": "#/$defs/Address", "description": "home address"}
            }
        }));
        assert_eq!(field(&c, "home").field_type, FieldType::Object);
    }

    #[test]
    fn boolean_subschema_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {"extra": true}
        }));
        assert!(matches!(err, ConvertError::Unsupported(_)));
    }

    #[test]
    fn property_name_with_dot_is_rejected() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {"a.b": {"type": "string"}}
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(items
                    .iter()
                    .any(|u| u.pointer.contains("a.b") || u.reason.contains("'.'")));
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn multiple_unsupported_keywords_are_all_reported_together() {
        let err = convert_err(json!({
            "type": "object",
            "properties": {
                "a": {"type": "integer", "multipleOf": 2},
                "b": {"oneOf": [{"type": "string"}, {"type": "integer"}]}
            }
        }));
        match err {
            ConvertError::Unsupported(items) => {
                assert!(
                    items.len() >= 2,
                    "expected both problems reported in one pass: {items:?}"
                );
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    // ---- LLM wrapper unwrapping --------------------------------------------------------

    #[test]
    fn unwraps_openai_chat_response_format() {
        let wrapped = json!({
            "type": "json_schema",
            "json_schema": {"name": "x", "schema": {"type": "object", "properties": {"a": {"type": "string"}}}}
        });
        let inner = unwrap_llm_schema_wrapper(&wrapped);
        assert_eq!(inner.get("type").and_then(Value::as_str), Some("object"));
    }

    #[test]
    fn unwraps_openai_responses_text_format() {
        let wrapped = json!({
            "text": {"format": {"type": "json_schema", "schema": {"type": "object", "properties": {}}}}
        });
        let inner = unwrap_llm_schema_wrapper(&wrapped);
        assert_eq!(inner.get("type").and_then(Value::as_str), Some("object"));
    }

    #[test]
    fn unwraps_anthropic_tool_input_schema() {
        let wrapped = json!({
            "name": "get_weather",
            "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}}
        });
        let inner = unwrap_llm_schema_wrapper(&wrapped);
        assert_eq!(inner.get("type").and_then(Value::as_str), Some("object"));
    }

    #[test]
    fn raw_schema_passes_through_unwrap_unchanged() {
        let raw = json!({"type": "object", "properties": {"a": {"type": "string"}}});
        let inner = unwrap_llm_schema_wrapper(&raw);
        assert_eq!(inner, &raw);
    }
}
