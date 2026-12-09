# Changelog

All notable changes to `@nightmoose/aischemagate`.

## Unreleased

- Streaming checks arrive through the `LLMGate` re-export once the `@nightmoose/contractgate-sdk` release that contains them is published. Import `StreamPart`, `CompletedField`, and `StreamingOptions` from `@nightmoose/contractgate-sdk/llm`.

- Re-exports `@nightmoose/contractgate-sdk` search helpers (`searchRelated`, `searchDuplicates`, `searchSuggest`, `searchReindex`) from RFC-122.

- `routeCheck()`, `RouteRecorder`, and `runRouteCheck()`: repeat-run route
  check. `routeCheck({apiKey, baseUrl, case, policy, traces, runs})` posts
  to `POST /route-check` and returns the result. `RouteRecorder` records one
  run's steps, including `gate()`, which runs the existing
  `LLMGate.validateOnly` tool gate and records `passed` from its verdict
  while returning the gate result unchanged; `trace()` builds the wire
  trace. `runRouteCheck()` drives a caller-supplied `runOnce` N times (live
  mode; the SDK never calls an LLM itself).

## 0.4.1 — 2026-10-28

Requires `@nightmoose/contractgate-sdk >= 0.4.1`.

- `aischemagateGuardrail` is a Vercel AI SDK `LanguageModelV4Middleware` (`wrapGenerate`) that validates structured JSON with `POST /egress/{id}` and, when `autoRepair` is set, re-prompts on semantic violations (`min`, `max`, `pattern`, `enum`, `compliance_mode`). `validateStructuredOutput` is the same check without a model. No new runtime dependency.

## 0.4.0 — 2026-10-13

Requires `@nightmoose/contractgate-sdk >= 0.4.0`: `ingest` uses `/v1/ingest` and returns failed batches as results. `LLMGate` is unchanged.

## 0.3.2 — 2026-10-13

Requires `@nightmoose/contractgate-sdk >= 0.3.2`: `llm` is optional for validate-only use.

## 0.3.1 — 2026-10-13

Versions now move in lockstep with `@nightmoose/contractgate-sdk`. Requires `@nightmoose/contractgate-sdk >= 0.3.1`,
which fixes contract-name lookup (Python) and returns failed validations as
`ok=False` results instead of raising.

## 0.1.0 — 2026-10-11

Initial release. Pure alias over `@nightmoose/contractgate-sdk >= 0.3.0`.

- Re-exports every public symbol of `@nightmoose/contractgate-sdk`
  (main entry).
- Re-exports `LLMGate`, `LLMResponseError`, `extractJson`,
  `MAX_RETRIES_CAP`, and the `LLMGateResult` / `LLMGateOptions` /
  `CompletionOptions` / `MessageOptions` types from
  `@nightmoose/contractgate-sdk/llm` (RFC-094).
- No behavior of its own. Breaking changes are shipped in the
  underlying SDK; this package tracks its minimum-version pin.
