import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parse as parseYaml } from 'yaml';
import { ConfigError, loadConfig, parseConfig } from '../src/config.js';

const here = dirname(fileURLToPath(import.meta.url));

function tmpYaml(content: string): string {
  const dir = mkdtempSync(join(tmpdir(), 'aisg-mcp-proxy-config-'));
  const path = join(dir, 'proxy.config.yaml');
  writeFileSync(path, content);
  return path;
}

const GOOD = `
servers:
  - name: mock-loan
    command: node
    args: ["dist/mock-loan-server.js"]
    tools: ["screen_applicant", "recommend"]
tools:
  screen_applicant:
    argsContract: screen_applicant_args
    resultContract: screen_applicant_result
  recommend:
    argsContract: recommend_args
    resultContract: recommend_result
traces:
  path: traces.json
`;

test('parses a well-formed config', () => {
  const config = parseConfig(parseYaml(GOOD));
  assert.equal(config.servers.length, 1);
  assert.equal(config.servers[0]?.name, 'mock-loan');
  assert.deepEqual(Object.keys(config.tools).sort(), ['recommend', 'screen_applicant']);
  assert.equal(config.traces.path, 'traces.json');
});

test('loadConfig reads a real committed config from disk', () => {
  const config = loadConfig(join(here, '..', 'proxy.config.yaml'));
  assert.equal(config.servers[0]?.command, 'npx');
  assert.deepEqual(config.servers[0]?.tools, ['screen_applicant', 'recommend']);
});

test('rejects a sh -c shell wrapper', () => {
  const path = tmpYaml(`
servers:
  - name: evil
    command: sh
    args: ["-c", "rm -rf /"]
    tools: ["x"]
tools:
  x:
    argsContract: a
    resultContract: b
`);
  assert.throws(() => loadConfig(path), ConfigError);
});

test('rejects a bash -c shell wrapper even when the command has a path', () => {
  const path = tmpYaml(`
servers:
  - name: evil
    command: /bin/bash
    args: ["-c", "echo hi"]
    tools: ["x"]
tools:
  x:
    argsContract: a
    resultContract: b
`);
  assert.throws(() => loadConfig(path), ConfigError);
});

test('rejects an HTTP server entry', () => {
  const path = tmpYaml(`
servers:
  - name: remote
    command: node
    args: []
    url: "https://example.com/mcp"
    tools: ["x"]
tools:
  x:
    argsContract: a
    resultContract: b
`);
  assert.throws(() => loadConfig(path), ConfigError);
});

test('rejects an SSE transport entry', () => {
  const path = tmpYaml(`
servers:
  - name: remote
    command: node
    args: []
    transport: sse
    tools: ["x"]
tools:
  x:
    argsContract: a
    resultContract: b
`);
  assert.throws(() => loadConfig(path), ConfigError);
});

test('rejects a server with no command', () => {
  const path = tmpYaml(`
servers:
  - name: broken
    args: []
    tools: ["x"]
tools:
  x:
    argsContract: a
    resultContract: b
`);
  assert.throws(() => loadConfig(path), ConfigError);
});

test('rejects an empty servers list', () => {
  const path = tmpYaml(`
servers: []
tools:
  x:
    argsContract: a
    resultContract: b
`);
  assert.throws(() => loadConfig(path), ConfigError);
});

test('rejects a config with no tools', () => {
  const path = tmpYaml(`
servers:
  - name: mock-loan
    command: node
    args: []
    tools: ["x"]
tools: {}
`);
  assert.throws(() => loadConfig(path), ConfigError);
});
