# MCP proxy: gate tool calls at the protocol layer

[Gate an agent's tools](gate-agent-tools.md) shows how to call the
AISchemaGate egress gate from inside a tool's own code. That works, but it
asks every tool you own to remember to call it, and it does nothing for a
tool server you don't own: a model that skips `egress_validate` skips the
check. This page covers the other way to wire the same gate in: a small
local proxy that sits between the agent and the other MCP tool servers, so
there is nothing to skip.

**What you will see.** The example
([`examples/aisg-mcp-proxy`](https://github.com/nightmoose/contractgate/tree/staging/examples/aisg-mcp-proxy))
runs a loan-screening case through a real proxy and a real mock tool
server. A scripted client (no LLM needed) calls `screen_applicant` then
`recommend` across ten runs. Bad arguments (an undeclared field, a
malformed id, a decision outside the allowed set) never reach the tool. A
good call's result comes back with its email masked, its SSN dropped, and
an internal field the contract never declared stripped out, because the
result is checked against its own contract before the agent reads it. The
ten runs are written as a trace and checked with the same repeat-run
[route check](route-check.md) used elsewhere in this repo, so a release
fails if any run skipped `screen_applicant` or called `recommend` first,
even when the result on every run still looked fine.

## Architecture

```
AI agent or scripted client
        |  MCP stdio (tools/list, tools/call)
        v
the proxy (this example)
  - allowlist filter: config intersected with what downstream advertises
  - LLMGate.validateOnly on arguments, before any downstream call
  - spawn/forward to allowlisted downstream stdio servers only
  - LLMGate.validateOnly on the result, before the agent sees it
  - write a trace in the exact POST /route-check schema
        |  MCP stdio to child processes listed in config
        v
a downstream MCP tool server (the example's own mock server, or yours)
        |
        +-- HTTPS only, from the proxy process itself, to CONTRACTGATE_BASE_URL
              POST /egress/{contract_id}     (the tool gate)
              POST /route-check               (after the runs, optional submit)
```

The proxy is the only MCP server the host's config points at. It never
hands the agent a direct handle to a downstream server.

## Config reference

`proxy.config.yaml`:

```yaml
servers:
  - name: mock-loan
    command: npx
    args: ["tsx", "src/mock-loan-server.ts"]
    tools: ["screen_applicant", "recommend"]

tools:
  screen_applicant:
    argsContract: screen_applicant_args
    resultContract: screen_applicant_result
  recommend:
    argsContract: recommend_args
    resultContract: recommend_result

traces:
  path: traces.json
```

- `servers[].command` / `args` / `cwd` / `env`: the exact child process the
  proxy may spawn. `command` must be a real executable, not a shell
  string: `sh -c "..."`, `bash -c "..."`, and similar are rejected when the
  config is parsed, not at call time. No `url`, no SSE transport — v1
  supports stdio downstream servers only.
- `servers[].tools`: the tools this server is allowed to serve. The
  allowlist the agent actually sees is this list intersected with what the
  server's own `tools/list` advertises at startup, so a server that drops
  a tool (or never had it) does not silently widen what the proxy offers.
- `tools.<name>.argsContract` / `.resultContract`: the AISchemaGate
  contract name or UUID gating that tool's arguments and result.
  Resolution and the gate call are the same `LLMGate.validateOnly` used in
  [`gate-agent-tools.md`](gate-agent-tools.md).

Environment: `CONTRACTGATE_API_KEY`, `CONTRACTGATE_BASE_URL` (default
`https://api.datacontractgate.com`), `GATE_DRY_RUN` (default `1`: checks
without writing an audit or quarantine row).

## How a refusal is recorded

- **Arguments refused.** The tool never ran. The route-check step is
  `{"tool": "...", "passed": false, "contract_id": "..."}`. The downstream
  server is never called.
- **Result refused.** The tool already ran by the time this is known, so
  the step stays `passed: true` — the call happened. The agent gets a tool
  error naming the violations and never sees the raw result. This is not a
  separate route-check event; recording it as `passed: false` would
  misreport a call that did happen as one that did not.
- **Unknown or not-currently-routed tool name.** Rejected locally, never
  forwarded, logged as a sandbox denial. If the name is one of the proxy's
  configured tools (just not currently live, for example because the
  downstream server stopped advertising it), it is also recorded
  `passed: false`, because the call did not run.

## Traces feed the same route check

Every run's steps are the input to
[`POST /route-check`](route-check.md): write them to a file as the proxy
runs, then either submit them to a live gateway with `routeCheck()` from
`@nightmoose/aischemagate`, or evaluate locally with
`contractgate route-check --local`, no network and no key:

```bash
contractgate route-check --case case.json --traces traces.json --local
```

There is no meta-tool the agent can call to grade itself; submission is a
separate step the user (or CI) runs, not something exposed inside the MCP
session.

## What this is not

- **Not a hosted or multi-tenant service.** One local process, run by you.
  No new Fly app, no new gateway route, no migration.
- **Not a kernel sandbox.** The sandbox guarantee is: only the configured
  stdio child processes may be spawned, no shell wrapping, no HTTP/SSE
  transport, and the proxy's own outbound network is limited to
  `CONTRACTGATE_BASE_URL`. What a downstream server does with its own
  process and its own network is outside this sandbox; point it at a
  server binary you trust.
- **Not an authorization system.** Same limit as the gate it wraps: it
  checks the values in a call and its result, not who is allowed to make
  the call. See "What DataContractGate is not" in
  [`gate-agent-tools.md`](gate-agent-tools.md).
- **Not the official MCP server.** `@nightmoose/contractgate-mcp-server`
  (see [`mcp-reference.md`](../mcp-reference.md)) is a set of
  DataContractGate / AISchemaGate API tools an agent may *choose* to call.
  This proxy sits in front of *other* MCP tool servers instead, so the
  model cannot choose to skip the check. Point a host's `mcpServers` config
  at one or the other for different reasons — not both pointed at the same
  downstream tools.
- **Top-level fields only, same as the gate it wraps.** `compliance_mode`,
  `transform`, and `egress_leakage_mode` apply to top-level fields of each
  tool's arguments and result. A nested object is checked for its declared
  keys, but undeclared keys inside it pass through.

## See also

- [Gate an agent's tools](gate-agent-tools.md): the underlying tool gate,
  called from inside your own tool code instead of at the protocol layer.
- [Repeat-run route check](route-check.md): the trace format and evaluator
  this example writes to and checks against.
- [`docs/mcp-reference.md`](../mcp-reference.md): the official MCP server,
  a different entry point from this example.
- `examples/aisg-mcp-proxy/README.md`: file map, sandbox rules, and exact
  commands for the offline and live-gateway paths.
