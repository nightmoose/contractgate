# Changelog

All notable changes to the `contractgate` Python SDK.

## Unreleased

- `LLMGate` and `AsyncLLMGate` can check a structured JSON stream field by field. Pass `stream=True` with `streaming={"on_violation": "flag"}` (default policy) or `"abort"`, or wrap an open stream with `gate.stream`. `stream=True` without `streaming` still raises. One egress call runs at the end. `auto_repair` is not supported on a stream yet.

## 0.4.3

- `Client.search_related`, `search_duplicates`, `search_suggest`, and `search_reindex` (RFC-122 semantic contract search), plus the same on `AsyncClient`.
- Free-plan search gates answer HTTP 402 with `plan_limit` (see `docs/contract-search-reference.md`).
- Version aligned with DataContractGate 0.4.3.

## 0.4.2 (2026-11-26)

- New `contractgate-py synth` command (also `python -m contractgate synth`) that
  calls the gateway's `POST /contracts/synth` (RFC-117, RFC-118). Takes a
  contract file or `--contract-id` / `--version`, plus `--rows`,
  `--invalid`, `--seed`, `--anchor` (RFC 3339 time for freshness rules),
  `--envelope` and `--format json|csv`. The key comes from `--api-key` or
  `CONTRACTGATE_API_KEY`; the URL from `--base-url` or
  `CONTRACTGATE_BASE_URL`. Exit 1 names an unsatisfiable rule.
- `Client.synth(...)` / `AsyncClient.synth(...)` for the same endpoint.
- The console script is `contractgate-py`, not `contractgate`, so it never
  shadows the Rust `contractgate` binary when both are installed.
- The local validator (`Contract.compile()` / `validate`) now enforces
  `cross_field:` rules (including per-item `lines[].qty` paths), quality
  `completeness` and `freshness` rules, patterns inside array items, and
  `null_as_absent`, and counts string lengths in UTF-8 bytes. Results match
  the gateway on the shared parity corpus (`tests/fixtures/parity/rfc118.json`).
  `validate(..., now=...)` pins the clock for freshness.
- `Cargo.toml` and `mcp/` are at 0.4.2 too, so a `v0.4.2` tag passes the
  release version checks.
- Fix: repair hints no longer create two user messages in a row. When the
  conversation ends with a user turn, `LLMGate` / `AsyncLLMGate` fold the
  hint into that turn (string content or an extra text content part), so
  roles keep alternating. Chat templates such as Gemma's rejected the old
  shape with "Conversation roles must alternate".
- `LLMGate` / `AsyncLLMGate` check repaired output for invented values.
  After a repair attempt passes the contract, identifier and amount fields
  whose value does not occur in the source text are set to `null` (or left
  out, if the contract rejects `null`) and the payload is validated again.
  If the contract still fails, the attempt fails with the new client-side
  violation kind `provenance_violation` and the model is re-prompted while
  retries remain. On by default; configure with
  `provenance=ProvenanceCheck(...)` or turn off with `provenance=False`.
  `completion` / `message` accept `source_text=` (default: the user
  messages). Findings are on `LLMGateResult.provenance`. The package
  version stays 0.4.1.
- The local validator enforces `format: email`, `uuid`, and `uri` / `url`
  with the same rules as the Rust engine. Unknown format names still pass.
  The package version stays 0.4.1: a release tag must match both
  `Cargo.toml` and `pyproject.toml`, and this fix does not ship on its own.
- `type: date` and `type: timestamp` parse and validate with the same rules
  as the Rust engine (`YYYY-MM-DD` calendar dates, RFC 3339 date-times,
  including offsets and leap days). The package version stays 0.4.1.

## 0.4.1 — 2026-10-28

Version alignment with DataContractGate 0.4.1. No SDK API changes.

## 0.4.0 — 2026-10-13

- `ingest` now posts to `/v1/ingest/{contract_id}` (was the legacy
  `/ingest`), so each result carries `index` and `quarantine_id`.
- **Behavior change:** a batch where every event fails, or a rejected
  `atomic` batch, returns a `BatchIngestResponse` with per-event results and violations instead of
  raising `ValidationFailedError` on the gateway's 422. Only a 422 without
  per-event results (an idempotency conflict) still raises.
- `version` is sent as the `version` query parameter; the
  `"<uuid>@<version>"` contract-id form is still accepted.
- `IngestEventResult` gains `index` and `quarantine_id` (optional, default `None`).

## 0.3.2 — 2026-10-13

- `LLMGate` / `AsyncLLMGate`: `llm` is now optional. `validate_only()` never
  calls a provider, so it no longer needs a dummy client; `completion()` and
  `message()` raise `ValueError` when no `llm` is bound.

## 0.3.1 — 2026-10-13

Fixes from end-to-end testing against production. No API changes.

- Fix: `LLMGate(contract_id="<name>")` crashed with `KeyError: 'created_at'`.
  `GET /contracts` returns summary rows without timestamps;
  `ContractResponse.created_at` / `updated_at` are now optional.
- Fix: a rejected LLM output now returns `LLMGateResult(ok=False, violations=[...])`
  instead of raising `ValidationFailedError`. The gateway answers 422 when every
  event fails, which is always true for a gate's single-event batch, so
  `validate_only` and the `auto_repair` loop never saw the violations. A 422
  without an egress body (e.g. a deprecated version pin) is still raised.
- Default `base_url` is `https://api.datacontractgate.com` (was the dashboard host).

## 0.3.0 — 2026-10-11

RFC-094. Adds the `contractgate.llm` submodule for LLM output
validation. No breaking changes.

- New: `contractgate.llm.LLMGate` and `contractgate.llm.AsyncLLMGate`
  wrap `/egress/{contract_id}` with response-shape extraction and a
  bounded auto-repair re-prompt loop. Caller binds their own LLM
  client (OpenAI / Anthropic / Ollama / vLLM) via `llm=...`; the SDK
  takes no runtime dependency on provider SDKs.
- New: `contractgate.llm.extract_json(response)` handles OpenAI chat
  JSON mode, OpenAI tool_calls, OpenAI Responses `output_parsed`,
  Anthropic `tool_use` and text-block JSON, raw strings (with
  markdown-fence tolerance), and dict passthrough.
- New: `contractgate.llm.LLMResponseError` for streaming responses
  (rejected in v1) and unparseable shapes.
- New: `LLMGate.mask_prompt(payload, prompt_contract_id=...)` returns
  the RFC-004-transformed form of a prompt dict via
  `ingest(dry_run=True)`.
- Sister alias package `aischemagate` ships at the same cut.

## 0.1.0 — 2026-04-28

Initial scaffold per RFC-005.

- `Client` (sync) + `AsyncClient` (async) over httpx.
- `ingest`, `audit`, `get_contract`, `get_version`, `playground`.
- Local validator (`Contract.from_yaml`, `CompiledContract.validate`).
- Strict parity with Rust validator: same `ViolationKind`, same field
  paths, same message text. Locked via shared fixture corpus.
- No PII transforms in the local validator (RFC-004 invariant).
