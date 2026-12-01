# RFC-121 — AISchemaGate MCP proxy demo

**Status:** Shipped (example)
**Date:** 2026-11-30
**Depends on:** RFC-090 (official MCP server), RFC-094/§4 and the egress
tool gate (`docs/integrations/gate-agent-tools.md`), the repeat-run route
check (`docs/integrations/route-check.md`), RFC-108 / RFC-111 (dependency
licenses)

## Problem

`docs/integrations/gate-agent-tools.md` says plainly: DataContractGate "does
not sit in front of other MCP servers," so a model that skips
`egress_validate` skips the check. That is accurate for the product. It
leaves a gap for anyone who wants the check enforced at the protocol layer
instead of inside each tool's own code: a registry entry for a standalone
`mcp-proxy` portfolio piece was approved on 2026-11-04 and never started.
Separately, an internal GTM checklist (2026-11-26) named the same gap: a
small wrapper in front of an MCP server that calls `/egress` on tool
arguments and results.

On 2026-11-30 this was folded into AISchemaGate as a documented example
instead of a new product or service.

## Decision

Ship `examples/aisg-mcp-proxy/`: one local Node process that is the only
MCP server an agent host sees. It advertises an allowlisted set of tools
(the intersection of its own config and what each downstream stdio server
actually advertises), gates every `tools/call`'s arguments against an
AISchemaGate contract before forwarding, gates the result before the agent
may read it, and writes a trace in the exact `POST /route-check` schema.

This is explicitly **not**:

- A new product capability. `src/egress.rs`, `src/route_check.rs`, the
  official MCP server (`mcp/`), and every public SDK API are unchanged.
- A hosted or multi-tenant gateway. No new Fly app, no new Vercel project,
  no new gateway route, no migration.
- A kernel-level sandbox. "Sandbox" means: only the stdio child processes
  listed in the proxy's own config may be spawned, no shell wrapping, no
  HTTP/SSE transport in v1, and the proxy's own outbound network is limited
  to `CONTRACTGATE_BASE_URL`. What a downstream server does with its own
  process is outside this sandbox, the same as running any other program.

### Why a proxy and not a change to `mcp/`

`mcp/` publishes `@nightmoose/contractgate-mcp-server`: tools an agent may
*choose* to call, including `egress_validate`. Turning that server into a
proxy would conflate two different things one package does, and a model
can always decline to call a tool it is offered. A proxy earns the
guarantee the docs currently disclaim ("a model that skips the call skips
the check") by being the only MCP endpoint the host can reach at all. The
two stay documented as separate entry points
(`docs/mcp-reference.md`).

### Why stdio only, and why no `@modelcontextprotocol/*`

Same reasoning as RFC-108 / RFC-111 for `mcp/`: `tmcp` (MIT) with
`@tmcp/transport-stdio` and `@tmcp/adapter-zod`, pinned to the versions
`mcp/` already uses. `@modelcontextprotocol/*` stays out of this example
and its lockfile for the same reason it came out of `mcp/`. Downstream
connections use a small in-tree stdio JSON-RPC client
(`src/stdio-client.ts`, Node `child_process`, no new package) instead of
pulling in an MCP client SDK, since this example only ever needs
`initialize`, `tools/list`, and `tools/call`.

Streamable HTTP and SSE downstream transports are out of scope for the
same SSRF/unexpected-egress reason `gate-agent-tools.md` already states
for the egress gate's own top-level-fields limit: a v1 that only spawns
configured stdio processes has no arbitrary-URL surface to defend. A later
RFC can revisit remote MCP transports if a real use case needs one.

### Route-check semantics this locks down

A tool call an argument gate refuses never ran, so its trace step is
`passed: false` and the downstream server is never invoked. A tool call
whose *result* the gate refuses already ran by the time that is known, so
the step stays `passed: true`; the agent gets a tool error naming the
violations and never sees the raw result. Recording a refused result as
`passed: false` would silently break route-check (the tool did run). This
example's tests lock that distinction down directly.

### License and dependency notes

New dependencies beyond what `mcp/` already pins: `@nightmoose/aischemagate`
(MIT, already published) and `yaml` (ISC) for parsing `proxy.config.yaml`
and the contract files in the example's offline fixture gate. Both are on
the allow list used throughout this repo (MIT, ISC, BSD-2-Clause,
BSD-3-Clause, 0BSD, Apache-2.0; RFC-111 removed the CI gate on this list,
not the list itself as a guideline). `@modelcontextprotocol/*` is not
added anywhere, including this example's own lockfile.

The published `@nightmoose/aischemagate` npm release (0.4.1) predates the
route-check additions to that SDK (`RouteRecorder`, `routeCheck`). This
example imports those from the locally built `sdks/aischemagate/typescript`
package instead, the same workaround `examples/aisg-route-check/demo.mjs`
already uses for its own demo script. Everything else (`LLMGate`) uses the
published package normally.

## Non-goals

- Publishing this example to npm or the official MCP Registry, or adding it
  to `mcp/DIRECTORY_LISTINGS.md`.
- Nested-field transforms, keep-last-four masks, or streaming validation.
- A live-LLM agent in CI or in the required local test path.
- Any change to a customer org's data. The staging e2e script deploys the
  four demo contracts additively under the NightMoose test org only, and
  every egress call it makes is `dry_run=1`.

## Verification

Local, deterministic, no API key and no model: `npm test` (unit tests,
including sandbox rejection of shell-wrapped and HTTP/SSE downstream
entries, and the `passed: false` vs `passed: true` distinction above),
`contractgate validate --dir contracts`, `scripts/negative-tests.sh`
(`synth --invalid` plus hand-written must-reject cases), `npm run
demo:fail` (flaky scripted client, exit 1), `npm run demo:pass` (fixed
scripted client, exit 0). The live-gateway path
(`scripts/staging-e2e.sh`, `demo:fail:live` / `demo:pass:live`) is written
and defaults `GATE_DRY_RUN=1`, but running it against staging is a
separate, later step, not part of landing this example.
