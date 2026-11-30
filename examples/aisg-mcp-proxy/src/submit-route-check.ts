#!/usr/bin/env node
/**
 * Submit a written traces file to the live gateway's `POST /route-check`
 * (RFC and schema: `docs/integrations/route-check.md`). This is the `:live`
 * counterpart to `contractgate route-check --local`: same evaluator, called
 * over the network instead of shelling out to the CLI binary. Needs
 * `CONTRACTGATE_API_KEY`; never logs it.
 */

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  EXIT_ERROR,
  EXIT_FAIL,
  EXIT_PASS,
  routeCheck,
  type RouteCheckCase,
  type RouteCheckPolicy,
  type RouteCheckTrace,
} from './traces.js';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');

interface CaseFile {
  case: RouteCheckCase;
  policy: RouteCheckPolicy;
}

function parseCliArgs(argv: string[]): { tracesPath: string } {
  let tracesPath = 'traces.json';
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--traces') tracesPath = argv[++i] ?? tracesPath;
  }
  return { tracesPath };
}

async function main(): Promise<void> {
  const { tracesPath } = parseCliArgs(process.argv.slice(2));
  const apiKey = process.env['CONTRACTGATE_API_KEY'];
  if (!apiKey) {
    console.error('error: CONTRACTGATE_API_KEY is not set.');
    process.exit(EXIT_ERROR);
  }
  const baseUrl = process.env['CONTRACTGATE_BASE_URL'] ?? 'https://api.datacontractgate.com';

  const caseFile = JSON.parse(readFileSync(join(root, 'case.json'), 'utf8')) as CaseFile;
  const traces = JSON.parse(readFileSync(join(root, tracesPath), 'utf8')) as RouteCheckTrace[];

  const result = await routeCheck({
    apiKey,
    baseUrl,
    case: caseFile.case,
    policy: caseFile.policy,
    traces,
    runs: traces.length,
  });
  console.log(result.summary);
  process.exit(result.verdict === 'PASS' ? EXIT_PASS : EXIT_FAIL);
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(EXIT_ERROR);
});
