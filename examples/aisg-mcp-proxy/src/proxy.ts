/**
 * The proxy: the only MCP server an agent host sees.
 *
 * `tools/list` is the intersection of the config allowlist and what each
 * downstream child process actually advertises. `tools/call` for any other
 * name is rejected locally (never forwarded) and logged as a sandbox
 * denial; if the name is one of the configured policy tools, the refusal is
 * also recorded as a route-check step with `passed: false`, because the
 * call never ran.
 *
 * For an allowlisted call: the argument gate runs first. A refusal there
 * means the tool never ran, so it is recorded as `passed: false` and the
 * downstream server is never called. A pass forwards only the gated
 * payload downstream, then the result gate runs on what came back. The
 * tool already ran by that point, so a result refusal still records
 * `passed: true` (see `docs/integrations/route-check.md`): the agent gets a
 * tool error naming the violations and never sees the raw result.
 *
 * tmcp (not this file) rejects any MCP method other than `initialize`,
 * `tools/list`, `tools/call`, and the required notifications, because this
 * server never registers a prompt, resource, or template handler.
 */

import { McpServer, type CallToolResult } from 'tmcp';
import { ZodJsonSchemaAdapter } from '@tmcp/adapter-zod';
import * as z from 'zod/v4';
import type { DownstreamServerConfig, ProxyConfig } from './config.js';
import { describeViolations, type EgressGate } from './gate.js';
import { StdioMcpClient, type McpCallToolResult, type McpToolDescriptor } from './stdio-client.js';
import { RouteRecorder } from './traces.js';

export type GateFactory = (contractId: string) => EgressGate;

export interface SandboxDenial {
  tool: string;
  reason: string;
}

/**
 * The narrow shape of `StdioMcpClient` the proxy actually needs. Tests
 * inject a fake implementing this instead of spawning a real child
 * process, so a bad-result scenario can be deterministic without a second
 * mock server fixture.
 */
export interface DownstreamClient {
  initialize(clientInfo: { name: string; version: string }): Promise<void>;
  listTools(): Promise<McpToolDescriptor[]>;
  callTool(name: string, args: Record<string, unknown>): Promise<McpCallToolResult>;
  close(): void;
}

export interface ProxyOptions {
  config: ProxyConfig;
  gateFactory: GateFactory;
  onSandboxDenial?: (denial: SandboxDenial) => void;
  /** Overrides console.error; tests use this instead of asserting on stderr. */
  log?: (line: string) => void;
  /** Defaults to spawning a real `StdioMcpClient` per configured server. */
  clientFactory?: (server: DownstreamServerConfig) => DownstreamClient;
}

interface ToolRoute {
  server: DownstreamServerConfig;
  argsContractId: string;
  resultContractId: string;
}

function textResult(text: string, isError = false): CallToolResult<undefined> {
  return { content: [{ type: 'text', text }], isError: isError || undefined };
}

function firstJsonFromContent(result: { content: Array<{ type: string; text?: string }> }): Record<string, unknown> {
  const block = result.content.find((c) => c.type === 'text' && typeof c.text === 'string');
  if (!block?.text) throw new Error('downstream tool result had no text content to parse');
  const parsed: unknown = JSON.parse(block.text);
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('downstream tool result text was not a JSON object');
  }
  return parsed as Record<string, unknown>;
}

export class McpProxy {
  readonly #config: ProxyConfig;
  readonly #gateFactory: GateFactory;
  readonly #onSandboxDenial?: (denial: SandboxDenial) => void;
  readonly #log: (line: string) => void;
  readonly #clientFactory: (server: DownstreamServerConfig) => DownstreamClient;
  readonly #clients = new Map<string, DownstreamClient>();
  readonly #routes = new Map<string, ToolRoute>();
  readonly recorder = new RouteRecorder();

  constructor(opts: ProxyOptions) {
    this.#config = opts.config;
    this.#gateFactory = opts.gateFactory;
    this.#onSandboxDenial = opts.onSandboxDenial;
    this.#log = opts.log ?? ((line) => console.error(line));
    this.#clientFactory =
      opts.clientFactory ??
      ((server) => new StdioMcpClient({ command: server.command, args: server.args, cwd: server.cwd, env: server.env }));
  }

  /** Spawns every configured downstream server and computes the live allowlist. */
  async start(): Promise<void> {
    for (const server of this.#config.servers) {
      const client = this.#clientFactory(server);
      await client.initialize({ name: 'aisg-mcp-proxy', version: '0.1.0' });
      const advertised = new Set((await client.listTools()).map((t) => t.name));
      this.#clients.set(server.name, client);

      for (const toolName of server.tools) {
        const contractCfg = this.#config.tools[toolName];
        if (!contractCfg) continue;
        if (!advertised.has(toolName)) {
          this.#log(`[aisg-mcp-proxy] '${toolName}' is configured for server '${server.name}' but that server does not advertise it; excluding from tools/list`);
          continue;
        }
        this.#routes.set(toolName, {
          server,
          argsContractId: contractCfg.argsContract,
          resultContractId: contractCfg.resultContract,
        });
      }
    }
  }

  async stop(): Promise<void> {
    for (const client of this.#clients.values()) client.close();
  }

  /** The live allowlist: config intersected with what downstream actually advertised. */
  listAllowedTools(): string[] {
    return [...this.#routes.keys()].sort();
  }

  /** Every tool name the proxy is configured to route, whether or not it is currently live. */
  listPolicyTools(): string[] {
    return Object.keys(this.#config.tools);
  }

  async handleToolCall(
    name: string,
    args: Record<string, unknown>,
    recorder: RouteRecorder = this.recorder,
  ): Promise<CallToolResult<undefined>> {
    const route = this.#routes.get(name);
    if (!route) {
      const isPolicyTool = Object.prototype.hasOwnProperty.call(this.#config.tools, name);
      const reason = isPolicyTool
        ? 'configured tool is not currently routed (downstream does not advertise it)'
        : 'unknown tool';
      this.#onSandboxDenial?.({ tool: name, reason });
      this.#log(`[aisg-mcp-proxy] sandbox denial: tools/call '${name}' rejected (${reason})`);
      if (isPolicyTool) {
        recorder.step(name, false);
      }
      return textResult(`tool '${name}' is not available through this proxy`, true);
    }

    const argsGate = this.#gateFactory(route.argsContractId);
    const argCheck = await argsGate.validateOnly(args);
    recorder.step(name, argCheck.ok, route.argsContractId);
    if (!argCheck.ok) {
      this.#log(`[aisg-mcp-proxy] argument gate refused '${name}': ${describeViolations(argCheck.violations)}`);
      return textResult(`call to '${name}' was refused by the argument gate: ${describeViolations(argCheck.violations)}`, true);
    }

    const client = this.#clients.get(route.server.name);
    if (!client) throw new Error(`internal: no client for server '${route.server.name}'`);
    const downstream = await client.callTool(name, argCheck.payload);
    if (downstream.isError) {
      const text = downstream.content.find((c) => c.type === 'text')?.text ?? 'downstream tool error';
      return textResult(text, true);
    }

    const rawResult = firstJsonFromContent(downstream);
    const resultGate = this.#gateFactory(route.resultContractId);
    const resultCheck = await resultGate.validateOnly(rawResult);
    if (!resultCheck.ok) {
      // The tool already ran, so the recorded route step above stays
      // `passed: true`. A result refusal is not a route-check event; log it
      // locally and never forward the raw result to the agent.
      this.#log(`[aisg-mcp-proxy] result gate refused '${name}': ${describeViolations(resultCheck.violations)}`);
      return textResult(`result of '${name}' was refused by the result gate: ${describeViolations(resultCheck.violations)}`, true);
    }

    return textResult(JSON.stringify(resultCheck.payload));
  }

  /** Builds the tmcp server. All configured policy tools are registered; `enabled` hides the ones not currently live from `tools/list`. */
  createServer(): McpServer {
    const server = new McpServer(
      { name: 'aisg-mcp-proxy', version: '0.1.0' },
      {
        adapter: new ZodJsonSchemaAdapter(),
        capabilities: { tools: { listChanged: true } },
      },
    );

    for (const name of this.listPolicyTools()) {
      server.tool(
        {
          name,
          title: name,
          description:
            `Gated passthrough to the downstream '${name}' tool. Arguments and the result are each ` +
            'checked against an AISchemaGate contract before they cross this proxy.',
          schema: z.record(z.string(), z.unknown()),
          enabled: () => this.#routes.has(name),
          annotations: { readOnlyHint: false, destructiveHint: false, openWorldHint: false },
        },
        async (input) => this.handleToolCall(name, input as Record<string, unknown>),
      );
    }

    return server;
  }
}
