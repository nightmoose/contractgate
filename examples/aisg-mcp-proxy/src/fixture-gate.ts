/**
 * Offline fixture gate for the CI-safe demos and unit tests.
 *
 * Re-implements, for exactly the four contracts in `contracts/`, the subset
 * of the real gateway's egress engine (`src/egress.rs` / `src/transform.rs`)
 * that this example exercises: `required`, `type`, `pattern`, `enum`,
 * `min`/`max`, root `compliance_mode` (undeclared top-level field rejects
 * the whole call), root `egress_leakage_mode: strip` (undeclared top-level
 * field removed from the payload, no violation), and per-field `transform`
 * (`mask` with `format_preserving` style, and `drop`). See
 * `docs/pii-masking-reference.md` and `docs/integrations/gate-agent-tools.md`
 * for the real engine's documented behavior this mirrors.
 *
 * This file never calls the network. It exists so `npm run demo:fail` /
 * `demo:pass` and the unit tests can run with no API key and no gateway,
 * while still exercising real accept/refuse and mask/drop/strip behavior
 * instead of a hardcoded pass/fail per test case. The live path
 * (`src/index.ts`, `demo:fail:live` / `demo:pass:live`) uses `LiveGate`
 * instead, which calls the real `POST /egress/{contract_id}`.
 */

import { readFileSync } from 'node:fs';
import { parse as parseYaml } from 'yaml';
import type { EgressGate, GateResult, GateViolation } from './gate.js';

export interface ContractTransform {
  kind: 'mask' | 'hash' | 'drop' | 'redact';
  style?: 'opaque' | 'format_preserving';
}

export interface ContractEntity {
  name: string;
  type: string;
  required?: boolean;
  pattern?: string;
  enum?: string[];
  min?: number;
  max?: number;
  transform?: ContractTransform;
}

export interface ParsedContract {
  name: string;
  compliance_mode?: boolean;
  egress_leakage_mode?: 'off' | 'strip' | 'fail';
  entities: ContractEntity[];
}

export function loadContract(path: string): ParsedContract {
  const raw = parseYaml(readFileSync(path, 'utf8')) as Record<string, unknown>;
  const name = raw['name'];
  if (typeof name !== 'string') throw new Error(`${path}: missing name:`);
  const ontology = raw['ontology'] as Record<string, unknown> | undefined;
  const entitiesRaw = Array.isArray(ontology?.['entities']) ? (ontology!['entities'] as unknown[]) : [];
  const entities = entitiesRaw.map((e) => e as ContractEntity);
  return {
    name,
    compliance_mode: raw['compliance_mode'] === true,
    egress_leakage_mode: (raw['egress_leakage_mode'] as ParsedContract['egress_leakage_mode']) ?? 'off',
    entities,
  };
}

function typeMatches(type: string, value: unknown): boolean {
  switch (type) {
    case 'string':
      return typeof value === 'string';
    case 'integer':
      return typeof value === 'number' && Number.isInteger(value);
    case 'number':
      return typeof value === 'number';
    case 'boolean':
      return typeof value === 'boolean';
    default:
      return true;
  }
}

function maskFormatPreserving(value: string): string {
  let out = '';
  for (const ch of value) {
    if (/[0-9]/.test(ch)) out += '0';
    else if (/[a-z]/.test(ch)) out += 'x';
    else if (/[A-Z]/.test(ch)) out += 'X';
    else out += ch;
  }
  return out;
}

function applyTransform(value: unknown, transform: ContractTransform): unknown {
  if (transform.kind === 'drop') return undefined;
  if (typeof value !== 'string') return value;
  if (transform.kind === 'redact') return '<REDACTED>';
  if (transform.kind === 'hash') return `hmac-sha256:${Buffer.from(value).toString('hex')}`;
  if (transform.kind === 'mask') {
    return transform.style === 'format_preserving' ? maskFormatPreserving(value) : '****';
  }
  return value;
}

/**
 * Evaluate `payload` against `contract`, mirroring the real engine's
 * validate -> transform -> leakage-guard pipeline (see
 * `docs/pii-masking-reference.md#pipeline-order`).
 */
export function evaluateContract(contract: ParsedContract, payload: Record<string, unknown>): GateResult {
  const violations: GateViolation[] = [];
  const declared = new Map(contract.entities.map((e) => [e.name, e]));

  if (contract.compliance_mode) {
    for (const key of Object.keys(payload)) {
      if (!declared.has(key)) {
        violations.push({
          field: key,
          kind: 'undeclared_field',
          message: `Undeclared field '${key}' is not allowed (compliance_mode)`,
        });
      }
    }
  }

  for (const entity of contract.entities) {
    const present = Object.prototype.hasOwnProperty.call(payload, entity.name);
    const value = payload[entity.name];
    if (!present) {
      if (entity.required) {
        violations.push({
          field: entity.name,
          kind: 'missing_required_field',
          message: `Required field '${entity.name}' is missing`,
        });
      }
      continue;
    }
    if (!typeMatches(entity.type, value)) {
      violations.push({
        field: entity.name,
        kind: 'type_mismatch',
        message: `Field '${entity.name}' must be of type ${entity.type}`,
      });
      continue;
    }
    if (entity.pattern && typeof value === 'string' && !new RegExp(entity.pattern).test(value)) {
      violations.push({
        field: entity.name,
        kind: 'pattern_mismatch',
        message: `Field '${entity.name}' does not match pattern ${entity.pattern}`,
      });
    }
    if (entity.enum && typeof value === 'string' && !entity.enum.includes(value)) {
      violations.push({
        field: entity.name,
        kind: 'enum_violation',
        message: `Field '${entity.name}' must be one of ${entity.enum.join(', ')}`,
      });
    }
    if (typeof value === 'number') {
      if (entity.min !== undefined && value < entity.min) {
        violations.push({
          field: entity.name,
          kind: 'range_violation',
          message: `Field '${entity.name}' must be >= ${entity.min}`,
        });
      }
      if (entity.max !== undefined && value > entity.max) {
        violations.push({
          field: entity.name,
          kind: 'range_violation',
          message: `Field '${entity.name}' must be <= ${entity.max}`,
        });
      }
    }
  }

  const leakageMode = contract.egress_leakage_mode ?? 'off';
  if (leakageMode === 'fail') {
    for (const key of Object.keys(payload)) {
      if (!declared.has(key)) {
        violations.push({
          field: key,
          kind: 'leakage_violation',
          message: `Undeclared field '${key}' found in egress payload`,
        });
      }
    }
  }

  const ok = violations.length === 0;
  if (!ok) {
    return { ok, payload: {}, violations };
  }

  const out: Record<string, unknown> = {};
  for (const entity of contract.entities) {
    if (!Object.prototype.hasOwnProperty.call(payload, entity.name)) continue;
    const raw = payload[entity.name];
    const transformed = entity.transform ? applyTransform(raw, entity.transform) : raw;
    if (transformed !== undefined) out[entity.name] = transformed;
  }
  if (leakageMode === 'off') {
    for (const [key, value] of Object.entries(payload)) {
      if (!declared.has(key)) out[key] = value;
    }
  }
  // leakageMode 'strip' and 'fail' both drop undeclared fields from the
  // payload; 'fail' additionally raised a violation above.

  return { ok, payload: out, violations };
}

export class FixtureGate implements EgressGate {
  constructor(private readonly contract: ParsedContract) {}

  async validateOnly(payload: Record<string, unknown>): Promise<GateResult> {
    return evaluateContract(this.contract, payload);
  }
}
