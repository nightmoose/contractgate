# AISchemaGate MCP proxy demo

A local, sandboxed MCP server that sits between an AI agent (or, for the
tested path, a scripted MCP client that needs no model) and other MCP tool
servers. The proxy is the only MCP server the agent sees. It advertises only
an allowlisted set of tools, checks every tool-call argument against an
AISchemaGate contract before the call is forwarded, checks every tool
result against a second contract before the agent may read it, and forwards
only the gated payload (masked, dropped, and stripped fields included). A
call the argument gate refuses never reaches the downstream server.

This is a documented example in this repository, not a new hosted service.
It reuses the existing tool gate (`POST /egress/{contract_id}`, the
`LLMGate` SDK helper) and the existing repeat-run route check
(`POST /route-check`, `RouteRecorder`). See
[`docs/integrations/gate-agent-tools.md`](../../docs/integrations/gate-agent-tools.md)
and [`docs/integrations/route-check.md`](../../docs/integrations/route-check.md)
for those features on their own, and
[`docs/integrations/mcp-proxy.md`](../../docs/integrations/mcp-proxy.md) for
the integration guide this example backs.

## What this is not

- **Not a hosted or multi-tenant service.** One local Node process you run
  yourself. No new Fly app, no new gateway route, no database migration.
- **Not a kernel sandbox.** "Sandbox" here means: the proxy only spawns the
  stdio child processes listed in its own config, only forwards the
  allowlisted tools those processes advertise, and only talks to
  `CONTRACTGATE_BASE_URL` over the network itself. What a downstream server
  you point at this proxy does with its own process (network, filesystem)
  is outside this sandbox; plugging in an untrusted server binary is your
  risk, the same as running any other program.
- **Not an authorization system.** The gate checks the values in a tool
  call and its result, not who is allowed to call it. See "What
  DataContractGate is not" in `gate-agent-tools.md`.
- **Not the official MCP server.** `@nightmoose/contractgate-mcp-server`
  (`mcp/`) is a set of DataContractGate / AISchemaGate API tools an agent
  may choose to call, unchanged by this example. This proxy sits in front
  of *other* MCP tool servers instead, so the model cannot choose to skip
  the check.

## Sandbox rules (v1)

1. **Allowed servers.** The only child processes the proxy may spawn are
   those listed in `proxy.config.yaml` (`command` + `args` + `cwd`). No
   shell wrapping: `sh -c`, `bash -c`, and similar are rejected at parse
   time. No HTTP or SSE transport, and no arbitrary downstream URL — v1 is
   stdio only.
2. **Allowed tools.** `tools/list` returned to the agent is the
   intersection of the config allowlist and what the downstream server
   actually advertises. A `tools/call` for any other name is rejected
   locally, is not forwarded, and is logged as a sandbox denial. If the
   name is one of the configured policy tools, the denial is also recorded
   as a route-check step with `passed: false`, because the call never ran.
3. **Allowed outbound network from the proxy process.** Only
   `CONTRACTGATE_BASE_URL`. Downstream servers talk to the proxy over stdio
   pipes only; the proxy makes no other outbound HTTP or WebSocket calls.
4. **Tools only.** v1 handles `initialize`, `tools/list`, `tools/call`, and
   the required notifications. Other MCP methods (prompts, resources,
   sampling, elicitation) are rejected.
5. **No bypass.** The agent never receives a direct handle to a downstream
   server; point the host's MCP config only at this proxy.
6. **Secrets.** `CONTRACTGATE_API_KEY` stays in the environment. It is
   never logged, never placed in a trace, and never returned to the agent.

## File map

```
proxy.config.yaml         demo config: the one allowlisted downstream server
case.json                 route-check case + policy for the worked example
contracts/                four AISchemaGate contracts (args + result, x2 tools)
src/
  index.ts                stdio entry point for a real agent host (live gate)
  proxy.ts                the proxy itself: allowlist, gating, forwarding
  config.ts                config loader + sandbox checks
  stdio-client.ts          in-tree stdio JSON-RPC client for downstream servers
  gate.ts                  EgressGate interface + LiveGate (real POST /egress)
  fixture-gate.ts          offline FixtureGate for demos/tests (no network)
  traces.ts                RouteRecorder wiring + trace file output
  mock-loan-server.ts      in-tree mock downstream MCP server (deterministic)
  scripted-client.ts       no-LLM scripted client: flaky / fixed, N runs
  submit-route-check.ts    posts a traces file to a live POST /route-check
  deploy-contracts.ts      idempotent contract deploy (staging e2e only)
tests/                     unit tests (tsx --test), must-reject fixtures
scripts/
  negative-tests.sh         contractgate synth --invalid + must-reject recipe
  staging-e2e.sh            live-gateway walkthrough (not run by CI)
```

## Worked case

Tools `screen_applicant` and `recommend`, same policy as
[`examples/aisg-route-check`](../aisg-route-check): both required,
`screen_applicant` before `recommend`. The mock loan server's
`screen_applicant` result includes an email AISchemaGate masks, an SSN it
drops, and an `internal_notes` field the egress leakage guard strips
because the result contract never declared it.

## Run it offline (no API key, no network, no LLM)

```bash
# 0. Build the route-check CLI once, and the aischemagate SDK this example
#    reuses for RouteRecorder / routeCheck (not yet on the npm registry at
#    the version this example needs; see src/traces.ts).
cargo build --bin contractgate
(cd ../../sdks/aischemagate/typescript && npm install && npm run build)

# 1. Install and test this example
npm install
npm run typecheck
npm test
npm run build

# 2. Compile and negative-test the contracts (no server, no key)
../../target/debug/contractgate validate --dir contracts
./scripts/negative-tests.sh

# 3. Run the scripted client through the real proxy and the real mock
#    server. Gating runs against FixtureGate (src/fixture-gate.ts), which
#    enforces the same compliance_mode / egress_leakage_mode / transform
#    rules the contracts declare, with no network call.
npm run demo:fail    # flaky client: writes traces, route-check --local -> exit 1
npm run demo:pass    # fixed client: writes traces, route-check --local -> exit 0
```

If your `cargo build` output is not at `../../target/debug/contractgate`
(a custom `CARGO_TARGET_DIR`, for instance), set `CONTRACTGATE_BIN` to the
real path before `npm run demo:fail` / `demo:pass` and
`scripts/negative-tests.sh`.

## Run it against a live gateway (staging or prod)

```bash
export CONTRACTGATE_API_KEY=cg_live_...          # test-org key, never a customer org
export CONTRACTGATE_BASE_URL=https://contractgate-api-staging.fly.dev
export GATE_DRY_RUN=1                            # default; sense-checks without writing audit/quarantine rows

npx tsx src/deploy-contracts.ts                  # idempotent; additive only

npm run demo:fail:live   # real POST /egress (dry_run) + POST /route-check -> FAIL
npm run demo:pass:live   # same, PASS
```

`scripts/staging-e2e.sh` runs this whole sequence and asserts FAIL then
PASS. It is not run by CI and was not run against a live gateway as part of
building this example; see `PROGRESS.md` in the build log for what local
testing actually covered.

## Point a real agent host at the proxy

```json
{
  "mcpServers": {
    "aisg-mcp-proxy-demo": {
      "command": "npx",
      "args": ["tsx", "src/index.ts"],
      "cwd": "/absolute/path/to/examples/aisg-mcp-proxy",
      "env": {
        "CONTRACTGATE_API_KEY": "${CONTRACTGATE_API_KEY}",
        "GATE_DRY_RUN": "1"
      }
    }
  }
}
```

This was not tested with a signed-in host walkthrough as part of building
this example; the offline and staging-e2e paths above are what was
verified. `GATE_DRY_RUN=1` is the default so a first run never writes an
audit or quarantine row; unset it only once you want the decision recorded.

## License

This example depends on `tmcp`, `@tmcp/transport-stdio`, and
`@tmcp/adapter-zod` (all MIT, the same versions `mcp/` already pins), `zod`
(MIT), `yaml` (ISC), and `@nightmoose/aischemagate` (MIT). No
`@modelcontextprotocol/*` package anywhere in this example or its
lockfile. The in-tree stdio client for downstream servers
(`src/stdio-client.ts`) is hand-written for the same reason.
