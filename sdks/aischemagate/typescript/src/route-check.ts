/**
 * Repeat-run route check (AISchemaGate).
 *
 * Records which tools an agent actually called, in what order, across N
 * repeated runs of the same case, and asks the gateway's pure evaluator
 * (`POST /route-check`) whether any run skipped a required step or broke
 * ordering. This module never calls an LLM and never judges whether an
 * answer is correct, only whether the recorded route matches the policy.
 * See `docs/integrations/route-check.md`.
 *
 * Uses `fetch` directly (not the `@nightmoose/contractgate-sdk` `Client`,
 * which has no generic request method) but follows the same base URL
 * default and error conventions as `client.ts` / `ai.ts`: `x-api-key`
 * header, JSON body, and the existing `HTTPError` subclasses on failure.
 * `@nightmoose/contractgate-sdk`'s `exports` map only publishes `.` and
 * `./llm`, so the small status-to-error mapping below is a local copy of
 * `errors.ts`'s, not a reach into an unpublished subpath.
 */

import {
  AuthError,
  BadRequestError,
  ConflictError,
  ConnectionError,
  HTTPError,
  NotFoundError,
  PlanRequiredError,
  ServerError,
  ValidationFailedError,
} from '@nightmoose/contractgate-sdk';
import { LLMGate, type LLMGateResult } from '@nightmoose/contractgate-sdk/llm';

export const DEFAULT_BASE_URL = 'https://api.datacontractgate.com';
export const DEFAULT_RUNS = 10;
export const MAX_RUNS = 100;

/** Exit codes, shared with the Rust CLI (`contractgate route-check`) and the Python CLI. */
export const EXIT_PASS = 0;
export const EXIT_FAIL = 1;
export const EXIT_ERROR = 2;

const SDK_VERSION = '0.4.1';
const USER_AGENT = `aischemagate-typescript/${SDK_VERSION}`;
const DEFAULT_TIMEOUT_MS = 30_000;

// ---------------------------------------------------------------------------
// Wire types (snake_case: these are the exact `/route-check` JSON shapes,
// not SDK-side objects, so they are not renamed to camelCase)
// ---------------------------------------------------------------------------

export interface RouteCheckCase {
  id: string;
  input?: unknown;
  setup?: Record<string, unknown>;
}

export interface RouteCheckOrderRule {
  before: string;
  after: string;
}

export interface RouteCheckPolicy {
  required_steps?: string[];
  order?: RouteCheckOrderRule[];
}

export interface RouteCheckStep {
  tool: string;
  passed?: boolean;
  contract_id?: string;
}

export interface RouteCheckTrace {
  run_id?: string;
  setup?: Record<string, unknown>;
  steps: RouteCheckStep[];
}

export interface RouteCheckViolation {
  kind: 'skipped_required_step' | 'ordering_violation' | 'setup_drift';
  message: string;
  step?: string;
  before?: string;
  after?: string;
}

export interface RouteCheckRunResult {
  index: number;
  run_id: string;
  passed: boolean;
  route: string[];
  blocked_by_gate: string[];
  violations: RouteCheckViolation[];
}

export interface RouteCheckStepStat {
  step: string;
  runs_present: number;
  runs: number;
  pass_rate: number;
}

export interface RouteCheckOrderingStat {
  before: string;
  after: string;
  runs_ok: number;
  runs: number;
  pass_rate: number;
}

export interface RouteCheckResponse {
  verdict: 'PASS' | 'FAIL';
  release_blocking: boolean;
  case_id: string;
  setup_fingerprint: string;
  runs: number;
  passed_runs: number;
  failed_runs: number;
  steps: RouteCheckStepStat[];
  ordering: RouteCheckOrderingStat[];
  run_results: RouteCheckRunResult[];
  summary: string;
}

// ---------------------------------------------------------------------------
// routeCheck(): POST /route-check
// ---------------------------------------------------------------------------

export interface RouteCheckOptions {
  apiKey?: string;
  baseUrl?: string;
  case: RouteCheckCase;
  policy: RouteCheckPolicy;
  traces: RouteCheckTrace[];
  runs?: number;
  timeoutMs?: number;
  /** Override the global fetch (useful for tests). */
  fetch?: typeof globalThis.fetch;
}

function extractErrorMessage(body: unknown): string | null {
  if (body !== null && typeof body === 'object' && !Array.isArray(body)) {
    const b = body as Record<string, unknown>;
    for (const key of ['error', 'message', 'detail']) {
      if (typeof b[key] === 'string') return b[key] as string;
    }
  }
  return null;
}

function isPlanRequired(body: unknown): boolean {
  return (
    body !== null &&
    typeof body === 'object' &&
    !Array.isArray(body) &&
    (body as Record<string, unknown>)['error'] === 'plan_required'
  );
}

type HTTPErrorCtor = new (message: string, status: number, body: unknown) => HTTPError;

function statusToException(status: number): HTTPErrorCtor {
  if (status === 400) return BadRequestError;
  if (status === 401) return AuthError;
  if (status === 404) return NotFoundError;
  if (status === 409) return ConflictError;
  if (status === 422) return ValidationFailedError;
  if (status >= 500 && status < 600) return ServerError;
  return HTTPError;
}

function raiseForStatus(status: number, body: unknown): void {
  if (status >= 200 && status < 300) return;
  const message = extractErrorMessage(body) ?? `HTTP ${status}`;
  if (isPlanRequired(body)) throw new PlanRequiredError(message, status, body);
  const Cls = statusToException(status);
  throw new Cls(message, status, body);
}

/**
 * POST `/route-check` and return the parsed result.
 *
 * Raises the existing `@nightmoose/contractgate-sdk` error classes
 * (`AuthError`, `BadRequestError`, `ServerError`, ...) on HTTP errors.
 */
export async function routeCheck(opts: RouteCheckOptions): Promise<RouteCheckResponse> {
  const baseUrl = (opts.baseUrl ?? DEFAULT_BASE_URL).replace(/\/$/, '');
  const fetchFn = opts.fetch ?? globalThis.fetch;

  const headers: Record<string, string> = {
    'User-Agent': USER_AGENT,
    'Accept': 'application/json',
    'Content-Type': 'application/json',
  };
  if (opts.apiKey) headers['x-api-key'] = opts.apiKey;

  const body: Record<string, unknown> = {
    case: opts.case,
    policy: opts.policy,
    traces: opts.traces,
  };
  if (opts.runs !== undefined) body['runs'] = opts.runs;

  let response: Response;
  try {
    response = await fetchFn(`${baseUrl}/route-check`, {
      method: 'POST',
      headers,
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(opts.timeoutMs ?? DEFAULT_TIMEOUT_MS),
    });
  } catch (e) {
    throw new ConnectionError(String(e));
  }

  const text = await response.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = text;
    }
  }
  raiseForStatus(response.status, parsed);
  return parsed as RouteCheckResponse;
}

// ---------------------------------------------------------------------------
// RouteRecorder
// ---------------------------------------------------------------------------

export interface RouteRecorderOptions {
  runId?: string;
  setup?: Record<string, unknown>;
}

/**
 * Records one run's route for a repeat-run route check.
 *
 * `step()` appends a step directly; `gate()` runs the existing AISchemaGate
 * tool gate (`LLMGate.validateOnly`) on a tool call's arguments, records
 * the step from the gate's verdict, and returns the gate result unchanged
 * so the caller still blocks a refused call.
 *
 * Unlike the Python SDK, `LLMGate`'s contract id is a true ES private
 * field (`#contractId`), not just a naming convention, so `gate()` cannot
 * read it back off the gate instance. Pass `contractId` explicitly if you
 * want it recorded on the step.
 */
export class RouteRecorder {
  runId?: string;
  setup?: Record<string, unknown>;
  readonly steps: RouteCheckStep[] = [];

  constructor(opts: RouteRecorderOptions = {}) {
    this.runId = opts.runId;
    this.setup = opts.setup;
  }

  step(tool: string, passed = true, contractId?: string): RouteCheckStep {
    const entry: RouteCheckStep = { tool, passed };
    if (contractId !== undefined) entry.contract_id = contractId;
    this.steps.push(entry);
    return entry;
  }

  async gate(
    tool: string,
    gate: LLMGate,
    payload: Record<string, unknown>,
    opts: { contractId?: string } = {},
  ): Promise<LLMGateResult> {
    const result = await gate.validateOnly(payload);
    this.step(tool, result.ok, opts.contractId);
    return result;
  }

  trace(opts: RouteRecorderOptions = {}): RouteCheckTrace {
    const out: RouteCheckTrace = { steps: [...this.steps] };
    const runId = opts.runId ?? this.runId;
    if (runId !== undefined) out.run_id = runId;
    const setup = opts.setup ?? this.setup;
    if (setup !== undefined) out.setup = setup;
    return out;
  }
}

// ---------------------------------------------------------------------------
// runRouteCheck(): live mode drives runOnce() N times
// ---------------------------------------------------------------------------

export interface RunRouteCheckOptions {
  apiKey?: string;
  baseUrl?: string;
  case: RouteCheckCase;
  policy: RouteCheckPolicy;
  runs?: number;
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
}

export type RunOnce = (
  caseObj: RouteCheckCase,
  index: number,
) => RouteCheckTrace | RouteRecorder | Promise<RouteCheckTrace | RouteRecorder>;

/**
 * Live mode: call `runOnce(case, index)` `runs` times (default 10, max
 * 100), then check. The caller's own agent and model key do the runs;
 * this SDK never calls an LLM.
 */
export async function runRouteCheck(
  runOnce: RunOnce,
  opts: RunRouteCheckOptions,
): Promise<RouteCheckResponse> {
  const runs = opts.runs ?? DEFAULT_RUNS;
  if (runs < 1 || runs > MAX_RUNS) {
    throw new RangeError(`runs must be between 1 and ${MAX_RUNS}`);
  }

  const traces: RouteCheckTrace[] = [];
  for (let index = 0; index < runs; index++) {
    const outcome = await runOnce(opts.case, index);
    traces.push(outcome instanceof RouteRecorder ? outcome.trace() : outcome);
  }

  return routeCheck({
    apiKey: opts.apiKey,
    baseUrl: opts.baseUrl,
    case: opts.case,
    policy: opts.policy,
    traces,
    runs,
    timeoutMs: opts.timeoutMs,
    fetch: opts.fetch,
  });
}
