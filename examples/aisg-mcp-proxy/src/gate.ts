/**
 * Egress gate abstraction used by the proxy for both the argument check and
 * the result check.
 *
 * `LiveGate` wraps the real `LLMGate` from `@nightmoose/aischemagate`
 * (`POST /egress/{contract_id}`, same engine as DataContractGate ingest).
 * This is what `src/index.ts` wires for a real agent session.
 *
 * The CI-safe local demos (`npm run demo:fail` / `demo:pass`) and the unit
 * tests cannot call a live gateway, so they inject `FixtureGate`
 * (`fixture-gate.ts`) instead. Both implement the same narrow
 * `EgressGate` interface, so `proxy.ts` never has to know which one it got.
 */

import { LLMGate } from '@nightmoose/aischemagate';

export interface GateViolation {
  field: string;
  message: string;
  kind: string;
}

export interface GateResult {
  ok: boolean;
  /** Gated payload (masked/dropped/stripped) when `ok`; empty object otherwise. */
  payload: Record<string, unknown>;
  violations: GateViolation[];
}

export interface EgressGate {
  validateOnly(payload: Record<string, unknown>): Promise<GateResult>;
}

export interface LiveGateOptions {
  apiKey: string;
  contractId: string;
  baseUrl?: string;
  /** Default true: dry-run so first runs and staging never write audit/quarantine rows. */
  dryRun?: boolean;
}

export class LiveGate implements EgressGate {
  readonly #gate: LLMGate;
  readonly #dryRun: boolean;

  constructor(opts: LiveGateOptions) {
    this.#dryRun = opts.dryRun ?? true;
    this.#gate = new LLMGate({
      apiKey: opts.apiKey,
      contractId: opts.contractId,
      baseUrl: opts.baseUrl,
      disposition: 'fail',
    });
  }

  async validateOnly(payload: Record<string, unknown>): Promise<GateResult> {
    const result = await this.#gate.validateOnly(payload, { dryRun: this.#dryRun });
    return {
      ok: result.ok,
      payload: result.payload,
      violations: result.violations.map((v) => ({ field: v.field, message: v.message, kind: v.kind })),
    };
  }
}

export function describeViolations(violations: GateViolation[]): string {
  if (violations.length === 0) return 'validation failed';
  return violations.map((v) => `${v.field} (${v.kind}): ${v.message}`).join('; ');
}
