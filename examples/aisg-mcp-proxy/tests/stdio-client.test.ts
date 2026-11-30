import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { StdioMcpClient } from '../src/stdio-client.js';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');

test('talks initialize, tools/list, and tools/call to the real mock loan server over stdio', async () => {
  const client = new StdioMcpClient({ command: 'npx', args: ['tsx', 'src/mock-loan-server.ts'], cwd: root });
  try {
    await client.initialize({ name: 'test-client', version: '0.0.0' });
    const tools = await client.listTools();
    assert.deepEqual(
      tools.map((t) => t.name).sort(),
      ['recommend', 'screen_applicant'],
    );

    const result = await client.callTool('screen_applicant', { applicant_id: 'app_042' });
    assert.equal(result.isError, undefined);
    const text = result.content[0]?.text ?? '';
    assert.match(text, /app_042/);
    assert.match(text, /123-45-6789/); // the mock server returns the raw ssn; the proxy's gate is what redacts it
  } finally {
    client.close();
  }
});
