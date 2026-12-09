# RFC-123: AISchemaGate streaming validation

**Status:** Accepted
**Date:** 2026-12-08
**Depends on:** RFC-094 (LLM output guard), RFC-029 (egress validation)

Phase 1 of the approved streaming design. SDK only. No gateway, dashboard,
database, or MCP change.

## Decisions

1. The mid-stream default is `flag`: keep streaming and report the early
   violation. `abort` is opt-in. Abort closes the provider stream. Text
   already yielded cannot be taken back.
2. Early checks run locally in the SDK against a contract fetched once and
   cached on the gate. A pinned version uses `get_version` / `getVersion`.
   Otherwise the gate uses `get_latest_stable` / `getLatestStable`. The YAML
   is compiled with the existing contract code and checked with the existing
   local validator. Exactly one normal egress call is made at stream end on
   the object that was parsed. That call is the verdict and writes the audit
   or quarantine row the same way a non-streaming check does.
3. No dashboard, gateway, MCP, or database change in this phase.

## Behavior

`stream=True` / `stream: true` without a `streaming` argument still raises
`LLMResponseError`. `streaming` without `stream` also raises. `gate.stream`
wraps a stream the caller already opened and defaults to `flag`.

Each chunk is yielded with the fields whose values closed in that chunk.
Early checks cover type, pattern, format, enum, range, length, nested fields
inside the value, and `undeclared_field` when `compliance_mode` is on. They
do not cover missing required fields, cross-field rules, whole-object
metrics, completeness, freshness, uniqueness, provenance, transforms, or
egress leakage. Those wait for the final egress call.

If the accumulated text is not a complete JSON object, the egress payload is
the object built from the top-level fields that finished (possibly `{}`), so
the gateway still records the failure.

If the contract fetch fails, streaming continues with no early checks (one
warning) and the final egress call still decides.

Accumulated text is capped at 1 MB. Past the cap, parsing and early checks
stop. Chunks still pass through.

`auto_repair` / `autoRepair` with a stream raises `LLMResponseError`. It is
not supported yet. Parts are only produced for the streamed attempt.

Provenance on `completion` and `message` follows the non-streaming attempt-1
rules. `gate.stream` has no prompt, so it skips that step.

## Out of scope

Vercel AI SDK `wrapStream`, LangChain, LlamaIndex, and Instructor streaming,
repair inside a stream, dashboard, migrations, and the Rust gateway.
