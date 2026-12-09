# Changelog

All notable changes to the `aischemagate` Python package.

## Unreleased

- Streaming checks arrive through the `LLMGate` re-export once the `contractgate` release that contains them is published. Import `StreamPart`, `CompletedField`, and `StreamingOptions` from `contractgate.llm` when that release is installed. An older `contractgate` still imports.

- Re-exports `contractgate` search helpers (`search_related`, `search_duplicates`, `search_suggest`, `search_reindex`) added in RFC-122.

- `aischemagate.route_check`: repeat-run route check. `route_check()` posts a
  case/policy/traces payload to `POST /route-check` and returns a
  `RouteCheckResult`. `RouteRecorder` records one run's steps, including
  `gate()`, which runs the existing `LLMGate.validate_only` tool gate and
  records `passed`/`contract_id` from its verdict while returning the gate
  result unchanged. `run_route_check()` drives a caller-supplied `run_once`
  N times (live mode; the SDK never calls an LLM itself). Also runnable as
  `python -m aischemagate.route_check --case case.json --traces traces.json
  [--json]`, exit codes 0 (PASS), 1 (FAIL, release-blocking), 2 (could not
  run).

## 0.5.0 — 2026-10-28

Optional framework adapters. The base install still does not import them.

- `aischemagate[langchain]`: `AISchemaGateParser`, a LangChain `BaseOutputParser`. `parse` checks the model text with `POST /egress/{contract_id}` (a contract name is resolved with `GET /contracts`) and returns the egress payload, or raises `OutputParserException`.
- `aischemagate[llamaindex]`: the same parser for LlamaIndex `BaseOutputParser`. A rejection raises `AISchemaGateRejected`.
- `aischemagate[instructor]`: `AISchemaGateHook.guard` runs that structural check before Pydantic field validation on the response model Instructor validates.
- Token streams are rejected. Streaming chunk validation is not included.

## 0.4.0 — 2026-10-13

Requires `contractgate >= 0.4.0`: `ingest` uses `/v1/ingest` and returns failed batches as results. `LLMGate` is unchanged.

## 0.3.2 — 2026-10-13

Requires `contractgate >= 0.3.2`: `llm` is optional for validate-only use.

## 0.3.1 — 2026-10-13

Versions now move in lockstep with `contractgate`. Requires `contractgate >= 0.3.1`,
which fixes contract-name lookup (Python) and returns failed validations as
`ok=False` results instead of raising.

## 0.1.0 — 2026-10-11

Initial release. Pure alias over `contractgate >= 0.3.0`.

- Re-exports every public symbol of `contractgate`.
- Re-exports `LLMGate`, `AsyncLLMGate`, `LLMGateResult`,
  `LLMResponseError`, `extract_json`, and `MAX_RETRIES_CAP` from
  `contractgate.llm` (RFC-094).
- No behavior of its own. Breaking changes are shipped in
  `contractgate`; this package tracks its minimum-version pin.
