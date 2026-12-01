#!/usr/bin/env node
/**
 * Stdio entry point for a real agent host: load config, start the proxy
 * against the real gateway, and listen. Point an MCP host's config at this
 * command (see README.md for an `mcp.json` snippet); the proxy is the only
 * MCP server the host sees.
 *
 * `GATE_DRY_RUN` defaults to `1` (true): egress calls check without writing
 * an audit or quarantine row. Unset it (or set it to `0`) only once you
 * want the decision recorded.
 */

import { StdioTransport } from '@tmcp/transport-stdio';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { loadConfig } from './config.js';
import { LiveGate } from './gate.js';
import { McpProxy } from './proxy.js';

const DEFAULT_BASE_URL = 'https://api.datacontractgate.com';

function isDryRun(env: NodeJS.ProcessEnv): boolean {
  const raw = env['GATE_DRY_RUN'];
  return raw === undefined || raw === '1' || raw.toLowerCase() === 'true';
}

async function main(): Promise<void> {
  const here = dirname(fileURLToPath(import.meta.url));
  const configPath = process.env['AISG_PROXY_CONFIG'] ?? join(here, '..', 'proxy.config.yaml');
  const config = loadConfig(configPath);

  const apiKey = process.env['CONTRACTGATE_API_KEY'];
  if (!apiKey) {
    console.error('error: CONTRACTGATE_API_KEY is not set. Export it before starting the proxy.');
    process.exit(2);
  }
  const baseUrl = process.env['CONTRACTGATE_BASE_URL'] ?? DEFAULT_BASE_URL;
  const dryRun = isDryRun(process.env);

  const proxy = new McpProxy({
    config,
    gateFactory: (contractId) => new LiveGate({ apiKey, contractId, baseUrl, dryRun }),
  });
  await proxy.start();

  const transport = new StdioTransport(proxy.createServer());
  transport.listen();
  console.error(`aisg-mcp-proxy running on stdio (dry_run=${dryRun}, base_url=${baseUrl})`);
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
