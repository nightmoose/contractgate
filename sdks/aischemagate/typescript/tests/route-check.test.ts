import { describe, it } from 'node:test';
import assert from 'node:assert/strict';

import { AuthError, Client } from '@nightmoose/contractgate-sdk';
import { LLMGate } from '@nightmoose/contractgate-sdk/llm';
import {
  RouteRecorder,
  routeCheck,
  runRouteCheck,
  type RouteCheckCase,
  type RouteCheckPolicy,
  type RouteCheckResponse,
  type RouteCheckTrace,
} from '../src/route-check.ts';

const CASE: RouteCheckCase = {
  id: 'loan-applicant-042',
  input: 'Should we approve?',
  setup: { model: 'gpt-4o-mini' },
};
const POLICY: RouteCheckPolicy = {
  required_steps: ['screen_applicant', 'recommend'],
  order: [{ before: 'screen_applicant', after: 'recommend' }],
};
const CONTRACT = '11111111-1111-4111-8111-111111111111';

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function passBody(): RouteCheckResponse {
  return {
    verdict: 'PASS',
    release_blocking: false,
    case_id: CASE.id,
    setup_fingerprint: 'abc123',
    runs: 1,
    passed_runs: 1,
    failed_runs: 0,
    steps: [{ step: 'screen_applicant', runs_present: 1, runs: 1, pass_rate: 1 }],
    ordering: [{ before: 'screen_applicant', after: 'recommend', runs_ok: 1, runs: 1, pass_rate: 1 }],
    run_results: [
      {
        index: 0,
        run_id: 'run-01',
        passed: true,
        route: ['screen_applicant', 'recommend'],
        blocked_by_gate: [],
        violations: [],
      },
    ],
    summary: 'Route check PASS: 1/1 runs followed the required route',
  };
}

function failBody(): RouteCheckResponse {
  const body = passBody();
  body.verdict = 'FAIL';
  body.release_blocking = true;
  body.passed_runs = 0;
  body.failed_runs = 1;
  body.summary = 'Route check FAIL (release-blocking): 0/1 runs followed the required route';
  body.run_results[0]!.passed = false;
  body.run_results[0]!.violations = [
    { kind: 'skipped_required_step', step: 'screen_applicant', message: "required step 'screen_applicant' did not run" },
  ];
  return body;
}

function fetchWith(handler: (req: Request) => Response | Promise<Response>): typeof fetch {
  return (async (input: RequestInfo | URL, init?: RequestInit) => handler(new Request(input, init))) as typeof fetch;
}

function egressOk(payload: Record<string, unknown>): unknown {
  return {
    total: 1,
    passed: 1,
    failed: 0,
    dry_run: false,
    disposition: 'block',
    resolved_version: '1.0.0',
    payload: [payload],
    outcomes: [{ index: 0, passed: true, violations: [], validation_us: 10, action: 'included' }],
  };
}

function egressFail(field: string, message: string, kind: string): unknown {
  return {
    total: 1,
    passed: 0,
    failed: 1,
    dry_run: false,
    disposition: 'block',
    resolved_version: '1.0.0',
    payload: [],
    outcomes: [{ index: 0, passed: false, violations: [{ field, message, kind }], validation_us: 10, action: 'blocked' }],
  };
}

describe('routeCheck', () => {
  it('posts case/policy/traces/runs and the api key header', async () => {
    let seen: { url: string; body: unknown; key: string | null } | undefined;
    const traces: RouteCheckTrace[] = [{ steps: [{ tool: 'screen_applicant' }, { tool: 'recommend' }] }];
    const result = await routeCheck({
      apiKey: 'k',
      baseUrl: 'https://gw.test',
      case: CASE,
      policy: POLICY,
      traces,
      runs: 1,
      fetch: fetchWith(async (req) => {
        seen = { url: req.url, body: await req.json(), key: req.headers.get('x-api-key') };
        return jsonResponse(200, passBody());
      }),
    });
    assert.equal(seen?.url, 'https://gw.test/route-check');
    assert.equal(seen?.key, 'k');
    assert.deepEqual(seen?.body, { case: CASE, policy: POLICY, traces, runs: 1 });
    assert.equal(result.verdict, 'PASS');
  });

  it('parses a FAIL response', async () => {
    const result = await routeCheck({
      apiKey: 'k',
      case: CASE,
      policy: POLICY,
      traces: [{ steps: [] }],
      fetch: fetchWith(() => jsonResponse(200, failBody())),
    });
    assert.equal(result.verdict, 'FAIL');
    assert.equal(result.release_blocking, true);
    assert.equal(result.run_results[0]?.violations[0]?.kind, 'skipped_required_step');
  });

  it('raises the existing error class on an HTTP error', async () => {
    await assert.rejects(
      routeCheck({
        apiKey: 'bad',
        case: CASE,
        policy: POLICY,
        traces: [{ steps: [] }],
        fetch: fetchWith(() => jsonResponse(401, { error: 'unauthorized' })),
      }),
      AuthError,
    );
  });

  it('defaults the base URL and omits runs when not given', async () => {
    let seenUrl: string | undefined;
    let seenBody: Record<string, unknown> | undefined;
    await routeCheck({
      apiKey: 'k',
      case: CASE,
      policy: POLICY,
      traces: [{ steps: [] }],
      fetch: fetchWith(async (req) => {
        seenUrl = req.url;
        seenBody = (await req.json()) as Record<string, unknown>;
        return jsonResponse(200, passBody());
      }),
    });
    assert.equal(seenUrl, 'https://api.datacontractgate.com/route-check');
    assert.equal('runs' in (seenBody ?? {}), false);
  });
});

describe('RouteRecorder', () => {
  it('step() and trace() build the wire trace', () => {
    const recorder = new RouteRecorder({ runId: 'run-07', setup: { model: 'gpt-4o-mini' } });
    recorder.step('screen_applicant');
    recorder.step('recommend', true, 'c-1');
    const trace = recorder.trace();
    assert.deepEqual(trace, {
      run_id: 'run-07',
      setup: { model: 'gpt-4o-mini' },
      steps: [
        { tool: 'screen_applicant', passed: true },
        { tool: 'recommend', passed: true, contract_id: 'c-1' },
      ],
    });
  });

  it('trace() overrides win over constructor defaults', () => {
    const recorder = new RouteRecorder({ runId: 'default-id' });
    recorder.step('recommend');
    const trace = recorder.trace({ runId: 'override-id', setup: { seed: 1 } });
    assert.equal(trace.run_id, 'override-id');
    assert.deepEqual(trace.setup, { seed: 1 });
  });

  it('gate() records a passing step and returns the gate result unchanged', async () => {
    const client = new Client({
      baseUrl: 'https://gw.test',
      apiKey: 'k',
      fetch: fetchWith(() => jsonResponse(200, egressOk({ applicant: 42 }))),
    });
    const gate = new LLMGate({ apiKey: 'k', contractId: CONTRACT, client });
    const recorder = new RouteRecorder();
    const result = await recorder.gate('screen_applicant', gate, { applicant: 42 });
    assert.equal(result.ok, true);
    assert.deepEqual(result.payload, { applicant: 42 });
    assert.deepEqual(recorder.steps, [{ tool: 'screen_applicant', passed: true }]);
  });

  it('gate() records a gate-refused step as not passed', async () => {
    const client = new Client({
      baseUrl: 'https://gw.test',
      apiKey: 'k',
      fetch: fetchWith(() => jsonResponse(422, egressFail('applicant', 'missing required field', 'missing_required_field'))),
    });
    const gate = new LLMGate({ apiKey: 'k', contractId: CONTRACT, client });
    const recorder = new RouteRecorder();
    const result = await recorder.gate('screen_applicant', gate, {});
    assert.equal(result.ok, false);
    assert.equal(recorder.steps[0]?.tool, 'screen_applicant');
    assert.equal(recorder.steps[0]?.passed, false);
  });
});

describe('runRouteCheck', () => {
  it('calls runOnce() runs times and sends that many traces', async () => {
    const calls: number[] = [];
    let seenBody: Record<string, unknown> | undefined;
    const result = await runRouteCheck(
      (_case, index) => {
        calls.push(index);
        return { run_id: `run-${index}`, steps: [{ tool: 'screen_applicant' }, { tool: 'recommend' }] };
      },
      {
        apiKey: 'k',
        case: CASE,
        policy: POLICY,
        runs: 3,
        fetch: fetchWith(async (req) => {
          seenBody = (await req.json()) as Record<string, unknown>;
          return jsonResponse(200, passBody());
        }),
      },
    );
    assert.deepEqual(calls, [0, 1, 2]);
    assert.equal((seenBody?.traces as unknown[]).length, 3);
    assert.equal(seenBody?.runs, 3);
    assert.equal(result.verdict, 'PASS');
  });

  it('accepts a RouteRecorder from runOnce', async () => {
    let seenBody: Record<string, unknown> | undefined;
    await runRouteCheck(
      (_case, index) => {
        const recorder = new RouteRecorder({ runId: `run-${index}` });
        recorder.step('screen_applicant');
        recorder.step('recommend');
        return recorder;
      },
      {
        apiKey: 'k',
        case: CASE,
        policy: POLICY,
        runs: 2,
        fetch: fetchWith(async (req) => {
          seenBody = (await req.json()) as Record<string, unknown>;
          return jsonResponse(200, passBody());
        }),
      },
    );
    assert.deepEqual(seenBody?.traces, [
      { run_id: 'run-0', steps: [{ tool: 'screen_applicant', passed: true }, { tool: 'recommend', passed: true }] },
      { run_id: 'run-1', steps: [{ tool: 'screen_applicant', passed: true }, { tool: 'recommend', passed: true }] },
    ]);
  });

  it('rejects an out-of-range runs count', async () => {
    await assert.rejects(
      runRouteCheck(() => ({ steps: [] }), { apiKey: 'k', case: CASE, policy: POLICY, runs: 0 }),
      RangeError,
    );
    await assert.rejects(
      runRouteCheck(() => ({ steps: [] }), { apiKey: 'k', case: CASE, policy: POLICY, runs: 101 }),
      RangeError,
    );
  });
});
