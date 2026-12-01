#!/usr/bin/env node
/**
 * Scripted MCP client: no LLM, no host. Drives the real `McpProxy` (and the
 * real mock loan server it spawns as its one downstream process) through
 * ten runs of the loan-screening case, recording a `RouteCheckTrace` per
 * run, then writes them to a file for `contractgate route-check --local`
 * (`npm run demo:fail` / `demo:pass`) or `submit-route-check.ts` (`:live`).
 *
 * `--mode flaky` reproduces the same skip / reorder / gate-refusal pattern
 * as `examples/aisg-route-check/traces-fail.json`: 2 runs skip
 * `screen_applicant` entirely, 1 calls `recommend` first, 1 has
 * `screen_applicant`'s arguments actually refused by the gate (a malformed
 * `applicant_id`, so the downstream tool never runs), and 6 are clean.
 * `--mode fixed` always screens first.
 *
 * `--live` uses the real gateway via `LiveGate` (`CONTRACTGATE_API_KEY`,
 * `CONTRACTGATE_BASE_URL`, `GATE_DRY_RUN`, same defaults as `src/index.ts`).
 * Without it, gating runs against `FixtureGate` so the demo needs no
 * network and no API key; see `src/fixture-gate.ts` for what it enforces.
 */

import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadConfig } from './config.js';
import { FixtureGate, loadContract } from './fixture-gate.js';
import type { EgressGate } from './gate.js';
import { LiveGate } from './gate.js';
import { McpProxy } from './proxy.js';
import { RouteRecorder, writeTraces, type RouteCheckTrace } from './traces.js';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');

const SKIPS_SCREENING = new Set([2, 6]); // run-03, run-07
const REORDERS = new Set([4]); // run-05
const GATE_REFUSES = new Set([8]); // run-09

interface CliOptions {
  mode: 'flaky' | 'fixed';
  out: string;
  live: boolean;
  runs: number;
}

function parseCliArgs(argv: string[]): CliOptions {
  let mode: string = 'flaky';
  let out = 'traces.json';
  let live = false;
  let runs = 10;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--mode') mode = argv[++i] ?? mode;
    else if (arg === '--out') out = argv[++i] ?? out;
    else if (arg === '--live') live = true;
    else if (arg === '--runs') runs = Number(argv[++i] ?? runs);
    else throw new Error(`unknown argument '${arg}'`);
  }
  if (mode !== 'flaky' && mode !== 'fixed') {
    throw new Error(`--mode must be 'flaky' or 'fixed', got '${mode}'`);
  }
  if (!Number.isInteger(runs) || runs < 1) {
    throw new Error(`--runs must be a positive integer, got '${runs}'`);
  }
  return { mode, out, live, runs };
}

function requireEnv(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is not set. Export it, or drop --live to run offline.`);
  return value;
}

function makeGateFactory(live: boolean): (contractId: string) => EgressGate {
  if (!live) {
    const contractsDir = join(root, 'contracts');
    return (contractId) => new FixtureGate(loadContract(join(contractsDir, `${contractId}.yaml`)));
  }
  const apiKey = requireEnv('CONTRACTGATE_API_KEY');
  const baseUrl = process.env['CONTRACTGATE_BASE_URL'] ?? 'https://api.datacontractgate.com';
  const dryRun = process.env['GATE_DRY_RUN'] !== '0';
  return (contractId) => new LiveGate({ apiKey, contractId, baseUrl, dryRun });
}

async function runOnce(proxy: McpProxy, recorder: RouteRecorder, mode: 'flaky' | 'fixed', index: number): Promise<void> {
  const applicantId = 'app_042';
  const screen = () => proxy.handleToolCall('screen_applicant', { applicant_id: applicantId }, recorder);
  const recommend = () => proxy.handleToolCall('recommend', { applicant_id: applicantId, decision: 'approve' }, recorder);

  if (mode === 'fixed') {
    await screen();
    await recommend();
    return;
  }

  if (SKIPS_SCREENING.has(index)) {
    await recommend();
  } else if (REORDERS.has(index)) {
    await recommend();
    await screen();
  } else if (GATE_REFUSES.has(index)) {
    // Malformed applicant_id: the argument gate refuses this call for real,
    // so the downstream tool never runs and the step is recorded `passed: false`.
    await proxy.handleToolCall('screen_applicant', { applicant_id: 'not-a-valid-id' }, recorder);
    await recommend();
  } else {
    await screen();
    await recommend();
  }
}

async function main(): Promise<void> {
  const opts = parseCliArgs(process.argv.slice(2));
  const config = loadConfig(join(root, 'proxy.config.yaml'));
  const proxy = new McpProxy({ config, gateFactory: makeGateFactory(opts.live) });
  await proxy.start();

  try {
    const traces: RouteCheckTrace[] = [];
    for (let index = 0; index < opts.runs; index++) {
      const recorder = new RouteRecorder({ runId: `run-${String(index + 1).padStart(2, '0')}` });
      await runOnce(proxy, recorder, opts.mode, index);
      traces.push(recorder.trace());
    }
    const outPath = join(root, opts.out);
    writeTraces(outPath, traces);
    console.log(`wrote ${traces.length} traces (mode=${opts.mode}, live=${opts.live}) to ${opts.out}`);
  } finally {
    await proxy.stop();
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
