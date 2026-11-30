import type { ReactNode } from "react";
import Link from "next/link";

function H2({ id, children }: { id: string; children: ReactNode }) {
  return (
    <h2 id={id} className="text-xl font-semibold text-slate-100 mt-12 mb-3 scroll-mt-8">
      {children}
    </h2>
  );
}

export default function McpProxyDocsPage() {
  return (
    <div className="max-w-3xl min-w-0 py-10">
      <p className="text-sm text-slate-500 mb-3">
        <Link href="/docs" className="hover:text-green-400">
          Docs
        </Link>
        <span className="mx-2">/</span>
        <span className="text-slate-300">MCP proxy</span>
      </p>
      <h1 className="text-3xl font-bold text-slate-100 mb-3">MCP proxy: gate tool calls at the protocol layer</h1>
      <p className="text-slate-400 leading-relaxed mb-6">
        <a
          href="https://github.com/nightmoose/contractgate/blob/staging/docs/integrations/gate-agent-tools.md"
          className="text-green-400 hover:underline"
        >
          Gate an agent&apos;s tools
        </a>{" "}
        shows how to call the AISchemaGate egress gate from inside a tool&apos;s own code. That
        works, but a model that skips the call skips the check. This is the other way to wire the
        same gate in: a documented example of a local proxy that sits between the agent and other
        MCP tool servers, so there is nothing to skip.
      </p>

      <H2 id="what-you-will-see">What you will see</H2>
      <p className="text-slate-300 text-sm leading-relaxed mb-3">
        The example runs a loan-screening case through a real proxy and a real mock tool server. A
        scripted client (no LLM needed) calls <code className="text-slate-200">screen_applicant</code>{" "}
        then <code className="text-slate-200">recommend</code> across ten runs. Bad arguments (an
        undeclared field, a malformed id, a decision outside the allowed set) never reach the
        tool. A good call&apos;s result comes back with its email masked, its SSN dropped, and an
        internal field the contract never declared stripped out. The ten runs are written as a
        trace and checked with the same repeat-run{" "}
        <Link href="/docs/route-check" className="text-green-400 hover:underline">
          route check
        </Link>{" "}
        used elsewhere in this repo.
      </p>

      <H2 id="architecture">Architecture</H2>
      <pre className="bg-[#0d1117] border border-[#1f2937] rounded-lg p-4 overflow-x-auto text-sm text-slate-300 font-mono leading-relaxed mb-4">
{`AI agent or scripted client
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
              POST /route-check               (after the runs, optional submit)`}
      </pre>
      <p className="text-slate-400 text-sm leading-relaxed">
        The proxy is the only MCP server the host&apos;s config points at. It never hands the
        agent a direct handle to a downstream server.
      </p>

      <H2 id="recording">How a refusal is recorded</H2>
      <ul className="list-disc pl-5 text-slate-300 text-sm space-y-2 mb-4">
        <li>
          <strong>Arguments refused.</strong> The tool never ran. The step is{" "}
          <code className="text-slate-200">passed: false</code>. The downstream server is never
          called.
        </li>
        <li>
          <strong>Result refused.</strong> The tool already ran, so the step stays{" "}
          <code className="text-slate-200">passed: true</code> — the call happened. The agent gets
          a tool error naming the violations and never sees the raw result.
        </li>
        <li>
          <strong>Unknown or not-currently-routed tool name.</strong> Rejected locally, never
          forwarded, logged as a sandbox denial. If the name is one of the proxy&apos;s configured
          tools, it is also recorded <code className="text-slate-200">passed: false</code>, because
          the call did not run.
        </li>
      </ul>

      <H2 id="what-this-is-not">What this is not</H2>
      <ul className="list-disc pl-5 text-slate-300 text-sm space-y-2 mb-4">
        <li>
          <strong>Not a hosted or multi-tenant service.</strong> One local process, run by you. No
          new Fly app, no new gateway route, no migration.
        </li>
        <li>
          <strong>Not a kernel sandbox.</strong> Only the configured stdio child processes may be
          spawned, no shell wrapping, no HTTP/SSE transport in v1, and the proxy&apos;s own
          outbound network is limited to <code className="text-slate-200">CONTRACTGATE_BASE_URL</code>.
          What a downstream server does with its own process is outside this sandbox.
        </li>
        <li>
          <strong>Not an authorization system.</strong> It checks the values in a call and its
          result, not who is allowed to make the call.
        </li>
        <li>
          <strong>Not the official MCP server.</strong>{" "}
          <a
            href="https://github.com/nightmoose/contractgate/blob/staging/docs/mcp-reference.md"
            className="text-green-400 hover:underline"
          >
            @nightmoose/contractgate-mcp-server
          </a>{" "}
          is a set of DataContractGate / AISchemaGate API tools an agent may choose to call. This
          proxy sits in front of <em>other</em> MCP tool servers instead, so the model cannot
          choose to skip the check.
        </li>
      </ul>

      <p className="text-slate-400 text-sm leading-relaxed">
        Full integration guide, config reference, and sandbox rules:{" "}
        <a
          href="https://github.com/nightmoose/contractgate/blob/staging/docs/integrations/mcp-proxy.md"
          className="text-green-400 hover:underline"
        >
          docs/integrations/mcp-proxy.md
        </a>
        . Runnable example, including the mock tool server and the offline and live-gateway
        commands:{" "}
        <a
          href="https://github.com/nightmoose/contractgate/tree/staging/examples/aisg-mcp-proxy"
          className="text-green-400 hover:underline"
        >
          examples/aisg-mcp-proxy/
        </a>
        .
      </p>
    </div>
  );
}
