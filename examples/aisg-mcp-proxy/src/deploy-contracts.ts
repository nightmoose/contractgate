#!/usr/bin/env node
/**
 * Idempotent deploy of the four demo contracts to a live gateway
 * (`POST /contracts/deploy`, see `docs/deploy-contract-reference.md`).
 * Additive only: never deletes or replaces a contract, and a 409 (this
 * exact name+version already deployed) is treated as success, not an
 * error, so re-running this script is safe. Test-org key only. Prints
 * contract ids and names; never prints the API key.
 *
 * This script is part of the staging e2e path (`scripts/staging-e2e.sh`).
 * It is not run by `npm test`, `demo:fail`, or `demo:pass`, and it is not
 * run automatically by this build: it needs `CONTRACTGATE_API_KEY` for a
 * real gateway.
 */

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');

const CONTRACT_FILES = [
  'screen_applicant_args.yaml',
  'screen_applicant_result.yaml',
  'recommend_args.yaml',
  'recommend_result.yaml',
];

interface DeployResponse {
  contract_id: string;
  name: string;
  version: string;
}

interface ContractListRow {
  id: string;
  name: string;
}

function contractNameFromYaml(yamlContent: string): string {
  const match = /^name:\s*(\S+)\s*$/m.exec(yamlContent);
  if (!match) throw new Error('contract YAML has no top-level name: field');
  return match[1]!.replace(/^["']|["']$/g, '');
}

async function findExisting(baseUrl: string, apiKey: string, name: string): Promise<string | null> {
  const res = await fetch(`${baseUrl}/contracts`, { headers: { 'x-api-key': apiKey } });
  if (!res.ok) throw new Error(`GET /contracts failed: HTTP ${res.status}`);
  const rows = (await res.json()) as ContractListRow[];
  return rows.find((r) => r.name === name)?.id ?? null;
}

async function deployOne(baseUrl: string, apiKey: string, filePath: string): Promise<void> {
  const yamlContent = readFileSync(filePath, 'utf8');
  const name = contractNameFromYaml(yamlContent);

  const res = await fetch(`${baseUrl}/contracts/deploy`, {
    method: 'POST',
    headers: { 'x-api-key': apiKey, 'content-type': 'application/json' },
    body: JSON.stringify({ name, yaml_content: yamlContent, source: 'aisg-mcp-proxy-example', deployed_by: 'aisg-mcp-proxy-example' }),
  });

  if (res.status === 201) {
    const body = (await res.json()) as DeployResponse;
    console.log(`deployed  ${body.name} (${body.contract_id}) version ${body.version}`);
    return;
  }
  if (res.status === 409) {
    const id = await findExisting(baseUrl, apiKey, name);
    console.log(`up to date  ${name}${id ? ` (${id})` : ''} (name+version already deployed)`);
    return;
  }
  const text = await res.text();
  throw new Error(`deploy of '${name}' failed: HTTP ${res.status} ${text}`);
}

async function main(): Promise<void> {
  const apiKey = process.env['CONTRACTGATE_API_KEY'];
  if (!apiKey) {
    console.error('error: CONTRACTGATE_API_KEY is not set. Use the NightMoose test-org key, never a customer org.');
    process.exit(2);
  }
  const baseUrl = process.env['CONTRACTGATE_BASE_URL'] ?? 'https://contractgate-api-staging.fly.dev';
  const contractsDir = join(root, 'contracts');

  for (const file of CONTRACT_FILES) {
    await deployOne(baseUrl, apiKey, join(contractsDir, file));
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
