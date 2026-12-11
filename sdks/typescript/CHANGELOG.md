# Changelog

All notable changes to `@nightmoose/contractgate-sdk`.

## Unreleased

- `LLMGate` can check a structured JSON stream field by field. Pass `stream: true` with `streaming: { onViolation: 'flag' }` (default policy) or `'abort'`, or wrap an open stream with `gate.stream`. `stream: true` without `streaming` still throws. One egress call runs at the end. `autoRepair` is not supported on a stream yet.

## 0.4.3

- `Client.searchRelated`, `searchDuplicates`, `searchSuggest`, and `searchReindex` (RFC-122 semantic contract search).
- Free-plan search gates answer HTTP 402 with `plan_limit` (documented in `docs/contract-search-reference.md`); legacy 403 with the same body is still accepted by the dashboard and MCP.
- Version aligned with DataContractGate 0.4.3.

## 0.4.2 (2026-11-26)

- `Contract.fromYaml` accepts ODCS v3.x documents (no `ontology`): fields are
  read from `schema[0].properties[]` (`logicalType`, or `physicalType` when it
  is absent; `required`, `primaryKey`, `enum`, `logicalTypeOptions`), a map
  `description` is read as text, and unknown ODCS fields are ignored. Mirrors
  the Python SDK and the gateway.
- `ontology` is optional in native contracts.
- ODCS `date` and `timestamp` read as strings, and `unique` / quality rules are
  not checked locally (this SDK has no date type or quality rules).
- Version aligned with DataContractGate 0.4.2.

## 0.4.1 — 2026-10-28

Version alignment with DataContractGate 0.4.1. No SDK API changes.

## 0.4.0 — 2026-10-13

- `ingest` now posts to `/v1/ingest/{contract_id}` (was the legacy
  `/ingest`), so each result carries `index` and `quarantine_id`.
- **Behavior change:** a batch where every event fails, or a rejected
  `atomic` batch, resolves to a `BatchIngestResponse` with per-event results and violations instead of
  throwing `ValidationFailedError` on the gateway's 422. Only a 422 without
  per-event results (an idempotency conflict) still throws.
- `version` is sent as the `version` query parameter; the
  `"<uuid>@<version>"` contract-id form is still accepted.
- `IngestEventResult` gains `index` and `quarantine_id` (`number | null`, `string | null`).

## 0.3.2 — 2026-10-13

- `LLMGate`: `llm` is now optional. `validateOnly()` never calls a provider, so
  it no longer needs a dummy client; `completion()` and `message()` throw
  `TypeError` when no `llm` is bound.

## 0.3.1 — 2026-10-13

Fixes from end-to-end testing against production. No API changes.

- Fix: a rejected LLM output now resolves to `{ ok: false, violations: [...] }`
  instead of throwing `ValidationFailedError`. The gateway answers 422 when every
  event fails, which is always true for a gate's single-event batch, so
  `validateOnly` and the `autoRepair` loop never saw the violations. A 422
  without an egress body (e.g. a deprecated version pin) still throws.
- Default `baseUrl` is `https://api.datacontractgate.com` (was the dashboard host).

## 0.3.0 — 2026-10-11

RFC-094. Adds the `./llm` subpath export for LLM output validation. No
breaking changes to the main entry point.

- New: `@nightmoose/contractgate-sdk/llm` exports `LLMGate`,
  `LLMResponseError`, `LLMGateResult`, `extractJson`, `MAX_RETRIES_CAP`.
- `LLMGate` wraps `/egress/{contract_id}` with response-shape extraction
  and a bounded auto-repair re-prompt loop. Caller binds their own LLM
  client (OpenAI / Anthropic / Ollama / vLLM) via `llm`; the SDK takes
  no runtime dependency on provider SDKs.
- `extractJson(response)` handles OpenAI chat JSON mode, OpenAI
  tool_calls, OpenAI Responses `output_parsed`, Anthropic `tool_use`
  and text-block JSON, raw strings (with markdown-fence tolerance),
  and plain-object passthrough.
- Streaming responses are rejected in v1 (`LLMResponseError`).
- `LLMGate.maskPrompt(payload, { promptContractId })` returns the
  RFC-004-transformed form of a prompt dict via
  `ingest({ dryRun: true })`.
- Sister alias package `@nightmoose/aischemagate` ships at the same cut.

## 0.2.0 — 2026-09-30

RFC-018 initial launch of the TypeScript SDK.

- `Client` with `ingest`, `egress`, `audit`, `stats`, contract/version
  reads, playground.
- Local validator mirroring the Rust engine (parity-locked via shared
  fixture corpus).
- Error hierarchy mapped from HTTP status.
