import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parseConfig, type ProxyConfig } from '../src/config.js';
import { FixtureGate, loadContract } from '../src/fixture-gate.js';
import type { EgressGate } from '../src/gate.js';
import { McpProxy, type DownstreamClient } from '../src/proxy.js';
import type { McpCallToolResult, McpToolDescriptor } from '../src/stdio-client.js';
import { RouteRecorder } from '../src/traces.js';

const here = dirname(fileURLToPath(import.meta.url));
const contractsDir = join(here, '..', 'contracts');

function gateFactory(contractId: string): EgressGate {
  return new FixtureGate(loadContract(join(contractsDir, `${contractId}.yaml`)));
}

function config(extra: Partial<ProxyConfig['tools']> = {}): ProxyConfig {
  return parseConfig({
    servers: [
      {
        name: 'mock-loan',
        command: 'node',
        args: ['dist/mock-loan-server.js'],
        tools: ['screen_applicant', 'recommend', 'ghost'],
      },
    ],
    tools: {
      screen_applicant: { argsContract: 'screen_applicant_args', resultContract: 'screen_applicant_result' },
      recommend: { argsContract: 'recommend_args', resultContract: 'recommend_result' },
      ghost: { argsContract: 'screen_applicant_args', resultContract: 'screen_applicant_result' },
      ...extra,
    },
  });
}

function jsonResult(data: unknown): McpCallToolResult {
  return { content: [{ type: 'text', text: JSON.stringify(data) }] };
}

class FakeDownstreamClient implements DownstreamClient {
  readonly calls: Array<{ name: string; args: Record<string, unknown> }> = [];
  constructor(
    private readonly advertised: string[],
    private readonly responses: Map<string, McpCallToolResult>,
  ) {}

  async initialize(): Promise<void> {}

  async listTools(): Promise<McpToolDescriptor[]> {
    return this.advertised.map((name) => ({ name }));
  }

  async callTool(name: string, args: Record<string, unknown>): Promise<McpCallToolResult> {
    this.calls.push({ name, args });
    const response = this.responses.get(name);
    if (!response) throw new Error(`FakeDownstreamClient: no fixture registered for '${name}'`);
    return response;
  }

  close(): void {}
}

const GOOD_SCREEN_RESULT = {
  applicant_id: 'app_042',
  band: 'medium',
  score: 72,
  email: 'ada@example.com',
  ssn: '123-45-6789',
  internal_notes: 'flagged for manual review',
};

async function buildProxy(opts: {
  advertised?: string[];
  responses?: Map<string, McpCallToolResult>;
  onSandboxDenial?: (d: { tool: string; reason: string }) => void;
}): Promise<{ proxy: McpProxy; client: FakeDownstreamClient }> {
  const advertised = opts.advertised ?? ['screen_applicant', 'recommend'];
  const responses = opts.responses ?? new Map([['screen_applicant', jsonResult(GOOD_SCREEN_RESULT)]]);
  const client = new FakeDownstreamClient(advertised, responses);
  const proxy = new McpProxy({
    config: config(),
    gateFactory,
    onSandboxDenial: opts.onSandboxDenial,
    log: () => {},
    clientFactory: () => client,
  });
  await proxy.start();
  return { proxy, client };
}

test('tools/list allowlist is the intersection of config and what downstream advertises', async () => {
  const { proxy } = await buildProxy({ advertised: ['screen_applicant', 'recommend'] });
  // 'ghost' is configured but the downstream server never advertises it.
  assert.deepEqual(proxy.listAllowedTools(), ['recommend', 'screen_applicant']);
  assert.deepEqual(proxy.listPolicyTools().sort(), ['ghost', 'recommend', 'screen_applicant']);
});

test('an unknown tool is rejected, logged, and never reaches the downstream client', async () => {
  const denials: Array<{ tool: string; reason: string }> = [];
  const { proxy, client } = await buildProxy({ onSandboxDenial: (d) => denials.push(d) });
  const recorder = new RouteRecorder();

  const result = await proxy.handleToolCall('delete_everything', {}, recorder);

  assert.equal(result.isError, true);
  assert.equal(client.calls.length, 0);
  assert.deepEqual(denials, [{ tool: 'delete_everything', reason: 'unknown tool' }]);
  // Not a policy tool, so it is not a route-check event at all.
  assert.deepEqual(recorder.trace().steps, []);
});

test('a policy tool that is configured but not currently routed is denied and recorded as passed: false', async () => {
  const denials: Array<{ tool: string; reason: string }> = [];
  // 'ghost' is a policy tool (in config.tools) but not advertised downstream.
  const { proxy, client } = await buildProxy({ advertised: ['screen_applicant', 'recommend'], onSandboxDenial: (d) => denials.push(d) });
  const recorder = new RouteRecorder();

  const result = await proxy.handleToolCall('ghost', {}, recorder);

  assert.equal(result.isError, true);
  assert.equal(client.calls.length, 0);
  assert.equal(denials.length, 1);
  assert.equal(denials[0]?.tool, 'ghost');
  assert.deepEqual(recorder.trace().steps, [{ tool: 'ghost', passed: false }]);
});

test('bad arguments are refused by the gate: downstream is never called and the step is passed: false', async () => {
  const { proxy, client } = await buildProxy({});
  const recorder = new RouteRecorder();

  const result = await proxy.handleToolCall('screen_applicant', { applicant_id: 'not-a-valid-id' }, recorder);

  assert.equal(result.isError, true);
  assert.equal(client.calls.length, 0);
  assert.deepEqual(recorder.trace().steps, [
    { tool: 'screen_applicant', passed: false, contract_id: 'screen_applicant_args' },
  ]);
});

test('good arguments but a bad result: downstream runs, the step stays passed: true, and the raw result never reaches the agent', async () => {
  const badResult = { ...GOOD_SCREEN_RESULT, score: 999 }; // out of range -> result gate refuses
  const { proxy, client } = await buildProxy({ responses: new Map([['screen_applicant', jsonResult(badResult)]]) });
  const recorder = new RouteRecorder();

  const result = await proxy.handleToolCall('screen_applicant', { applicant_id: 'app_042' }, recorder);

  assert.equal(client.calls.length, 1, 'the tool did run');
  assert.equal(result.isError, true);
  const text = result.content?.[0]?.text ?? '';
  assert.doesNotMatch(text, /123-45-6789/, 'the raw ssn must never reach the agent');
  assert.doesNotMatch(text, /999/, 'the raw out-of-range score must never reach the agent');
  assert.deepEqual(recorder.trace().steps, [
    { tool: 'screen_applicant', passed: true, contract_id: 'screen_applicant_args' },
  ]);
});

test('good path: the agent only sees the masked, dropped, and stripped payload', async () => {
  const { proxy } = await buildProxy({});
  const recorder = new RouteRecorder();

  const result = await proxy.handleToolCall('screen_applicant', { applicant_id: 'app_042' }, recorder);

  assert.equal(result.isError, undefined);
  const payload = JSON.parse(result.content?.[0]?.text ?? '{}') as Record<string, unknown>;
  assert.equal(payload['email'], 'xxx@xxxxxxx.xxx');
  assert.equal('ssn' in payload, false);
  assert.equal('internal_notes' in payload, false);
  assert.equal(payload['band'], 'medium');
  assert.deepEqual(recorder.trace().steps, [
    { tool: 'screen_applicant', passed: true, contract_id: 'screen_applicant_args' },
  ]);
});

test('written traces are valid route-check input', async () => {
  const { proxy } = await buildProxy({
    responses: new Map([
      ['screen_applicant', jsonResult(GOOD_SCREEN_RESULT)],
      ['recommend', jsonResult({ applicant_id: 'app_042', decision: 'approve', reason: 'ok' })],
    ]),
  });
  const recorder = new RouteRecorder({ runId: 'run-01' });

  await proxy.handleToolCall('screen_applicant', { applicant_id: 'app_042' }, recorder);
  await proxy.handleToolCall('recommend', { applicant_id: 'app_042', decision: 'approve' }, recorder);

  const trace = recorder.trace();
  assert.equal(trace.run_id, 'run-01');
  assert.equal(trace.steps.length, 2);
  for (const step of trace.steps) {
    assert.equal(typeof step.tool, 'string');
    assert.equal(typeof step.passed, 'boolean');
    assert.equal(typeof step.contract_id, 'string');
  }
});

test('tmcp rejects a tools/call for a name the proxy never registered', async () => {
  const { proxy } = await buildProxy({});
  const server = proxy.createServer();
  const response = (await server.receive({
    jsonrpc: '2.0',
    id: 1,
    method: 'tools/call',
    params: { name: 'totally-unregistered-tool', arguments: {} },
  })) as { result?: { isError?: boolean } };
  assert.equal(response.result?.isError, true);
});

test('tmcp rejects MCP methods this server does not support (prompts, resources)', async () => {
  const { proxy } = await buildProxy({});
  const server = proxy.createServer();

  const prompts = (await server.receive({ jsonrpc: '2.0', id: 1, method: 'prompts/get', params: { name: 'x' } })) as {
    error?: { code?: number };
  };
  assert.equal(typeof prompts.error?.code, 'number');

  const resources = (await server.receive({ jsonrpc: '2.0', id: 2, method: 'resources/list', params: {} })) as {
    error?: { code?: number };
  };
  assert.equal(typeof resources.error?.code, 'number');
});

test('tools/list through the real server only advertises the live intersection', async () => {
  const { proxy } = await buildProxy({ advertised: ['screen_applicant', 'recommend'] });
  const server = proxy.createServer();
  const response = (await server.receive({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })) as {
    result?: { tools?: Array<{ name: string }> };
  };
  const names = (response.result?.tools ?? []).map((t) => t.name).sort();
  assert.deepEqual(names, ['recommend', 'screen_applicant']);
});
