/**
 * Proxy config loader and sandbox checks.
 *
 * Config declares the only downstream processes the proxy may spawn (v1:
 * stdio child processes only) and the AISchemaGate contracts that gate each
 * routed tool's arguments and result. Parsing itself enforces the sandbox
 * rules from the example README: no shell wrapping, no HTTP/SSE transport.
 */

import { readFileSync } from 'node:fs';
import { parse as parseYaml } from 'yaml';

export class ConfigError extends Error {}

export interface DownstreamServerConfig {
  name: string;
  command: string;
  args: string[];
  cwd?: string;
  /** Env var names to forward from the proxy's own environment, plus literal overrides. */
  env?: Record<string, string>;
  /** Tool names this server is allowed to serve. Still intersected with what it advertises. */
  tools: string[];
}

export interface ToolContractConfig {
  /** AISchemaGate contract id or name gating this tool's arguments. */
  argsContract: string;
  /** AISchemaGate contract id or name gating this tool's result. */
  resultContract: string;
}

export interface ProxyConfig {
  servers: DownstreamServerConfig[];
  /** Policy tool set: every tool name the proxy is configured to route, keyed by name. */
  tools: Record<string, ToolContractConfig>;
  traces: { path: string };
}

const SHELL_EXECUTABLES = new Set([
  'sh',
  'bash',
  'zsh',
  'dash',
  'ksh',
  'cmd',
  'cmd.exe',
  'powershell',
  'powershell.exe',
  'pwsh',
  'pwsh.exe',
]);

const SHELL_FLAGS = new Set(['-c', '/c', '-command', '--command']);

function baseName(command: string): string {
  const parts = command.split(/[\\/]/);
  return (parts[parts.length - 1] ?? command).toLowerCase();
}

function assertNotShellWrapper(name: string, command: string, args: string[]): void {
  if (SHELL_EXECUTABLES.has(baseName(command))) {
    throw new ConfigError(
      `server '${name}': command '${command}' is a shell. List the real executable and its ` +
        "args instead of wrapping with 'sh -c ...'.",
    );
  }
  for (const arg of args) {
    if (SHELL_FLAGS.has(arg.toLowerCase())) {
      throw new ConfigError(
        `server '${name}': arg '${arg}' looks like a shell -c flag. Shell wrapping is rejected in v1.`,
      );
    }
  }
}

function assertStdioOnly(name: string, raw: Record<string, unknown>): void {
  const transport = raw['transport'];
  if (transport !== undefined && transport !== 'stdio') {
    throw new ConfigError(`server '${name}': transport '${String(transport)}' is not allowed. v1 is stdio only.`);
  }
  for (const key of ['url', 'baseUrl', 'base_url', 'endpoint', 'sse']) {
    if (raw[key] !== undefined) {
      throw new ConfigError(
        `server '${name}': '${key}' is an HTTP/SSE field. v1 does not support remote MCP transports or arbitrary downstream URLs.`,
      );
    }
  }
}

function asStringArray(value: unknown, where: string): string[] {
  if (!Array.isArray(value) || !value.every((v) => typeof v === 'string')) {
    throw new ConfigError(`${where} must be an array of strings`);
  }
  return value;
}

function parseServer(raw: unknown): DownstreamServerConfig {
  if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new ConfigError('each entry under servers: must be a mapping');
  }
  const obj = raw as Record<string, unknown>;
  const name = obj['name'];
  const command = obj['command'];
  if (typeof name !== 'string' || name.length === 0) {
    throw new ConfigError("every server needs a non-empty 'name'");
  }
  if (typeof command !== 'string' || command.length === 0) {
    throw new ConfigError(`server '${name}': 'command' must be a non-empty string (an executable, not a shell string)`);
  }
  const args = obj['args'] === undefined ? [] : asStringArray(obj['args'], `server '${name}': args`);
  assertStdioOnly(name, obj);
  assertNotShellWrapper(name, command, args);

  const cwd = obj['cwd'];
  if (cwd !== undefined && typeof cwd !== 'string') {
    throw new ConfigError(`server '${name}': cwd must be a string`);
  }

  let env: Record<string, string> | undefined;
  if (obj['env'] !== undefined) {
    if (obj['env'] === null || typeof obj['env'] !== 'object' || Array.isArray(obj['env'])) {
      throw new ConfigError(`server '${name}': env must be a mapping of string to string`);
    }
    env = {};
    for (const [k, v] of Object.entries(obj['env'] as Record<string, unknown>)) {
      if (typeof v !== 'string') throw new ConfigError(`server '${name}': env.${k} must be a string`);
      env[k] = v;
    }
  }

  const tools = asStringArray(obj['tools'], `server '${name}': tools`);
  if (tools.length === 0) {
    throw new ConfigError(`server '${name}': tools must list at least one tool name`);
  }

  return { name, command, args, cwd, env, tools };
}

function parseToolContracts(raw: unknown): Record<string, ToolContractConfig> {
  if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new ConfigError("'tools:' must be a mapping of tool name to contract ids");
  }
  const out: Record<string, ToolContractConfig> = {};
  for (const [toolName, value] of Object.entries(raw as Record<string, unknown>)) {
    if (value === null || typeof value !== 'object' || Array.isArray(value)) {
      throw new ConfigError(`tools.${toolName} must be a mapping with argsContract and resultContract`);
    }
    const v = value as Record<string, unknown>;
    const argsContract = v['argsContract'];
    const resultContract = v['resultContract'];
    if (typeof argsContract !== 'string' || argsContract.length === 0) {
      throw new ConfigError(`tools.${toolName}.argsContract must be a non-empty string`);
    }
    if (typeof resultContract !== 'string' || resultContract.length === 0) {
      throw new ConfigError(`tools.${toolName}.resultContract must be a non-empty string`);
    }
    out[toolName] = { argsContract, resultContract };
  }
  return out;
}

export function parseConfig(raw: unknown): ProxyConfig {
  if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new ConfigError('config file must be a YAML mapping');
  }
  const obj = raw as Record<string, unknown>;
  const serversRaw = obj['servers'];
  if (!Array.isArray(serversRaw) || serversRaw.length === 0) {
    throw new ConfigError("config must declare at least one entry under 'servers:'");
  }
  const servers = serversRaw.map((s) => parseServer(s));

  const tools = parseToolContracts(obj['tools'] ?? {});
  if (Object.keys(tools).length === 0) {
    throw new ConfigError("config must declare at least one entry under 'tools:'");
  }

  const tracesRaw = obj['traces'];
  const tracesPath =
    tracesRaw !== null && typeof tracesRaw === 'object' && !Array.isArray(tracesRaw)
      ? (tracesRaw as Record<string, unknown>)['path']
      : undefined;
  const traces = { path: typeof tracesPath === 'string' && tracesPath.length > 0 ? tracesPath : 'traces.json' };

  return { servers, tools, traces };
}

export function loadConfig(path: string): ProxyConfig {
  const text = readFileSync(path, 'utf8');
  return parseConfig(parseYaml(text));
}
