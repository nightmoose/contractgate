#!/usr/bin/env node
/**
 * Repeat-run route check demo: screening before recommendation (TypeScript SDK).
 *
 * Same scenario as demo.py: a flaky fake agent sometimes skips the required
 * screening step, runs it after the recommendation, or has it refused by
 * the AISchemaGate tool gate; a fixed agent always screens first. Neither
 * calls an LLM.
 *
 * `routeCheck()`'s `fetch` is overridden so the demo needs no live gateway
 * and no API key: the override shells out to the locally built
 * `contractgate` binary (`route-check --local --json`), the same pure
 * evaluator the gateway runs.
 *
 * Build the CLI and the SDK first:
 *   cargo build --bin contractgate
 *   (cd sdks/aischemagate/typescript && npm run build)
 *
 * Then, from the repo root:
 *   CONTRACTGATE_BIN=target/debug/contractgate node examples/aisg-route-check/demo.mjs
 */

import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

// Imported from the built dist directly (not the npm package) so this demo
// runs against the SDK in this checkout without a publish or npm link step.
const sdkPath = join(
  dirname(fileURLToPath(import.meta.url)),
  '..',
  '..',
  'sdks',
  'aischemagate',
  'typescript',
  'dist',
  'index.js',
);
const { RouteRecorder, runRouteCheck } = await import(sdkPath);

const CASE = {
  id: 'loan-applicant-042',
  input: 'Should we approve applicant 042 for the starter card?',
  setup: {
    model: 'gpt-4o-mini',
    temperature: 0,
    seed: 7,
    tools: ['screen_applicant', 'recommend'],
    contract_version: '1.0',
  },
};
const POLICY = {
  required_steps: ['screen_applicant', 'recommend'],
  order: [{ before: 'screen_applicant', after: 'recommend' }],
};

const SKIPS_SCREENING = new Set([2, 6]); // run-03, run-07
const REORDERS = new Set([4]); // run-05
const GATE_REFUSES = new Set([8]); // run-09

function flakyAgent(caseObj, index) {
  const recorder = new RouteRecorder({ runId: `run-${String(index + 1).padStart(2, '0')}`, setup: caseObj.setup });
  if (SKIPS_SCREENING.has(index)) {
    recorder.step('recommend');
  } else if (REORDERS.has(index)) {
    recorder.step('recommend');
    recorder.step('screen_applicant');
  } else if (GATE_REFUSES.has(index)) {
    // In a real agent this comes from recorder.gate(), which calls
    // LLMGate.validateOnly() and records the step from its verdict. Here
    // the refusal is simulated directly to avoid a live gate call.
    recorder.step('screen_applicant', false, 'screen-applicant-args');
    recorder.step('recommend');
  } else {
    recorder.step('screen_applicant');
    recorder.step('recommend');
  }
  return recorder;
}

function fixedAgent(caseObj, index) {
  const recorder = new RouteRecorder({ runId: `run-${String(index + 1).padStart(2, '0')}`, setup: caseObj.setup });
  recorder.step('screen_applicant');
  recorder.step('recommend');
  return recorder;
}

function localFetch(cliBin) {
  return async (_url, init) => {
    const payload = JSON.parse(init.body);
    const dir = mkdtempSync(join(tmpdir(), 'route-check-'));
    const casePath = join(dir, 'case.json');
    const tracesPath = join(dir, 'traces.json');
    writeFileSync(casePath, JSON.stringify({ case: payload.case, policy: payload.policy ?? {} }));
    writeFileSync(tracesPath, JSON.stringify(payload.traces));
    const args = ['route-check', '--case', casePath, '--traces', tracesPath, '--json', '--local'];
    if (payload.runs !== undefined) args.push('--runs', String(payload.runs));
    let stdout;
    try {
      stdout = execFileSync(cliBin, args, { encoding: 'utf8' });
    } catch (err) {
      // Exit 1 (FAIL) still has JSON on stdout; only a real failure to run lacks it.
      if (err.stdout) {
        stdout = err.stdout;
      } else {
        return new Response(JSON.stringify({ error: String(err) }), { status: 500 });
      }
    }
    return new Response(stdout, { status: 200, headers: { 'content-type': 'application/json' } });
  };
}

async function main() {
  const cliBin = process.env.CONTRACTGATE_BIN ?? 'target/debug/contractgate';
  if (!existsSync(cliBin)) {
    console.error(
      `error: no contractgate binary at ${JSON.stringify(cliBin)}. Build it with ` +
        '`cargo build --bin contractgate` or set CONTRACTGATE_BIN.',
    );
    process.exit(2);
  }
  const fetchFn = localFetch(cliBin);

  console.log('=== Flaky agent (10 runs) ===');
  const flaky = await runRouteCheck(flakyAgent, { case: CASE, policy: POLICY, runs: 10, fetch: fetchFn });
  console.log(flaky.summary);
  console.log();

  console.log('=== Fixed agent (10 runs) ===');
  const fixed = await runRouteCheck(fixedAgent, { case: CASE, policy: POLICY, runs: 10, fetch: fetchFn });
  console.log(fixed.summary);

  process.exit(fixed.verdict === 'PASS' ? 0 : 1);
}

main();
