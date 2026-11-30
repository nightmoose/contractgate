//! Repeat-run route check: pure evaluator shared by the gateway, the CLI
//! (`contractgate route-check --local`), and the SDKs' live-mode callers.
//!
//! The idea: record which required steps (tools) an agent actually ran, in
//! what order, across N repeated runs of the same case under a frozen setup,
//! and fail the release if any run skips a required step or breaks ordering.
//! A single run can look fine while still skipping a step on 1 run out of
//! 10; this check is what catches that.
//!
//! This module only evaluates a route that was already recorded. It never
//! calls an LLM and never judges whether an answer is correct; see
//! `docs/integrations/route-check.md`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------
// Request types
// ---------------------------------------------------------------------------

/// Maximum number of traces accepted in one request.
pub const MAX_TRACES: usize = 100;
/// Maximum number of steps accepted in one trace.
pub const MAX_STEPS_PER_TRACE: usize = 1000;
/// Tool name length bounds (inclusive).
pub const MIN_TOOL_LEN: usize = 1;
pub const MAX_TOOL_LEN: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteCheckRequest {
    pub case: Case,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub runs: Option<usize>,
    pub traces: Vec<Trace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Case {
    pub id: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default = "empty_object")]
    pub setup: Value,
}

fn empty_object() -> Value {
    Value::Object(Default::default())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Policy {
    #[serde(default)]
    pub required_steps: Vec<String>,
    #[serde(default)]
    pub order: Vec<OrderRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderRule {
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trace {
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub setup: Option<Value>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub tool: String,
    #[serde(default = "default_true")]
    pub passed: bool,
    #[serde(default)]
    pub contract_id: Option<String>,
}

fn default_true() -> bool {
    true
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Violation {
    SkippedRequiredStep {
        step: String,
        message: String,
    },
    OrderingViolation {
        before: String,
        after: String,
        message: String,
    },
    SetupDrift {
        message: String,
    },
}

impl Violation {
    fn skipped(step: &str) -> Self {
        Violation::SkippedRequiredStep {
            step: step.to_string(),
            message: format!("required step '{step}' did not run"),
        }
    }

    fn ordering(before: &str, after: &str) -> Self {
        Violation::OrderingViolation {
            before: before.to_string(),
            after: after.to_string(),
            message: format!("'{after}' ran without '{before}' occurring first"),
        }
    }

    fn setup_drift() -> Self {
        Violation::SetupDrift {
            message: "trace setup does not match the frozen case setup".to_string(),
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Violation::SkippedRequiredStep { message, .. } => message,
            Violation::OrderingViolation { message, .. } => message,
            Violation::SetupDrift { message } => message,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub index: usize,
    pub run_id: String,
    pub passed: bool,
    pub route: Vec<String>,
    pub blocked_by_gate: Vec<String>,
    pub violations: Vec<Violation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepStat {
    pub step: String,
    pub runs_present: usize,
    pub runs: usize,
    pub pass_rate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderingStat {
    pub before: String,
    pub after: String,
    pub runs_ok: usize,
    pub runs: usize,
    pub pass_rate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteCheckResult {
    pub verdict: String,
    pub release_blocking: bool,
    pub case_id: String,
    pub setup_fingerprint: String,
    pub runs: usize,
    pub passed_runs: usize,
    pub failed_runs: usize,
    pub steps: Vec<StepStat>,
    pub ordering: Vec<OrderingStat>,
    pub run_results: Vec<RunResult>,
    pub summary: String,
}

// ---------------------------------------------------------------------------
// Canonical JSON + fingerprint
// ---------------------------------------------------------------------------

/// Canonical JSON text: object keys sorted recursively, no insertion-order
/// dependence. Deliberately hand-rolled rather than relying on `serde_json`'s
/// default `BTreeMap` ordering, which is an incidental property of the
/// `preserve_order` feature being off, not a documented guarantee.
fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical(map.get(*key).expect("key came from this map"), out);
            }
            out.push('}');
        }
    }
}

/// `sha256(canonical_json(setup))` as lowercase hex.
pub fn setup_fingerprint(setup: &Value) -> String {
    hex::encode(Sha256::digest(canonical_json(setup).as_bytes()))
}

// ---------------------------------------------------------------------------
// Validation (400-class errors)
// ---------------------------------------------------------------------------

/// Validate request shape beyond what serde already enforces. Returns a
/// human-readable message on failure; the caller decides how to surface it
/// (gateway: `AppError::BadRequest`; CLI: exit 2).
pub fn validate_request(req: &RouteCheckRequest) -> Result<(), String> {
    if req.case.id.trim().is_empty() {
        return Err("case.id must not be empty".to_string());
    }
    if req.traces.is_empty() {
        return Err("at least one trace is required".to_string());
    }
    if req.traces.len() > MAX_TRACES {
        return Err(format!(
            "too many traces: {} (maximum {MAX_TRACES})",
            req.traces.len()
        ));
    }
    if let Some(runs) = req.runs {
        if runs != req.traces.len() {
            return Err(format!(
                "runs ({runs}) must equal traces.length ({})",
                req.traces.len()
            ));
        }
    }
    if req.policy.required_steps.is_empty() && req.policy.order.is_empty() {
        return Err(
            "policy must set required_steps or order; an empty policy checks nothing".to_string(),
        );
    }
    for rule in &req.policy.order {
        if rule.before.trim().is_empty() || rule.after.trim().is_empty() {
            return Err(
                "policy.order entries must set non-empty before/after tool names".to_string(),
            );
        }
    }
    for (trace_idx, trace) in req.traces.iter().enumerate() {
        if trace.steps.len() > MAX_STEPS_PER_TRACE {
            return Err(format!(
                "trace {trace_idx}: too many steps ({}, maximum {MAX_STEPS_PER_TRACE})",
                trace.steps.len()
            ));
        }
        for (step_idx, step) in trace.steps.iter().enumerate() {
            let len = step.tool.chars().count();
            if !(MIN_TOOL_LEN..=MAX_TOOL_LEN).contains(&len) {
                return Err(format!(
                    "trace {trace_idx} step {step_idx}: tool name must be {MIN_TOOL_LEN}..={MAX_TOOL_LEN} characters"
                ));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure evaluation
// ---------------------------------------------------------------------------

/// Whether ordering rule `before -> after` is satisfied for this effective
/// route. A `before` that never happens is fine as long as `after` never
/// happened either; a missing required `after` is the required-step check's
/// job, not this one's.
fn ordering_ok(route: &[String], rule: &OrderRule) -> bool {
    match route.iter().position(|t| t == &rule.after) {
        None => true,
        Some(after_pos) => route[..after_pos].iter().any(|t| t == &rule.before),
    }
}

fn evaluate_run(index: usize, trace: &Trace, policy: &Policy, case_fingerprint: &str) -> RunResult {
    let mut violations = Vec::new();

    let route: Vec<String> = trace
        .steps
        .iter()
        .filter(|s| s.passed)
        .map(|s| s.tool.clone())
        .collect();
    let blocked_by_gate: Vec<String> = trace
        .steps
        .iter()
        .filter(|s| !s.passed)
        .map(|s| s.tool.clone())
        .collect();

    if let Some(trace_setup) = &trace.setup {
        if setup_fingerprint(trace_setup) != case_fingerprint {
            violations.push(Violation::setup_drift());
        }
    }

    for step in &policy.required_steps {
        if !route.iter().any(|t| t == step) {
            violations.push(Violation::skipped(step));
        }
    }

    for rule in &policy.order {
        if !ordering_ok(&route, rule) {
            violations.push(Violation::ordering(&rule.before, &rule.after));
        }
    }

    let run_id = trace
        .run_id
        .clone()
        .unwrap_or_else(|| format!("run-{:02}", index + 1));

    RunResult {
        index,
        run_id,
        passed: violations.is_empty(),
        route,
        blocked_by_gate,
        violations,
    }
}

fn build_summary(
    verdict: &str,
    passed_runs: usize,
    runs: usize,
    steps: &[StepStat],
    ordering: &[OrderingStat],
    run_results: &[RunResult],
) -> String {
    let mut lines = Vec::new();
    if verdict == "FAIL" {
        lines.push(format!(
            "Route check FAIL (release-blocking): {passed_runs}/{runs} runs followed the required route"
        ));
    } else {
        lines.push(format!(
            "Route check PASS: {passed_runs}/{runs} runs followed the required route"
        ));
    }
    for s in steps {
        lines.push(format!(
            "  {}: {}/{} runs ({:.0}%)",
            s.step,
            s.runs_present,
            s.runs,
            s.pass_rate * 100.0
        ));
    }
    for o in ordering {
        lines.push(format!(
            "  {} before {}: {}/{} runs ({:.0}%)",
            o.before,
            o.after,
            o.runs_ok,
            o.runs,
            o.pass_rate * 100.0
        ));
    }
    let failing: Vec<&RunResult> = run_results.iter().filter(|r| !r.passed).collect();
    if !failing.is_empty() {
        lines.push(String::new());
        lines.push("Failing runs:".to_string());
        for r in failing {
            lines.push(format!("  {} (index {}):", r.run_id, r.index));
            for v in &r.violations {
                lines.push(format!("    - {}", v.message()));
            }
        }
    }
    lines.join("\n")
}

/// Evaluate a repeat-run route check. Pure: no I/O, no clock, no randomness.
/// This is the single source of truth, called by the gateway handler, the
/// CLI's `--local` mode, and indirectly (over HTTP) by the SDKs.
pub fn route_check(req: &RouteCheckRequest) -> Result<RouteCheckResult, String> {
    validate_request(req)?;

    let case_fingerprint = setup_fingerprint(&req.case.setup);
    let run_results: Vec<RunResult> = req
        .traces
        .iter()
        .enumerate()
        .map(|(idx, trace)| evaluate_run(idx, trace, &req.policy, &case_fingerprint))
        .collect();

    let runs = run_results.len();
    let steps: Vec<StepStat> = req
        .policy
        .required_steps
        .iter()
        .map(|step| {
            let runs_present = run_results
                .iter()
                .filter(|r| r.route.iter().any(|t| t == step))
                .count();
            StepStat {
                step: step.clone(),
                runs_present,
                runs,
                pass_rate: runs_present as f64 / runs as f64,
            }
        })
        .collect();

    let ordering: Vec<OrderingStat> = req
        .policy
        .order
        .iter()
        .map(|rule| {
            let runs_ok = run_results
                .iter()
                .filter(|r| ordering_ok(&r.route, rule))
                .count();
            OrderingStat {
                before: rule.before.clone(),
                after: rule.after.clone(),
                runs_ok,
                runs,
                pass_rate: runs_ok as f64 / runs as f64,
            }
        })
        .collect();

    let passed_runs = run_results.iter().filter(|r| r.passed).count();
    let failed_runs = runs - passed_runs;
    let verdict = if failed_runs > 0 { "FAIL" } else { "PASS" };
    let summary = build_summary(verdict, passed_runs, runs, &steps, &ordering, &run_results);

    Ok(RouteCheckResult {
        verdict: verdict.to_string(),
        release_blocking: failed_runs > 0,
        case_id: req.case.id.clone(),
        setup_fingerprint: case_fingerprint,
        runs,
        passed_runs,
        failed_runs,
        steps,
        ordering,
        run_results,
        summary,
    })
}

// ---------------------------------------------------------------------------
// OpenAPI
// ---------------------------------------------------------------------------

/// `POST /route-check` entry for the OpenAPI document (see
/// `v1_ingest::more_openapi_paths`). Schema matches the request/response
/// types above exactly.
pub fn merge_openapi(paths: &mut serde_json::Map<String, Value>) {
    let step_schema = serde_json::json!({
        "type": "object",
        "required": ["tool"],
        "properties": {
            "tool": {"type": "string", "minLength": 1, "maxLength": 128},
            "passed": {"type": "boolean", "default": true, "description": "false means the AISchemaGate tool gate refused the call; the step does not count as having run."},
            "contract_id": {"type": ["string", "null"]}
        }
    });
    let trace_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "run_id": {"type": ["string", "null"]},
            "setup": {"type": ["object", "null"], "description": "Defaults to case.setup when omitted."},
            "steps": {"type": "array", "maxItems": MAX_STEPS_PER_TRACE, "items": step_schema}
        }
    });
    let violation_schema = serde_json::json!({
        "type": "object",
        "required": ["kind", "message"],
        "properties": {
            "kind": {"type": "string", "enum": ["skipped_required_step", "ordering_violation", "setup_drift"]},
            "message": {"type": "string"},
            "step": {"type": "string", "description": "Present when kind is skipped_required_step."},
            "before": {"type": "string", "description": "Present when kind is ordering_violation."},
            "after": {"type": "string", "description": "Present when kind is ordering_violation."}
        }
    });
    let run_result_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "index": {"type": "integer"},
            "run_id": {"type": "string"},
            "passed": {"type": "boolean"},
            "route": {"type": "array", "items": {"type": "string"}},
            "blocked_by_gate": {"type": "array", "items": {"type": "string"}},
            "violations": {"type": "array", "items": violation_schema}
        }
    });
    let request_schema = serde_json::json!({
        "type": "object",
        "required": ["case", "policy", "traces"],
        "properties": {
            "case": {"type": "object", "required": ["id"], "properties": {
                "id": {"type": "string", "minLength": 1},
                "input": {"description": "String or any JSON value."},
                "setup": {"type": "object", "description": "Arbitrary JSON object: model, temperature, seed, tools, contract_version are the documented keys."}
            }},
            "policy": {"type": "object", "description": "required_steps and/or order; at least one must be non-empty.", "properties": {
                "required_steps": {"type": "array", "items": {"type": "string"}},
                "order": {"type": "array", "items": {"type": "object", "required": ["before", "after"], "properties": {
                    "before": {"type": "string"},
                    "after": {"type": "string"}
                }}}
            }},
            "runs": {"type": ["integer", "null"], "description": "If set, must equal traces.length."},
            "traces": {"type": "array", "minItems": 1, "maxItems": MAX_TRACES, "items": trace_schema}
        }
    });
    let response_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "verdict": {"type": "string", "enum": ["PASS", "FAIL"]},
            "release_blocking": {"type": "boolean"},
            "case_id": {"type": "string"},
            "setup_fingerprint": {"type": "string", "description": "sha256 hex of the canonical JSON of case.setup."},
            "runs": {"type": "integer"},
            "passed_runs": {"type": "integer"},
            "failed_runs": {"type": "integer"},
            "steps": {"type": "array", "items": {"type": "object", "properties": {
                "step": {"type": "string"},
                "runs_present": {"type": "integer"},
                "runs": {"type": "integer"},
                "pass_rate": {"type": "number"}
            }}},
            "ordering": {"type": "array", "items": {"type": "object", "properties": {
                "before": {"type": "string"},
                "after": {"type": "string"},
                "runs_ok": {"type": "integer"},
                "runs": {"type": "integer"},
                "pass_rate": {"type": "number"}
            }}},
            "run_results": {"type": "array", "items": run_result_schema},
            "summary": {"type": "string", "description": "Readable multi-line summary, release-blocking verdict, per-step and per-ordering-rule pass rates, then failing runs with their violations."}
        }
    });
    let error_schema = serde_json::json!({
        "type": "object",
        "properties": {"error": {"type": "string"}, "status": {"type": "integer"}}
    });

    paths.insert(
        "/route-check".into(),
        serde_json::json!({
            "post": {
                "operationId": "route_check",
                "summary": "Repeat-run route check (AISchemaGate): evaluate a recorded agent route across N runs",
                "description": "Pure evaluation: no DB reads or writes, nothing stored, not metered as ingestion/egress. Fails if any run skips a required step or breaks ordering across the N repeated traces. See docs/integrations/route-check.md.",
                "requestBody": {
                    "required": true,
                    "content": {"application/json": {"schema": request_schema}}
                },
                "responses": {
                    "200": {"description": "Check ran; result for both PASS and FAIL", "content": {"application/json": {"schema": response_schema}}},
                    "400": {"description": "Invalid input: empty or too many traces, runs/traces.length mismatch, empty policy, or a bad tool name", "content": {"application/json": {"schema": error_schema}}},
                    "401": {"description": "Missing or invalid X-Api-Key"}
                },
                "security": [{"ApiKeyAuth": []}]
            }
        }),
    );
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step(tool: &str) -> Step {
        Step {
            tool: tool.to_string(),
            passed: true,
            contract_id: None,
        }
    }

    fn step_blocked(tool: &str) -> Step {
        Step {
            tool: tool.to_string(),
            passed: false,
            contract_id: None,
        }
    }

    fn trace(steps: Vec<Step>) -> Trace {
        Trace {
            run_id: None,
            setup: None,
            steps,
        }
    }

    fn base_case() -> Case {
        Case {
            id: "loan-applicant-042".to_string(),
            input: json!("Should we approve applicant 042?"),
            setup: json!({"model": "gpt-4o-mini", "temperature": 0, "seed": 7}),
        }
    }

    fn base_policy() -> Policy {
        Policy {
            required_steps: vec!["screen_applicant".to_string(), "recommend".to_string()],
            order: vec![OrderRule {
                before: "screen_applicant".to_string(),
                after: "recommend".to_string(),
            }],
        }
    }

    fn req(traces: Vec<Trace>) -> RouteCheckRequest {
        RouteCheckRequest {
            case: base_case(),
            policy: base_policy(),
            runs: Some(traces.len()),
            traces,
        }
    }

    #[test]
    fn all_pass() {
        let traces = vec![
            trace(vec![step("screen_applicant"), step("recommend")]),
            trace(vec![step("screen_applicant"), step("recommend")]),
        ];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "PASS");
        assert!(!result.release_blocking);
        assert_eq!(result.passed_runs, 2);
        assert_eq!(result.failed_runs, 0);
        assert_eq!(result.steps[0].pass_rate, 1.0);
        assert_eq!(result.ordering[0].pass_rate, 1.0);
    }

    #[test]
    fn skipped_required_step() {
        let traces = vec![
            trace(vec![step("screen_applicant"), step("recommend")]),
            trace(vec![step("recommend")]), // screen_applicant skipped
        ];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "FAIL");
        assert!(result.release_blocking);
        assert_eq!(result.passed_runs, 1);
        assert_eq!(result.failed_runs, 1);
        let bad = &result.run_results[1];
        assert!(!bad.passed);
        assert!(matches!(
            bad.violations[0],
            Violation::SkippedRequiredStep { .. }
        ));
        if let Violation::SkippedRequiredStep { step, .. } = &bad.violations[0] {
            assert_eq!(step, "screen_applicant");
        }
        // screen_applicant present in 1/2 runs.
        let stat = result
            .steps
            .iter()
            .find(|s| s.step == "screen_applicant")
            .unwrap();
        assert_eq!(stat.runs_present, 1);
        assert_eq!(stat.pass_rate, 0.5);
    }

    #[test]
    fn ordering_violation_when_before_runs_after_after() {
        let traces = vec![trace(vec![step("recommend"), step("screen_applicant")])];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "FAIL");
        let run = &result.run_results[0];
        // Required steps are both present, so only the ordering rule fails.
        assert!(run
            .violations
            .iter()
            .any(|v| matches!(v, Violation::OrderingViolation { .. })));
        assert!(!run
            .violations
            .iter()
            .any(|v| matches!(v, Violation::SkippedRequiredStep { .. })));
        assert_eq!(result.ordering[0].runs_ok, 0);
    }

    #[test]
    fn ordering_satisfied_when_after_never_ran() {
        // `after` (recommend) never ran effectively; the ordering rule is
        // satisfied (missing `after` is the required-step check's job).
        let policy = Policy {
            required_steps: vec![],
            order: vec![OrderRule {
                before: "screen_applicant".to_string(),
                after: "recommend".to_string(),
            }],
        };
        let r = RouteCheckRequest {
            case: base_case(),
            policy,
            runs: Some(1),
            traces: vec![trace(vec![step("screen_applicant")])],
        };
        let result = route_check(&r).unwrap();
        assert_eq!(result.verdict, "PASS");
        assert_eq!(result.ordering[0].runs_ok, 1);
    }

    #[test]
    fn n_equals_one_works() {
        let traces = vec![trace(vec![step("screen_applicant"), step("recommend")])];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.runs, 1);
        assert_eq!(result.verdict, "PASS");
    }

    #[test]
    fn empty_steps_list_fails_every_required_step() {
        let traces = vec![trace(vec![])];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "FAIL");
        assert_eq!(result.run_results[0].violations.len(), 2); // both required steps skipped
        assert_eq!(result.steps[0].runs_present, 0);
        assert_eq!(result.steps[1].runs_present, 0);
    }

    #[test]
    fn gate_refused_step_does_not_count() {
        // screen_applicant was attempted but the tool gate refused it
        // (passed: false), so it never ran and still counts as skipped.
        let traces = vec![trace(vec![
            step_blocked("screen_applicant"),
            step("recommend"),
        ])];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "FAIL");
        let run = &result.run_results[0];
        assert_eq!(run.route, vec!["recommend".to_string()]);
        assert_eq!(run.blocked_by_gate, vec!["screen_applicant".to_string()]);
        assert!(run
            .violations
            .iter()
            .any(|v| matches!(v, Violation::SkippedRequiredStep { .. })));
    }

    #[test]
    fn setup_drift_detected() {
        let mut drifted = trace(vec![step("screen_applicant"), step("recommend")]);
        drifted.setup = Some(json!({"model": "gpt-4o", "temperature": 0, "seed": 7}));
        let traces = vec![drifted];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "FAIL");
        assert!(result.run_results[0]
            .violations
            .iter()
            .any(|v| matches!(v, Violation::SetupDrift { .. })));
    }

    #[test]
    fn setup_matching_fingerprint_is_not_drift() {
        let mut matching = trace(vec![step("screen_applicant"), step("recommend")]);
        matching.setup = Some(base_case().setup);
        let traces = vec![matching];
        let result = route_check(&req(traces)).unwrap();
        assert_eq!(result.verdict, "PASS");
    }

    #[test]
    fn canonical_json_key_order_independent() {
        let a = json!({"b": 1, "a": 2});
        let b = json!({"a": 2, "b": 1});
        assert_eq!(setup_fingerprint(&a), setup_fingerprint(&b));
    }

    #[test]
    fn validation_rejects_empty_traces() {
        let r = RouteCheckRequest {
            case: base_case(),
            policy: base_policy(),
            runs: None,
            traces: vec![],
        };
        assert!(route_check(&r).unwrap_err().contains("at least one trace"));
    }

    #[test]
    fn validation_rejects_too_many_traces() {
        let traces = (0..101)
            .map(|_| trace(vec![step("screen_applicant"), step("recommend")]))
            .collect();
        let r = RouteCheckRequest {
            case: base_case(),
            policy: base_policy(),
            runs: None,
            traces,
        };
        assert!(route_check(&r).unwrap_err().contains("too many traces"));
    }

    #[test]
    fn validation_rejects_runs_mismatch() {
        let traces = vec![trace(vec![step("screen_applicant"), step("recommend")])];
        let r = RouteCheckRequest {
            case: base_case(),
            policy: base_policy(),
            runs: Some(2),
            traces,
        };
        assert!(route_check(&r)
            .unwrap_err()
            .contains("must equal traces.length"));
    }

    #[test]
    fn validation_rejects_empty_policy() {
        let traces = vec![trace(vec![step("screen_applicant")])];
        let r = RouteCheckRequest {
            case: base_case(),
            policy: Policy::default(),
            runs: None,
            traces,
        };
        assert!(route_check(&r).unwrap_err().contains("empty policy"));
    }

    #[test]
    fn validation_rejects_bad_tool_name() {
        let traces = vec![trace(vec![step(""), step("recommend")])];
        let r = req(traces);
        assert!(route_check(&r).unwrap_err().contains("1..=128 characters"));

        let too_long = "x".repeat(129);
        let traces = vec![trace(vec![step(&too_long), step("recommend")])];
        let r = req(traces);
        assert!(route_check(&r).unwrap_err().contains("1..=128 characters"));
    }

    #[test]
    fn validation_rejects_too_many_steps_in_one_trace() {
        let steps: Vec<Step> = (0..1001).map(|_| step("screen_applicant")).collect();
        let traces = vec![trace(steps)];
        let r = RouteCheckRequest {
            case: base_case(),
            policy: base_policy(),
            runs: None,
            traces,
        };
        assert!(route_check(&r).unwrap_err().contains("too many steps"));
    }

    #[test]
    fn validation_rejects_empty_case_id() {
        let mut c = base_case();
        c.id = "  ".to_string();
        let r = RouteCheckRequest {
            case: c,
            policy: base_policy(),
            runs: None,
            traces: vec![trace(vec![step("screen_applicant"), step("recommend")])],
        };
        assert!(route_check(&r).unwrap_err().contains("case.id"));
    }

    #[test]
    fn validation_rejects_bad_order_rule() {
        let policy = Policy {
            required_steps: vec![],
            order: vec![OrderRule {
                before: "".to_string(),
                after: "recommend".to_string(),
            }],
        };
        let r = RouteCheckRequest {
            case: base_case(),
            policy,
            runs: None,
            traces: vec![trace(vec![step("recommend")])],
        };
        assert!(route_check(&r).unwrap_err().contains("policy.order"));
    }

    #[test]
    fn order_rule_may_name_tool_outside_required_steps() {
        let policy = Policy {
            required_steps: vec!["recommend".to_string()],
            order: vec![OrderRule {
                before: "optional_tool".to_string(),
                after: "recommend".to_string(),
            }],
        };
        let r = RouteCheckRequest {
            case: base_case(),
            policy,
            runs: None,
            traces: vec![trace(vec![step("optional_tool"), step("recommend")])],
        };
        let result = route_check(&r).unwrap();
        assert_eq!(result.verdict, "PASS");
    }

    #[test]
    fn summary_text_mentions_fail_and_release_blocking() {
        let traces = vec![
            trace(vec![step("screen_applicant"), step("recommend")]),
            trace(vec![step("recommend")]),
        ];
        let result = route_check(&req(traces)).unwrap();
        assert!(result.summary.contains("FAIL (release-blocking)"));
        assert!(result
            .summary
            .contains("1/2 runs followed the required route"));
        assert!(result.summary.contains("Failing runs:"));
    }

    #[test]
    fn summary_text_pass() {
        let traces = vec![trace(vec![step("screen_applicant"), step("recommend")])];
        let result = route_check(&req(traces)).unwrap();
        assert!(result.summary.starts_with("Route check PASS: 1/1 runs"));
        assert!(!result.summary.contains("Failing runs"));
    }
}
