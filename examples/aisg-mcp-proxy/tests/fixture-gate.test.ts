import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { FixtureGate, loadContract } from '../src/fixture-gate.js';

const here = dirname(fileURLToPath(import.meta.url));
const contractsDir = join(here, '..', 'contracts');

function gate(name: string): FixtureGate {
  return new FixtureGate(loadContract(join(contractsDir, `${name}.yaml`)));
}

test('accepts well-formed screen_applicant arguments', async () => {
  const result = await gate('screen_applicant_args').validateOnly({ applicant_id: 'app_042' });
  assert.equal(result.ok, true);
  assert.deepEqual(result.payload, { applicant_id: 'app_042' });
});

test('compliance_mode rejects an undeclared argument', async () => {
  const result = await gate('screen_applicant_args').validateOnly({ applicant_id: 'app_042', debug: true });
  assert.equal(result.ok, false);
  assert.deepEqual(result.payload, {});
  assert.ok(result.violations.some((v) => v.field === 'debug' && v.kind === 'undeclared_field'));
});

test('pattern rejects a malformed applicant id', async () => {
  const result = await gate('screen_applicant_args').validateOnly({ applicant_id: 'DROP TABLE' });
  assert.equal(result.ok, false);
  assert.ok(result.violations.some((v) => v.field === 'applicant_id' && v.kind === 'pattern_mismatch'));
});

test('missing required field is rejected', async () => {
  const result = await gate('screen_applicant_args').validateOnly({});
  assert.equal(result.ok, false);
  assert.ok(result.violations.some((v) => v.field === 'applicant_id' && v.kind === 'missing_required_field'));
});

test('enum rejects a decision outside the allowed set (the delete_* case)', async () => {
  const result = await gate('recommend_args').validateOnly({ applicant_id: 'app_042', decision: 'delete_applicant' });
  assert.equal(result.ok, false);
  assert.ok(result.violations.some((v) => v.field === 'decision' && v.kind === 'enum_violation'));
});

test('masks email, drops ssn, and strips an undeclared field from a result', async () => {
  const result = await gate('screen_applicant_result').validateOnly({
    applicant_id: 'app_042',
    band: 'medium',
    score: 72,
    email: 'ada@example.com',
    ssn: '123-45-6789',
    internal_notes: 'flagged for manual review',
  });
  assert.equal(result.ok, true);
  assert.equal(result.payload['email'], 'xxx@xxxxxxx.xxx');
  assert.equal(result.payload['email']?.toString().length, 'ada@example.com'.length);
  assert.equal('ssn' in result.payload, false);
  assert.equal('internal_notes' in result.payload, false);
  assert.equal(result.payload['applicant_id'], 'app_042');
  assert.equal(result.payload['score'], 72);
});

test('an out-of-range score is rejected before transforms run', async () => {
  const result = await gate('screen_applicant_result').validateOnly({
    applicant_id: 'app_042',
    band: 'medium',
    score: 150,
    email: 'ada@example.com',
  });
  assert.equal(result.ok, false);
  assert.deepEqual(result.payload, {});
  assert.ok(result.violations.some((v) => v.field === 'score' && v.kind === 'range_violation'));
});

test('an undeclared band value is rejected', async () => {
  const result = await gate('screen_applicant_result').validateOnly({
    applicant_id: 'app_042',
    band: 'astronomical',
    score: 50,
    email: 'ada@example.com',
  });
  assert.equal(result.ok, false);
  assert.ok(result.violations.some((v) => v.field === 'band' && v.kind === 'enum_violation'));
});

test('recommend_result strips an undeclared field and keeps declared ones', async () => {
  const result = await gate('recommend_result').validateOnly({
    applicant_id: 'app_042',
    decision: 'approve',
    reason: 'score within policy band',
    internal_trace_id: 'trc_9001',
  });
  assert.equal(result.ok, true);
  assert.equal('internal_trace_id' in result.payload, false);
  assert.equal(result.payload['decision'], 'approve');
});
