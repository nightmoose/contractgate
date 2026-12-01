/**
 * Minimal stdio JSON-RPC MCP client for downstream tool servers.
 *
 * Hand-rolled on purpose: the plan for this example forbids any
 * `@modelcontextprotocol/*` dependency, including here. This speaks the same
 * newline-delimited JSON-RPC 2.0 framing tmcp's `StdioTransport` uses on the
 * server side (see `mcp/test/stdio-smoke.test.ts` for the same protocol from
 * the test side). It only ever talks to a child process spawned from config
 * (`command` + `args` + `cwd`), never a URL, and only ever speaks
 * `initialize`, `notifications/initialized`, `tools/list`, and `tools/call`.
 */

import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';

export interface JsonRpcError {
  code?: number;
  message?: string;
  data?: unknown;
}

export interface JsonRpcResponse {
  id?: number;
  result?: unknown;
  error?: JsonRpcError;
}

export interface McpToolDescriptor {
  name: string;
  description?: string;
  inputSchema?: Record<string, unknown>;
}

export interface McpCallToolResult {
  content: Array<{ type: string; text?: string }>;
  isError?: boolean;
}

export class McpClientError extends Error {}

export interface StdioMcpClientOptions {
  command: string;
  args: string[];
  cwd?: string;
  env?: Record<string, string>;
  timeoutMs?: number;
}

const DEFAULT_TIMEOUT_MS = 8000;

export class StdioMcpClient {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, { resolve: (v: JsonRpcResponse) => void; reject: (e: Error) => void }>();
  readonly #timeoutMs: number;
  readonly #stderr: string[] = [];
  #buf = '';
  #nextId = 1;
  #closed = false;

  constructor(opts: StdioMcpClientOptions) {
    this.#timeoutMs = opts.timeoutMs ?? DEFAULT_TIMEOUT_MS;
    this.#child = spawn(opts.command, opts.args, {
      cwd: opts.cwd,
      env: opts.env ? { ...process.env, ...opts.env } : process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    this.#child.stdout.setEncoding('utf8');
    this.#child.stdout.on('data', (chunk: string) => this.#onData(chunk));
    this.#child.stderr.setEncoding('utf8');
    this.#child.stderr.on('data', (chunk: string) => this.#stderr.push(chunk));
    this.#child.on('exit', () => {
      this.#closed = true;
      for (const [, waiter] of this.#pending) {
        waiter.reject(new McpClientError(`downstream process exited\n${this.#stderr.join('')}`));
      }
      this.#pending.clear();
    });
  }

  #onData(chunk: string): void {
    this.#buf += chunk;
    let nl = this.#buf.indexOf('\n');
    while (nl >= 0) {
      const line = this.#buf.slice(0, nl).trim();
      this.#buf = this.#buf.slice(nl + 1);
      if (line) this.#handleLine(line);
      nl = this.#buf.indexOf('\n');
    }
  }

  #handleLine(line: string): void {
    let msg: JsonRpcResponse;
    try {
      msg = JSON.parse(line) as JsonRpcResponse;
    } catch {
      return;
    }
    if (msg.id === undefined) return;
    const waiter = this.#pending.get(msg.id);
    if (!waiter) return;
    this.#pending.delete(msg.id);
    waiter.resolve(msg);
  }

  request(method: string, params: Record<string, unknown> = {}): Promise<JsonRpcResponse> {
    if (this.#closed) {
      return Promise.reject(new McpClientError(`downstream process is not running (${method})`));
    }
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#pending.delete(id);
        reject(new McpClientError(`timed out waiting for ${method} (#${id})\n${this.#stderr.join('')}`));
      }, this.#timeoutMs);
      this.#pending.set(id, {
        resolve: (v) => {
          clearTimeout(timer);
          resolve(v);
        },
        reject: (e) => {
          clearTimeout(timer);
          reject(e);
        },
      });
      this.#child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }

  notify(method: string, params?: Record<string, unknown>): void {
    if (this.#closed) return;
    this.#child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method, params })}\n`);
  }

  async initialize(clientInfo: { name: string; version: string }): Promise<void> {
    const res = await this.request('initialize', {
      protocolVersion: '2025-06-18',
      capabilities: {},
      clientInfo,
    });
    if (res.error) throw new McpClientError(`initialize failed: ${res.error.message ?? 'unknown error'}`);
    this.notify('notifications/initialized');
  }

  async listTools(): Promise<McpToolDescriptor[]> {
    const res = await this.request('tools/list', {});
    if (res.error) throw new McpClientError(`tools/list failed: ${res.error.message ?? 'unknown error'}`);
    const result = res.result as { tools?: McpToolDescriptor[] } | undefined;
    return result?.tools ?? [];
  }

  async callTool(name: string, args: Record<string, unknown>): Promise<McpCallToolResult> {
    const res = await this.request('tools/call', { name, arguments: args });
    if (res.error) throw new McpClientError(`tools/call '${name}' failed: ${res.error.message ?? 'unknown error'}`);
    return res.result as McpCallToolResult;
  }

  close(): void {
    this.#closed = true;
    this.#child.kill();
  }
}
