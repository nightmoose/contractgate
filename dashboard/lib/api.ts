/**
 * API client for the DataContractGate Rust backend.
 * All functions throw on non-2xx responses.
 *
 * Shape is authoritative from `src/contract.rs` and `src/main.rs` under
 * RFC-002 (contract versioning) and RFC-004 (PII transforms).  The key
 * invariants every caller must respect:
 *
 *   1. Contracts have identity (name, description, policy).  YAML lives
 *      on `contract_versions`, one row per (contract, version) pair.
 *   2. A version is draft / stable / deprecated.  Only drafts can have
 *      their YAML edited (PATCH /contracts/:id/versions/:version).
 *      Promoting a draft freezes it forever.
 *   3. `updateContract` is a PATCH and is identity-only — name,
 *      description, resolution policy.  It will never touch YAML.
 *      Use `patchVersionYaml` (drafts only) or create a new draft via
 *      `createVersion` to ship YAML changes.
 */

import * as yaml from "js-yaml";
import { createClient } from "@/lib/supabase/client";
import { synthErrorMessage } from "@/lib/synth-errors";
import { setContractSearchSession } from "@/lib/contract-search";

const BASE = process.env.NEXT_PUBLIC_API_URL ?? "http://localhost:3001";
const API_KEY = process.env.NEXT_PUBLIC_API_KEY ?? "";

/**
 * RFC-039: Supabase session JWT for authenticating dashboard browser traffic
 * against the Rust backend.  Set by OrgProvider after sign-in; refreshed
 * automatically via onAuthStateChange.  When set, apiFetch sends
 * `Authorization: Bearer <token>` instead of `x-api-key`.
 */
let _apiSession: string | null = null;

export function setApiSession(token: string | null): void {
  _apiSession = token;
  setContractSearchSession(token);
}

/** Parse name + description out of a contract YAML string. */
function extractYamlMeta(
  yaml_content: string
): { name: string; description?: string } {
  try {
    const doc = yaml.load(yaml_content) as Record<string, unknown>;
    const name = typeof doc?.name === "string" ? doc.name : "";
    const description =
      typeof doc?.description === "string" ? doc.description : undefined;
    return { name, description };
  } catch {
    return { name: "" };
  }
}

/**
 * Extract a human-useful error message from a non-OK Response.  Tries the
 * JSON `{error}` shape the Rust API always emits, then falls back to the
 * raw text body (truncated for sanity), then to `statusText`.  Never
 * throws — even `.text()` errors collapse to `Request failed: <status>`.
 */
async function extractErrorMessage(res: Response): Promise<string> {
  try {
    const body = await res.clone().json();
    if (body && typeof body === "object") {
      if (
        (body.error === "plan_required" || body.error === "plan_limit") &&
        typeof body.message === "string"
      ) {
        return body.message;
      }
      // RFC-117/118: synth errors (rows limit, unsatisfiable rule, ...).
      const synthMsg = synthErrorMessage(body);
      if (synthMsg) return synthMsg;
      if (typeof body.error === "string") return body.error;
    }
  } catch {
    // not JSON — fall through
  }
  try {
    const text = (await res.text()).trim();
    if (text) {
      const snippet = text.length > 500 ? `${text.slice(0, 500)}…` : text;
      return `Request failed: ${res.status} ${res.statusText}: ${snippet}`;
    }
  } catch {
    // body already consumed or network read failed — fall through
  }
  return `Request failed: ${res.status} ${res.statusText || ""}`.trim();
}

async function apiFetch<T>(path: string, init?: RequestInit): Promise<T> {
  // RFC-039: lazy session bootstrap — if OrgProvider hasn't fired yet (race
  // condition on first render), pull the token directly from Supabase's cached
  // session so the first SWR fetch carries a Bearer token instead of 401-ing.
  if (!_apiSession && typeof window !== "undefined") {
    try {
      const { data: { session } } = await createClient().auth.getSession();
      if (session?.access_token) _apiSession = session.access_token;
    } catch {
      // non-fatal — proceed without token, backend will 401 if auth required
    }
  }

  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  // RFC-039: Bearer JWT wins for browser sessions; x-api-key is the fallback
  // for server-to-server traffic (CLI, SDKs) where no session is available.
  if (_apiSession) {
    headers["authorization"] = `Bearer ${_apiSession}`;
  } else if (API_KEY) {
    headers["x-api-key"] = API_KEY;
  }
  // Merge any caller-supplied headers (supports Headers, string[][], or plain object)
  if (init?.headers) {
    new Headers(init.headers).forEach((v, k) => {
      headers[k] = v;
    });
  }
  const res = await fetch(`${BASE}${path}`, { ...init, headers });
  // 207 Multi-Status is a valid success response from the ingest endpoint
  if (!res.ok && res.status !== 207) {
    // Try JSON first (the Rust API always returns `{error, status}` on
    // failure).  If that fails — e.g. the server returned an HTML error
    // page from a proxy, or an empty body — fall back to the raw text so
    // the thrown Error carries something more useful than `statusText`.
    const message = await extractErrorMessage(res);
    throw new Error(message);
  }
  // 204 No Content — typed as void by callers
  if (res.status === 204) return undefined as T;
  return res.json() as Promise<T>;
}

// ---------------------------------------------------------------------------
// Types (mirrors Rust structs in src/contract.rs)
// ---------------------------------------------------------------------------

/** Mirrors `enum MultiStableResolution { Strict, Fallback }`. */
export type MultiStableResolution = "strict" | "fallback";

/** Mirrors `enum VersionState { Draft, Stable, Deprecated }`. */
export type VersionState = "draft" | "stable" | "deprecated";

/**
 * Lightweight listing row for `GET /contracts`.  Identity-only — no YAML.
 * `latest_stable_version` is null when every version is still a draft or
 * every stable has been deprecated.
 */
export interface ContractSummary {
  id: string;
  name: string;
  multi_stable_resolution: MultiStableResolution;
  latest_stable_version: string | null;
  version_count: number;
  /** RFC-086: effective event-body storage. False when the org plan cannot
   * store payloads (Free / AISchemaGate Free), even if the stored per-contract
   * override is on. Paid plans report that override. */
  store_event_payloads: boolean;
}

/**
 * Full response for `GET /contracts/:id` / `POST /contracts` /
 * `PATCH /contracts/:id`.  Still identity-only — fetch YAML via
 * `getLatestStableVersion` or `getVersion`.
 */
export interface ContractResponse {
  id: string;
  name: string;
  description: string | null;
  multi_stable_resolution: MultiStableResolution;
  created_at: string;
  updated_at: string;
  version_count: number;
  latest_stable_version: string | null;
  /** Effective event-body storage. Same decision as `ContractSummary.store_event_payloads`. */
  store_event_payloads: boolean;
}

/** Source of a contract version's YAML content. */
export type ImportSource = "native" | "odcs" | "odcs_stripped";

/** One row for `GET /contracts/:id/versions`. */
export interface VersionSummary {
  version: string;
  state: VersionState;
  created_at: string;
  promoted_at: string | null;
  deprecated_at: string | null;
  /** Where the YAML originated. */
  import_source: ImportSource;
  /** True when the version needs human review before promotion (D-002). */
  requires_review: boolean;
}

/**
 * RFC-030: How the egress path handles undeclared fields in the outbound payload.
 * - `off`   — pass through untouched (backwards-compatible default).
 * - `strip` — remove the field and record it in the egress outcome.
 * - `fail`  — treat as a violation; the record fails under the RFC-029 disposition.
 */
export type EgressLeakageMode = "off" | "strip" | "fail";

/** Full response for a single version — includes YAML. */
export interface VersionResponse {
  id: string;
  contract_id: string;
  version: string;
  state: VersionState;
  yaml_content: string;
  created_at: string;
  promoted_at: string | null;
  deprecated_at: string | null;
  /** RFC-004: when true, undeclared inbound fields fail validation. */
  compliance_mode: boolean;
  /** RFC-030: controls how undeclared outbound fields are handled. */
  egress_leakage_mode: EgressLeakageMode;
  /** Where the YAML originated. */
  import_source: ImportSource;
  /** True when the version needs human review before promotion (D-002). */
  requires_review: boolean;
}

/** Row in the append-only rename log for `GET /contracts/:id/name-history`. */
export interface NameHistoryEntry {
  id: string;
  contract_id: string;
  old_name: string;
  new_name: string;
  changed_at: string;
}

export interface Violation {
  field: string;
  message: string;
  kind: string;
}

// ---------------------------------------------------------------------------
// RFC-004: PII transforms — shape of the YAML the dashboard emits.
// ---------------------------------------------------------------------------

export type TransformKind = "mask" | "hash" | "drop" | "redact";
export type MaskStyle = "opaque" | "format_preserving";

export interface Transform {
  kind: TransformKind;
  style?: MaskStyle;
}

export interface ValidationResult {
  passed: boolean;
  violations: Violation[];
  validation_us: number;
}

/**
 * Playground response — extends `ValidationResult` with the post-transform
 * payload that *would* be persisted if this YAML were saved and ingested
 * against.  Always populated; if the contract declares no transforms and
 * `compliance_mode` is off, this is byte-for-byte identical to the
 * request body.
 */
export type PlaygroundDisposition = "pass" | "quarantine" | "drop";

export interface PlaygroundResponse extends ValidationResult {
  transformed_event: unknown;
  /** What ingest would do. Absent on a gateway that predates the public route. */
  disposition?: PlaygroundDisposition;
  /** Non-fatal conversion notes (e.g. a JSON Schema `format` that isn't enforced). */
  warnings?: string[];
}

export interface IngestEventResult extends ValidationResult {
  forwarded: boolean;
  /** Contract version that actually accepted/rejected this event (RFC-002). */
  contract_version: string;
  /** Post-transform payload as it was written to storage (RFC-004). */
  transformed_event: unknown;
}

export interface BatchIngestResponse {
  total: number;
  passed: number;
  failed: number;
  dry_run: boolean;
  /** When true the backend treats every event in the batch atomically:
   *  any single failure causes the entire batch to fail and nothing is
   *  forwarded.  Optional for backwards compatibility with older deploys. */
  atomic?: boolean;
  resolved_version: string;
  version_pin_source: string;
  results: IngestEventResult[];
  quarantined?: number;
  dropped?: number;
  on_fail_mode?: string;
  on_fail_source?: string;
  auto_trip?: AutoTrip | null;
}

export interface AutoTrip {
  active: boolean;
  would_trip: boolean;
  enforcing: boolean;
  scope: "account" | "contract" | string;
  until?: string | null;
}

export interface QuarantineGuardConfig {
  enforce: boolean;
  max_per_minute?: number | null;
  max_per_hour?: number | null;
  cooldown_minutes?: number | null;
  sample_drops: boolean;
}

export interface FailPolicy {
  on_fail: "quarantine" | "drop";
  on_fail_locked: boolean;
  quarantine_guard: QuarantineGuardConfig;
  from_override: boolean;
  account_guard: QuarantineGuardConfig | null;
  auto_trip?: AutoTrip | null;
}

export interface DropCountRow {
  reason_key: string;
  source: string;
  dropped: number;
}

export interface IngestionStats {
  total_events: number;
  passed_events: number;
  failed_events: number;
  pass_rate: number;
  avg_validation_us: number;
  p50_validation_us: number;
  p95_validation_us: number;
  p99_validation_us: number;
}

export interface AuditEntry {
  id: string;
  contract_id: string;
  contract_version: string | null;
  passed: boolean;
  violation_count: number;
  violation_details: Violation[];
  /** Post-transform payload (RFC-004 §6) — PII already scrubbed. */
  raw_event: unknown;
  validation_us: number;
  source_ip: string | null;
  created_at: string;
}

// ---------------------------------------------------------------------------
// Quarantine — failed events held for inspection and optional replay.
// ---------------------------------------------------------------------------

/** A failed event held in the quarantine store for manual review / replay. */
export interface QuarantinedEvent {
  id: string;
  contract_id: string;
  contract_version: string | null;
  raw_event: unknown;
  /** RFC-086: body was never stored or was purged; `raw_event` is null and the
   * row is non-replayable. */
  payload_redacted: boolean;
  violation_details: Violation[];
  violation_count: number;
  source_ip: string | null;
  quarantined_at: string;
  /** How many times this event has been replayed so far. */
  replay_count: number;
  last_replayed_at: string | null;
  /** Result of the most recent replay attempt, or null if never replayed. */
  last_replay_passed: boolean | null;
  status?: "pending" | "reviewed" | "replayed" | "purged";
  /** Run id supplied on ingest or egress. Null when the caller omitted it. */
  batch_id: string | null;
  replayable?: boolean;
  replay_unavailable_reason?: "plan" | "body_not_stored" | "purged" | null;
}

/** One outcome row written by the replay engine for a single event. */
export interface ReplayOutcome {
  event_id: string;
  version: string;
  passed: boolean;
  violations: Violation[];
  replayed_at: string;
  /** True when the source body was not stored. Same classification as the
   * per-contract replay route's `outcome: "redacted"`. `passed` is false and
   * `violations` is empty; this is not a validation failure. */
  redacted: boolean;
}

/** Response body for `POST /quarantine/replay`. */
export interface ReplayResponse {
  replayed: number;
  outcomes: ReplayOutcome[];
}

// ---------------------------------------------------------------------------
// Contracts — identity-level CRUD
// ---------------------------------------------------------------------------

// Usage / metering (RFC-083). `limit`/`remaining`/`pct` are null for unlimited
// (Enterprise); `unlimited` is the explicit flag.
export interface UsageResponse {
  plan: string;
  period_start: string;
  used: number;
  limit: number | null;
  remaining: number | null;
  pct: number | null;
  unlimited: boolean;
  quarantine?: {
    pending: number;
    cap: number | null;
    contract_cap: number | null;
    state: "ok" | "near" | "reached";
  };
}

export interface QuarantineSummary {
  org_pending: number;
  org_cap: number | null;
  contract_pending: number;
  contract_cap: number | null;
  state: "ok" | "near" | "reached";
  scope: "org" | "contract" | null;
  retention_days: number;
  replay_allowed: boolean;
}

export interface ReplayJob {
  job_id: string;
  status: "queued" | "running" | "completed" | "failed" | string;
  record_limit: number;
  selected: number;
  replayed: number;
  failed: number;
  skipped: number;
  error: string | null;
}

export const getUsage = () => apiFetch<UsageResponse>("/usage");

export const getQuarantineSummary = (contractId: string) =>
  apiFetch<QuarantineSummary>(`/contracts/${contractId}/quarantine/summary`);

export const reviewQuarantine = (contractId: string, ids: string[]) =>
  apiFetch<{ reviewed: number }>(`/contracts/${contractId}/quarantine/review`, {
    method: "POST",
    body: JSON.stringify({ ids }),
  });

export const startBulkReplay = (
  contractId: string,
  body: { target_version?: string; contract_version?: string; reason?: string },
) =>
  apiFetch<ReplayJob>(`/contracts/${contractId}/quarantine/replay-bulk`, {
    method: "POST",
    body: JSON.stringify(body),
  });

export const getReplayJob = (contractId: string, jobId: string) =>
  apiFetch<ReplayJob>(`/contracts/${contractId}/quarantine/replay-jobs/${jobId}`);

export async function downloadQuarantineCsv(contractId: string): Promise<void> {
  const headers: Record<string, string> = {};
  if (_apiSession) headers.authorization = `Bearer ${_apiSession}`;
  else if (API_KEY) headers["x-api-key"] = API_KEY;
  const res = await fetch(`${BASE}/contracts/${contractId}/quarantine/export`, { headers });
  if (!res.ok) {
    const message = await extractErrorMessage(res);
    throw new Error(message);
  }
  const blob = await res.blob();
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = "quarantine-failures.csv";
  link.click();
  URL.revokeObjectURL(url);
}

/** `GET /v1/me`. `paid_features` is absent on older gateways. */
export interface MeResponse {
  org_id: string;
  org_name: string | null;
  plan: string;
  plan_display: string;
  paid_features?: boolean;
  self_hosted?: boolean;
  auth: string;
  api_key_id: string | null;
  monthly_event_limit: number | null;
  rate_limit_rps: number;
  rate_limit_burst: number;
}

export const getMe = () => apiFetch<MeResponse>("/v1/me");

export const listContracts = () => apiFetch<ContractSummary[]>("/contracts");

export const getContract = (id: string) =>
  apiFetch<ContractResponse>(`/contracts/${id}`);

/**
 * Create a contract + its v1.0.0 draft in a single transactional call.
 * `name` and `description` are parsed out of the YAML (the server also
 * validates the YAML itself and requires `name` on the request body).
 */
export const createContract = (yaml_content: string) => {
  const { name, description } = extractYamlMeta(yaml_content);
  return apiFetch<ContractResponse>("/contracts", {
    method: "POST",
    body: JSON.stringify({ name, description, yaml_content }),
  });
};

/**
 * Identity-level metadata patch.  Does NOT touch YAML — that is immutable
 * once a version leaves draft.  Use `createVersion` to ship YAML changes.
 */
export const updateContract = (
  id: string,
  patch: {
    name?: string;
    description?: string;
    multi_stable_resolution?: MultiStableResolution;
  }
) =>
  apiFetch<ContractResponse>(`/contracts/${id}`, {
    method: "PATCH",
    body: JSON.stringify(patch),
  });

export const deleteContract = (id: string) =>
  apiFetch<void>(`/contracts/${id}`, { method: "DELETE" });

export const listNameHistory = (contractId: string) =>
  apiFetch<NameHistoryEntry[]>(`/contracts/${contractId}/name-history`);

// ---------------------------------------------------------------------------
// Versions — one row per (contract, version) pair.  YAML lives here.
// ---------------------------------------------------------------------------

export const listVersions = (contractId: string) =>
  apiFetch<VersionSummary[]>(`/contracts/${contractId}/versions`);

/**
 * Create a new DRAFT version.  `version` must be unique per contract
 * (server enforces).  The new version is always born in `draft` state;
 * promote it via `promoteVersion` to make it eligible for ingest.
 */
export const createVersion = (
  contractId: string,
  body: { version: string; yaml_content: string }
) =>
  apiFetch<VersionResponse>(`/contracts/${contractId}/versions`, {
    method: "POST",
    body: JSON.stringify(body),
  });

export const getVersion = (contractId: string, version: string) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}`
  );

export const getLatestStableVersion = (contractId: string) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/latest-stable`
  );

/**
 * RFC-030: Set the egress leakage mode on a draft version.
 * Sent as a PATCH alongside (or instead of) yaml_content.
 */
export const patchVersionLeakageMode = (
  contractId: string,
  version: string,
  egress_leakage_mode: EgressLeakageMode
) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}`,
    { method: "PATCH", body: JSON.stringify({ egress_leakage_mode }) }
  );

/** Edit a draft version's YAML.  Fails server-side if the version is not draft. */
export const patchVersionYaml = (
  contractId: string,
  version: string,
  yaml_content: string
) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}`,
    { method: "PATCH", body: JSON.stringify({ yaml_content }) }
  );

/** Promote draft → stable.  Irreversible freeze of this version's YAML. */
export const promoteVersion = (contractId: string, version: string) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/promote`,
    { method: "POST" }
  );

/** Mark a stable version as deprecated.  Ingest still works but new traffic
 *  resolves to the next-newest stable instead. */
export const deprecateVersion = (contractId: string, version: string) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/deprecate`,
    { method: "POST" }
  );

/** Delete a version.  Server only allows this for drafts. */
export const deleteVersion = (contractId: string, version: string) =>
  apiFetch<void>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}`,
    { method: "DELETE" }
  );

export const getFailPolicy = (contractId: string) =>
  apiFetch<FailPolicy>(`/contracts/${contractId}/fail-policy`);

export const setFailPolicy = (
  contractId: string,
  body: {
    on_fail: "quarantine" | "drop";
    on_fail_locked: boolean;
    quarantine_guard: QuarantineGuardConfig;
  }
) =>
  apiFetch<FailPolicy>(`/contracts/${contractId}/fail-policy`, {
    method: "PATCH",
    body: JSON.stringify(body),
  });

export const getDropCounts = (contractId: string, hours = 24) =>
  apiFetch<DropCountRow[]>(`/contracts/${contractId}/drop-counts?hours=${hours}`);

export const resetContractGuard = (contractId: string) =>
  apiFetch<{ reset: boolean; scope: string }>(
    `/contracts/${contractId}/quarantine-guard/reset`,
    { method: "POST" }
  );

export const resetAccountGuard = () =>
  apiFetch<{ reset: boolean; scope: string }>("/settings/quarantine-guard/reset", {
    method: "POST",
  });

export const setAccountGuard = (quarantine_guard: QuarantineGuardConfig | null) =>
  apiFetch<{ quarantine_guard: QuarantineGuardConfig | null }>("/settings/quarantine-guard", {
    method: "PATCH",
    body: JSON.stringify({ quarantine_guard }),
  });

// ---------------------------------------------------------------------------
// Deploy (RFC-028 / RFC-046)
// ---------------------------------------------------------------------------

export interface DeployContractResponse {
  contract_id: string;
  version_id: string;
  name: string;
  version: string;
  deprecated_count: number;
  deployed_at: string;
  deployed_by: string | null;
  /** Non-fatal conversion notes (unmapped ODCS fields, unenforced JSON Schema formats, ...). */
  warnings?: string[];
}

/**
 * Atomically deploy a contract as the new stable version. Growth+ only.
 * `name` is required by the server regardless of which source is used.
 * Exactly one of `yaml_content` or `json_schema` must be set; `version`
 * only applies to `json_schema` (defaults to "1.0" server-side).
 */
export const deployContract = (params: {
  name: string;
  yaml_content?: string;
  json_schema?: Record<string, unknown>;
  version?: string;
  source?: string;
  deployed_by?: string;
}) =>
  apiFetch<DeployContractResponse>("/contracts/deploy", {
    method: "POST",
    body: JSON.stringify(params),
  });

// ---------------------------------------------------------------------------
// JSON Schema import (preview only, no save)
// ---------------------------------------------------------------------------

export interface InferJsonSchemaResponse {
  yaml_content: string;
  warnings?: string[];
}

/** Preview a JSON Schema converted to native YAML, without saving it. */
export const inferJsonSchema = (params: {
  json_schema: Record<string, unknown>;
  name?: string;
  version?: string;
}) =>
  apiFetch<InferJsonSchemaResponse>("/contracts/infer/json-schema", {
    method: "POST",
    body: JSON.stringify(params),
  });

// ---------------------------------------------------------------------------
// Ingestion
// ---------------------------------------------------------------------------

export const ingestEvent = (
  contractId: string,
  event: unknown,
  opts: { dryRun?: boolean } = {}
) => {
  const qs = opts.dryRun ? "?dry_run=true" : "";
  return apiFetch<BatchIngestResponse>(`/ingest/${contractId}${qs}`, {
    method: "POST",
    body: JSON.stringify(event),
  });
};

export const getContractStats = (contractId: string) =>
  apiFetch<IngestionStats>(`/ingest/${contractId}/stats`);

export const getGlobalStats = () => apiFetch<IngestionStats>("/stats");

// ---------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------

export const getAuditLog = (params?: {
  contract_id?: string;
  limit?: number;
  offset?: number;
}) => {
  const qs = new URLSearchParams();
  if (params?.contract_id) qs.set("contract_id", params.contract_id);
  if (params?.limit != null) qs.set("limit", String(params.limit));
  if (params?.offset != null) qs.set("offset", String(params.offset));
  return apiFetch<AuditEntry[]>(`/audit?${qs}`);
};

// ---------------------------------------------------------------------------
// Quarantine
// ---------------------------------------------------------------------------

export const listQuarantinedEvents = (params?: {
  contract_id?: string;
  limit?: number;
  offset?: number;
}) => {
  const qs = new URLSearchParams();
  if (params?.contract_id) qs.set("contract_id", params.contract_id);
  if (params?.limit != null) qs.set("limit", String(params.limit));
  if (params?.offset != null) qs.set("offset", String(params.offset));
  return apiFetch<QuarantinedEvent[]>(`/quarantine?${qs}`);
};

export const replayEvents = (
  eventIds: string[],
  opts?: { version?: string; contract_id?: string }
) =>
  apiFetch<ReplayResponse>("/quarantine/replay", {
    method: "POST",
    body: JSON.stringify({
      event_ids: eventIds,
      ...(opts?.version ? { version: opts.version } : {}),
      ...(opts?.contract_id ? { contract_id: opts.contract_id } : {}),
    }),
  });

export const getReplayHistory = (params?: {
  event_id?: string;
  limit?: number;
}) => {
  const qs = new URLSearchParams();
  if (params?.event_id) qs.set("event_id", params.event_id);
  if (params?.limit != null) qs.set("limit", String(params.limit));
  return apiFetch<ReplayOutcome[]>(`/quarantine/replay-history?${qs}`);
};

// ---------------------------------------------------------------------------
// Event-payload storage (RFC-086)
// ---------------------------------------------------------------------------

/** Org master switch + plan eligibility for event-body storage. */
export interface PayloadStorageStatus {
  /** The org-level master switch. */
  enabled: boolean;
  plan: string;
  /** Plan is paid, so the switch is meaningful (else inert). */
  eligible: boolean;
}

/** Result of a per-contract body purge. */
export interface PurgeResult {
  quarantine_bodies_redacted: number;
  audit_bodies_redacted: number;
  /** `forwarded_events` rows whose payload was set to JSON null. */
  forwarded_bodies_redacted: number;
}

export const getPayloadStorage = () =>
  apiFetch<PayloadStorageStatus>("/settings/payload-storage");

/** Flip the org master switch. Disabling purges all stored bodies org-wide. */
export const setPayloadStorage = (enabled: boolean) =>
  apiFetch<PayloadStorageStatus>("/settings/payload-storage", {
    method: "PUT",
    body: JSON.stringify({ enabled }),
  });

/** Per-contract override (write-forward; does not purge history). */
export const setContractPayloadStorage = (contractId: string, enabled: boolean) =>
  apiFetch<{ enabled: boolean }>(`/contracts/${contractId}/payload-storage`, {
    method: "PATCH",
    body: JSON.stringify({ enabled }),
  });

/** Redact stored bodies for one contract, retaining audit, quarantine, and forwarded rows. */
export const purgeContractBodies = (contractId: string) =>
  apiFetch<PurgeResult>(`/contracts/${contractId}/purge-bodies`, {
    method: "POST",
  });

// ---------------------------------------------------------------------------
// Playground
// ---------------------------------------------------------------------------
// Contract diff (mirrors src/infer_diff.rs DiffResponse)
// ---------------------------------------------------------------------------

export interface DiffChange {
  kind: string;
  field: string;
  detail: string;
}

export interface DiffResponse {
  summary: string;
  changes: DiffChange[];
}

export const diffContracts = (
  contract_yaml_a: string,
  contract_yaml_b: string
) =>
  apiFetch<DiffResponse>("/contracts/diff", {
    method: "POST",
    body: JSON.stringify({ contract_yaml_a, contract_yaml_b }),
  });

// ---------------------------------------------------------------------------

export const playgroundValidate = (
  yaml_content: string,
  event: unknown,
  opts?: { atomic?: boolean }
) =>
  apiFetch<PlaygroundResponse>("/playground/validate", {
    method: "POST",
    body: JSON.stringify({
      yaml_content,
      event,
      ...(opts?.atomic != null ? { atomic: opts.atomic } : {}),
    }),
  });

/** `POST /contracts/synth` request (RFC-117, RFC-118). */
export interface SynthRequest {
  yaml_content?: string;
  contract_id?: string;
  version?: string;
  rows?: number;
  mode?: "valid" | "invalid";
  seed?: number;
  anchor_time?: string;
  envelope?: boolean;
}

export interface SynthBrokenRule {
  field: string;
  rule: string;
  metric?: string;
  violation_kind: string;
  message: string;
  constraint?: string;
}

export interface SynthInvalidRow {
  record: Record<string, unknown>;
  broken_rule: SynthBrokenRule;
}

export interface SynthResponse {
  contract: { name: string; version: string };
  source: Record<string, unknown>;
  mode: "valid" | "invalid";
  seed: number;
  anchor_time: string;
  row_count: number;
  rows: Record<string, unknown>[] | SynthInvalidRow[];
  skipped_rules: { field: string; rule: string; reason: string }[];
  envelope_payload?: unknown;
  /** Server time spent compiling and generating, in ms. */
  generation_ms?: number;
}

/** Synthetic rows built only from the contract's rules. Writes nothing. */
export const synthRows = (body: SynthRequest) =>
  apiFetch<SynthResponse>("/contracts/synth", {
    method: "POST",
    body: JSON.stringify(body),
  });

/**
 * Wake the gateway before a slow first call (staging machines stop when
 * idle). A simple GET with no custom headers: no preflight, no auth, and the
 * response is ignored.
 */
export function warmApi(): void {
  if (typeof window === "undefined") return;
  fetch(`${BASE}/health`, { mode: "no-cors", cache: "no-store" }).catch(() => {});
}

/**
 * Anonymous playground. No session, no API key, no stored contract.
 * The gateway compiles the YAML, validates one event, and writes nothing.
 */
export async function publicPlaygroundValidate(
  yaml_content: string,
  event: unknown
): Promise<PlaygroundResponse> {
  const res = await fetch(`${BASE}/public/playground/validate`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json",
    },
    cache: "no-store",
    body: JSON.stringify({ yaml_content, event }),
  });
  if (!res.ok) {
    throw new Error(await extractErrorMessage(res));
  }
  return (await res.json()) as PlaygroundResponse;
}

// ---------------------------------------------------------------------------
// ODCS — import, export, approve-import, conformance
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// CSV contract inference (RFC-035)
// ---------------------------------------------------------------------------

/** Response from `POST /contracts/infer/csv`. */
export interface InferCsvResponse {
  yaml_content: string;
  field_count: number;
  sample_count: number;
}

/**
 * Infer a contract from CSV content.
 * Pass either `csv_content` (plain text) or `base64` (base64-encoded CSV).
 * `delimiter` is optional — the backend auto-detects comma/tab/semicolon.
 */
export const inferCsv = (params: {
  name: string;
  description?: string;
  csv_content?: string;
  base64?: string;
  delimiter?: string;
}) => apiFetch<InferCsvResponse>("/contracts/infer/csv", {
  method: "POST",
  body: JSON.stringify(params),
});

/** Response from `POST /contracts/infer` (JSON samples, RFC-079). */
export interface InferSamplesResponse {
  yaml_content: string;
  field_count: number;
  sample_count: number;
}

/**
 * Infer a contract from one or more JSON sample objects (RFC-079).
 * Routes through the Rust inference engine — the same engine as CSV/URL
 * inference — so nested objects produce `type: object` + `properties`
 * correctly. Samples are sent to the backend; surface that to the user
 * (see GeneratorTab privacy notice).
 */
export const inferSamples = (params: {
  name: string;
  description?: string;
  samples: unknown[];
}) => apiFetch<InferSamplesResponse>("/contracts/infer", {
  method: "POST",
  body: JSON.stringify(params),
});

/** Response from `POST /contracts/infer/url` (RFC-037). */
export interface InferUrlResponse {
  yaml_content: string;
  field_count: number;
  sample_count: number;
  detected_format: "json" | "csv";
}

/** Infer a contract from a live HTTP endpoint (RFC-037). */
export const inferUrl = (params: {
  name: string;
  url: string;
  headers?: Record<string, string>;
}) => apiFetch<InferUrlResponse>("/contracts/infer/url", {
  method: "POST",
  body: JSON.stringify(params),
});

// ---------------------------------------------------------------------------
// Brownfield contract scaffolder (RFC-024)
// ---------------------------------------------------------------------------

/** A single PII candidate returned by the scaffold endpoint. */
export interface PiiCandidate {
  field_name: string;
  confidence: number;
  reason: string;
  suggested_transform: string;
}

/** Response from `POST /contracts/scaffold`. */
export interface ScaffoldResponse {
  yaml_content: string;
  field_count: number;
  sample_count: number;
  pii_candidate_count: number;
  pii_candidates: PiiCandidate[];
  /** Human-readable format label, e.g. "JSON", "Avro Schema (.avsc)". */
  format: string;
  sr_unavailable: boolean;
}

/**
 * Scaffold a draft contract from JSON sample objects.
 * Pass `samples` (array of JSON objects) for the quick path.
 */
export const scaffoldFromSamples = (params: {
  name: string;
  description?: string;
  samples: Record<string, unknown>[];
  fast?: boolean;
  pii_threshold?: number;
  max_records?: number;
}) =>
  apiFetch<ScaffoldResponse>("/contracts/scaffold", {
    method: "POST",
    body: JSON.stringify(params),
  });

/**
 * Scaffold a draft contract from raw file content.
 * `format` must be one of: "json", "ndjson", "avro_schema", "proto".
 * Omit `format` to let the server auto-detect.
 */
export const scaffoldFromContent = (params: {
  name: string;
  description?: string;
  content: string;
  format?: "json" | "ndjson" | "avro_schema" | "proto";
  fast?: boolean;
  pii_threshold?: number;
  max_records?: number;
}) =>
  apiFetch<ScaffoldResponse>("/contracts/scaffold", {
    method: "POST",
    body: JSON.stringify(params),
  });

/** Response from `POST /contracts/import`. */
export interface OdcsImportResponse {
  id: string;
  version: string;
  import_source: ImportSource;
  requires_review: boolean;
}

/** Breakdown of which ODCS mandatory fields are present. */
export interface MandatoryFieldsDetail {
  api_version: boolean;
  kind: boolean;
  id: boolean;
  version: boolean;
  status: boolean;
}

/** Breakdown of which CG extensions are present. */
export interface ExtensionsDetail {
  x_contractgate_version: boolean;
  x_contractgate_ontology: boolean;
}

/** Four-dimensional ODCS v3.1.0 conformance report. */
export interface ConformanceReport {
  version: string;
  mandatory_fields_score: number;
  mandatory_fields_detail: MandatoryFieldsDetail;
  extensions_score: number;
  extensions_detail: ExtensionsDetail;
  round_trip_fidelity_score: number;
  round_trip_note: string;
  quality_coverage_pct: number;
  quality_covered_fields: number;
  total_fields: number;
  overall_score: number;
}

/**
 * Import an ODCS v3.1.0 YAML document, creating a new contract + draft version.
 * Returns the newly-created VersionResponse (or a minimal OdcsImportResponse shape).
 */
export const importOdcs = (
  odcs_yaml: string,
  name_override?: string
) =>
  apiFetch<VersionResponse>("/contracts/import", {
    method: "POST",
    body: JSON.stringify({
      odcs_yaml,
      ...(name_override ? { name_override } : {}),
    }),
  });

/**
 * Export a contract version as ODCS v3.1.0 YAML.  Returns raw YAML text.
 */
export const exportOdcs = async (
  contractId: string,
  version: string
): Promise<string> => {
  // RFC-048: org context comes from the Bearer JWT; no x-org-id header needed.
  const headers: Record<string, string> = {};
  if (_apiSession) {
    headers["authorization"] = `Bearer ${_apiSession}`;
  } else if (API_KEY) {
    headers["x-api-key"] = API_KEY;
  }
  const res = await fetch(
    `${BASE}/contracts/${contractId}/versions/${encodeURIComponent(version)}/export`,
    { headers }
  );
  if (!res.ok) {
    const message = await extractErrorMessage(res);
    throw new Error(message);
  }
  return res.text();
};

/**
 * Clear the `requires_review` flag on a stripped ODCS import draft,
 * allowing it to be promoted.
 */
export const approveImport = (contractId: string, version: string) =>
  apiFetch<VersionResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/approve-import`,
    { method: "POST" }
  );

/** Fetch the ODCS conformance report for a specific version. */
export const getConformanceReport = (contractId: string, version: string) =>
  apiFetch<ConformanceReport>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/odcs-conformance`
  );

// ---------------------------------------------------------------------------
// Kafka Ingress (RFC-025)
// ---------------------------------------------------------------------------

export interface KafkaIngressConfig {
  id: string;
  contract_id: string;
  enabled: boolean;
  bootstrap_servers: string;
  sasl_username: string;
  /** Only present immediately after enabling — shown once. */
  sasl_password?: string;
  topic_raw: string;
  topic_clean: string;
  topic_quarantine: string;
  partition_count: number;
  created_at: string;
}

export const getKafkaIngress = (contractId: string) =>
  apiFetch<KafkaIngressConfig>(`/contracts/${contractId}/kafka-ingress`);

export const enableKafkaIngress = (contractId: string) =>
  apiFetch<KafkaIngressConfig>(`/contracts/${contractId}/kafka-ingress/enable`, {
    method: "POST",
  });

export const disableKafkaIngress = (contractId: string) =>
  apiFetch<void>(`/contracts/${contractId}/kafka-ingress/disable`, {
    method: "DELETE",
  });

// ---------------------------------------------------------------------------
// Kinesis Ingress (RFC-026)
// ---------------------------------------------------------------------------

export interface KinesisIngressConfig {
  id: string;
  contract_id: string;
  enabled: boolean;
  aws_region: string;
  stream_raw: string;
  stream_clean: string;
  stream_quarantine: string;
  raw_stream_arn: string | null;
  clean_stream_arn: string | null;
  quarantine_stream_arn: string | null;
  iam_access_key_id: string | null;
  /** Only present immediately after enabling or credential rotation — shown once. */
  iam_secret_access_key?: string;
  shard_count: number;
  created_at: string;
}

export const getKinesisIngress = (contractId: string) =>
  apiFetch<KinesisIngressConfig>(`/contracts/${contractId}/kinesis-ingress`);

export const enableKinesisIngress = (contractId: string) =>
  apiFetch<KinesisIngressConfig>(
    `/contracts/${contractId}/kinesis-ingress/enable`,
    { method: "POST" }
  );

export const disableKinesisIngress = (contractId: string) =>
  apiFetch<void>(`/contracts/${contractId}/kinesis-ingress/disable`, {
    method: "DELETE",
  });

export const rotateKinesisCredentials = (contractId: string) =>
  apiFetch<KinesisIngressConfig>(
    `/contracts/${contractId}/kinesis-ingress/rotate-credentials`,
    { method: "POST" }
  );

// ---------------------------------------------------------------------------
// Egress validation (RFC-029)
// ---------------------------------------------------------------------------

/**
 * How the egress endpoint handles failing records.
 *
 * - `block` (default) — drop failing records from the response payload.
 * - `fail`  — any failure rejects the entire response (422).
 * - `tag`   — all records pass through; failures are flagged in outcomes.
 */
export type EgressDisposition = "block" | "fail" | "tag";

/** Per-record outcome returned by `POST /egress/{contractId}`. */
export interface EgressOutcome {
  /** Zero-based index of this record in the original payload. */
  index: number;
  passed: boolean;
  violations: Violation[];
  validation_us: number;
  /**
   * What happened to this record:
   * - `"included"` — passed, present in `payload`
   * - `"blocked"`  — failed, dropped from `payload` (block mode)
   * - `"rejected"` — part of a wholesale rejection (fail mode)
   * - `"tagged"`   — failed but present in `payload` with flag (tag mode)
   */
  action: "included" | "blocked" | "rejected" | "tagged";
}

/** Response from `POST /egress/{contractId}`. */
export interface EgressResponse {
  total: number;
  passed: number;
  failed: number;
  dry_run: boolean;
  disposition: EgressDisposition;
  resolved_version: string;
  /**
   * Cleaned / filtered / annotated payload:
   * - block: only passing records
   * - fail: empty when any record fails
   * - tag: all records
   */
  payload: unknown[];
  /** One entry per input record. */
  outcomes: EgressOutcome[];
}

/**
 * Validate an outbound payload against a named contract.
 *
 * Mirrors `ingestEvent` but for the egress path.  The `disposition` parameter
 * controls what happens to failing records (default: `block`).
 *
 * Returns a 207 Multi-Status on partial failure (block/tag) or 422 on full
 * rejection (fail mode or all records failed).  `apiFetch` treats 207 as
 * success, so callers always receive the `EgressResponse` body and can inspect
 * `failed` / `outcomes` to determine what was blocked or tagged.
 */
export const egressValidate = (
  contractId: string,
  payload: unknown,
  opts: {
    disposition?: EgressDisposition;
    dryRun?: boolean;
    version?: string;
  } = {}
) => {
  const qs = new URLSearchParams();
  if (opts.disposition) qs.set("disposition", opts.disposition);
  if (opts.dryRun) qs.set("dry_run", "true");
  const qstr = qs.toString() ? `?${qs}` : "";

  const path = opts.version
    ? `/egress/${contractId}@${encodeURIComponent(opts.version)}${qstr}`
    : `/egress/${contractId}${qstr}`;

  return apiFetch<EgressResponse>(path, {
    method: "POST",
    body: JSON.stringify(payload),
  });
};

// ---------------------------------------------------------------------------
// Contract Sharing & Publication (RFC-032)
// ---------------------------------------------------------------------------

/** Visibility level for a published contract. */
export type PublicationVisibility = "public" | "link" | "org";

/** How an imported contract stays linked to its source. */
export type ImportMode = "snapshot" | "subscribe";

/** Response from `POST /contracts/{id}/versions/{v}/publish`. */
export interface PublishResponse {
  publication_ref: string;
  visibility: PublicationVisibility;
  /** Only present when visibility = "link". */
  link_token: string | null;
  contract_name: string;
  contract_version: string;
  published_at: string;
}

/** Response from `GET /published/{ref}`. */
export interface FetchedPublication {
  publication_ref: string;
  contract_name: string;
  contract_version: string;
  visibility: PublicationVisibility;
  published_at: string;
  /** The locked YAML of the published contract version. */
  yaml_content: string;
}

/** Response from `DELETE /contracts/publications/{ref}`. */
export interface RevokeResponse {
  publication_ref: string;
  revoked_at: string;
}

/** Response from `POST /contracts/import-published`. */
export interface ImportPublishedResponse {
  contract_id: string;
  version: string;
  /** "stable" when the published version was stable, else "draft". */
  state: "stable" | "draft";
  /** Human-readable summary of what was created. */
  message: string;
  import_mode: ImportMode;
  imported_from_ref: string;
}

/** Response from `GET /contracts/{id}/import-status`. */
export interface ImportStatusResult {
  import_mode: ImportMode | null;
  publication_ref: string | null;
  source_revoked: boolean;
  update_available: boolean;
  latest_published_version: string | null;
  imported_version: string | null;
}

/**
 * Publish a specific contract version.
 * Returns a stable publication ref + optional link token (when visibility = "link").
 */
export const publishVersion = (
  contractId: string,
  version: string,
  opts: { visibility?: PublicationVisibility } = {}
) =>
  apiFetch<PublishResponse>(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/publish`,
    {
      method: "POST",
      body: JSON.stringify({ visibility: opts.visibility ?? "link" }),
    }
  );

/**
 * Revoke a publication (soft-delete).  The consumer org can still keep their
 * imported copy; `import-status` will surface `source_revoked: true`.
 */
export const revokePublication = (publicationRef: string) =>
  apiFetch<RevokeResponse>(`/contracts/publications/${publicationRef}`, {
    method: "DELETE",
  });

/** One of the caller org's live publications (`GET /contracts/publications`). */
export interface MyPublication {
  publication_ref: string;
  contract_id: string;
  contract_name: string;
  contract_version: string;
  visibility: PublicationVisibility;
  published_at: string;
  /** Imports so far; > 0 means it can't be unpublished (409). */
  import_count: number;
}

export const listMyPublications = () => apiFetch<MyPublication[]>("/contracts/publications");

/** A single entry in the public contract catalog (no yaml_content). */
export interface CatalogEntry {
  publication_ref: string;
  contract_name: string;
  contract_version: string;
  published_by: string | null;
  published_at: string;
}

/**
 * List publicly available contracts (no auth required).
 * Returns up to `limit` entries ordered by published_at DESC.
 */
export const listPublicCatalog = (limit = 20): Promise<CatalogEntry[]> =>
  apiFetch<CatalogEntry[]>(`/catalog?limit=${limit}`);

// ---------------------------------------------------------------------------
// Open-data public catalog (GET /public-contracts)
// ---------------------------------------------------------------------------

/** Summary row from GET /public-contracts — no YAML, suitable for listing. */
export interface OpenDataContract {
  id: string;
  name: string;
  description: string | null;
  source_format: string;
  version: string;
  created_at: string;
  updated_at: string;
  // Public catalog phase 1 fields (migration 047). Null on legacy rows.
  slug: string | null;
  vendor: string | null;
  category: string | null;
  verified_source_url: string | null;
  verified_at: string | null;
  license_note: string | null;
  author_org_id: string | null;
}

/** Full detail from GET /public-contracts/{id_or_slug} — includes YAML + samples. */
export interface OpenDataContractDetail extends OpenDataContract {
  source_url: string | null;
  contract_yaml: string;
  /** Synthetic sample rows; they validate against this contract with 0 violations. */
  sample_json: unknown[] | null;
  /**
   * Present when this catalog contract is a member of a family. Omitted by
   * gateways that predate contract families, and for contracts that are not
   * in a chain.
   */
  family?: PublicContractFamily | null;
}

/** One step in a public catalog family chain. */
export interface PublicContractFamilyLink {
  public_contract_id: string;
  name: string;
  slug: string | null;
  derived_from_public_contract_id: string | null;
  derived_from_name: string | null;
  derived_from_slug: string | null;
  /** `ingest`, `stage` (between stages), or `egress`. */
  boundary: string;
  position: number;
}

/** A public catalog family rendered as a chain, root first. */
export interface PublicContractFamily {
  id: string;
  name: string;
  slug: string;
  description: string | null;
  links: PublicContractFamilyLink[];
}

/** Response from POST /contracts/{id}/fork. */
export interface ForkResponse {
  contract_id: string;
  name: string;
  parent_public_contract_id: string;
  fork_filter: unknown | null;
  created_at: string;
}

/** List all curated open-data contracts (no auth required). */
export const listOpenDataContracts = (): Promise<OpenDataContract[]> =>
  apiFetch<OpenDataContract[]>("/public-contracts");

/** Fetch a single curated contract with full YAML (no auth required). Accepts a UUID or a slug. */
export const getOpenDataContract = (idOrSlug: string): Promise<OpenDataContractDetail> =>
  apiFetch<OpenDataContractDetail>(`/public-contracts/${encodeURIComponent(idOrSlug)}`);

/** Public, unauthenticated download URL for the DataContractGate contract YAML. */
export const publicContractYamlUrl = (idOrSlug: string): string =>
  `${BASE}/public-contracts/${encodeURIComponent(idOrSlug)}/yaml`;

/** Public, unauthenticated download URL for the ODCS v3.1.0 export. */
export const publicContractOdcsUrl = (idOrSlug: string): string =>
  `${BASE}/public-contracts/${encodeURIComponent(idOrSlug)}/odcs`;

/** Fork a curated public contract into the caller's org (auth required). */
export const forkPublicContract = (
  publicId: string,
  body: { name: string; description?: string }
): Promise<ForkResponse> =>
  apiFetch<ForkResponse>(`/contracts/${encodeURIComponent(publicId)}/fork`, {
    method: "POST",
    body: JSON.stringify(body),
  });

// ---------------------------------------------------------------------------
// Contract families (RFC-113)
// ---------------------------------------------------------------------------

/** One step in a private family, root first. */
export interface ContractFamilyLink {
  contract_id: string;
  name: string;
  derived_from_contract_id: string | null;
  derived_from_name: string | null;
  /** `ingest`, `stage` (between stages), or `egress`. */
  boundary: string;
  position: number;
}

/** A private family and its chain. */
export interface ContractFamily {
  id: string;
  org_id: string;
  name: string;
  description: string | null;
  created_at: string;
  updated_at: string;
  links: ContractFamilyLink[];
}

/** One row from GET /contract-families. */
export interface ContractFamilySummary {
  id: string;
  org_id: string;
  name: string;
  description: string | null;
  created_at: string;
  updated_at: string;
  link_count: number;
}

/** One contract created by POST /public-contract-families/{id}/fork. */
export interface ForkedFamilyContract {
  contract_id: string;
  name: string;
  parent_public_contract_id: string;
  boundary: string;
  position: number;
  created_at: string;
}

export interface ForkFamilyResponse {
  family: ContractFamily;
  contracts: ForkedFamilyContract[];
}

export const listContractFamilies = () =>
  apiFetch<ContractFamilySummary[]>("/contract-families");

export const getContractFamily = (id: string) =>
  apiFetch<ContractFamily>(`/contract-families/${encodeURIComponent(id)}`);

export const createContractFamily = (body: {
  name: string;
  description?: string;
  links?: {
    contract_id: string;
    derived_from_contract_id?: string;
    boundary: string;
  }[];
}) =>
  apiFetch<ContractFamily>("/contract-families", {
    method: "POST",
    body: JSON.stringify(body),
  });

export const addContractFamilyLink = (
  familyId: string,
  body: {
    contract_id: string;
    derived_from_contract_id?: string;
    boundary: string;
  }
) =>
  apiFetch<ContractFamily>(`/contract-families/${encodeURIComponent(familyId)}/links`, {
    method: "POST",
    body: JSON.stringify(body),
  });

/**
 * The family that contains this contract, or null when it is not in one.
 * A missing route (a gateway that predates families) is also null so the
 * contract page still opens.
 */
export async function familyForContract(contractId: string): Promise<ContractFamily | null> {
  try {
    // optional=true: a contract with no family is the common case, not an
    // error, so ask the API for 200 null instead of a 404 that shows up as
    // a failed request in the browser console on every contract page.
    // Harmless against an older gateway that ignores the param — it 404s
    // the same as before, which the catch below already turns into null.
    return await apiFetch<ContractFamily | null>(
      `/contracts/${encodeURIComponent(contractId)}/family?optional=true`
    );
  } catch {
    return null;
  }
}

/** Copy a public catalog family into the caller's org. Send `{}` to keep the catalog name. */
export const forkPublicFamily = (
  idOrSlug: string,
  body: { name?: string } = {}
): Promise<ForkFamilyResponse> =>
  apiFetch<ForkFamilyResponse>(
    `/public-contract-families/${encodeURIComponent(idOrSlug)}/fork`,
    {
      method: "POST",
      body: JSON.stringify(body),
    }
  );

/**
 * Fetch a published contract by ref.  Public visibility needs only the ref;
 * link visibility requires `token` to match the link_token returned on publish.
 */
export const fetchPublished = (publicationRef: string, token?: string) => {
  const qs = token ? `?token=${encodeURIComponent(token)}` : "";
  return apiFetch<FetchedPublication>(`/published/${publicationRef}${qs}`);
};

/**
 * Import a published contract into the caller's org.
 *
 * - `snapshot` (default): one-time copy with provenance recorded.
 * - `subscribe`: copy + live link that surfaces update-available signals.
 */
export const importPublished = (body: {
  publication_ref: string;
  link_token?: string;
  import_mode?: ImportMode;
}) =>
  apiFetch<ImportPublishedResponse>("/contracts/import-published", {
    method: "POST",
    body: JSON.stringify({
      publication_ref: body.publication_ref,
      ...(body.link_token ? { link_token: body.link_token } : {}),
      import_mode: body.import_mode ?? "snapshot",
    }),
  });

/**
 * For subscribe-mode imports: check whether the source has published a newer
 * version.  Returns `update_available: true` when the upstream version differs
 * from what was imported.  Never auto-applies — always explicit pull.
 */
export const getImportStatus = (contractId: string) =>
  apiFetch<ImportStatusResult>(`/contracts/${contractId}/import-status`);

// ---------------------------------------------------------------------------
// RFC-033: Provider-Consumer Collaboration
// ---------------------------------------------------------------------------

export type CollaboratorRole = "editor" | "reviewer" | "viewer";

/** A collaborator grant row returned by the API. */
export interface CollaboratorRow {
  contract_name: string;
  org_id: string;
  role: CollaboratorRole;
  granted_by: string;
  granted_at: string;
}

/** A comment on a contract, optionally anchored to a field. */
export interface CommentRow {
  id: string;
  contract_name: string;
  /** Field name this comment is anchored to, or null for whole-contract. */
  field: string | null;
  org_id: string;
  author: string;
  body: string;
  resolved: boolean;
  created_at: string;
}

/** A change proposal from an editor org. */
export interface ProposalRow {
  id: string;
  contract_name: string;
  proposed_by: string;
  proposed_yaml: string;
  status: "open" | "approved" | "rejected" | "applied";
  decided_by: string | null;
  created_at: string;
}

/** List all collaborator grants on a contract. */
export const listCollaborators = (contractName: string) =>
  apiFetch<CollaboratorRow[]>(`/contracts/${contractName}/collaborators`);

/** Grant (or update) a collaborator role. */
export const grantCollaborator = (
  contractName: string,
  body: { org_id: string; role: CollaboratorRole }
) =>
  apiFetch<CollaboratorRow>(`/contracts/${contractName}/collaborators`, {
    method: "POST",
    body: JSON.stringify(body),
  });

/** Change an existing collaborator's role. */
export const patchCollaborator = (
  contractName: string,
  orgId: string,
  role: CollaboratorRole
) =>
  apiFetch<CollaboratorRow>(
    `/contracts/${contractName}/collaborators/${orgId}`,
    { method: "PATCH", body: JSON.stringify({ role }) }
  );

/** Revoke a collaborator grant. */
export const revokeCollaborator = (contractName: string, orgId: string) =>
  apiFetch<void>(`/contracts/${contractName}/collaborators/${orgId}`, {
    method: "DELETE",
  });

/** List all comments on a contract (oldest first). */
export const listComments = (contractName: string) =>
  apiFetch<CommentRow[]>(`/contracts/${contractName}/comments`);

/** Add a comment to a contract, optionally anchored to a field. */
export const addComment = (
  contractName: string,
  body: { field?: string; author: string; body: string }
) =>
  apiFetch<CommentRow>(`/contracts/${contractName}/comments`, {
    method: "POST",
    body: JSON.stringify(body),
  });

/** Mark a comment as resolved. */
export const resolveComment = (contractName: string, commentId: string) =>
  apiFetch<CommentRow>(
    `/contracts/${contractName}/comments/${commentId}/resolve`,
    { method: "POST" }
  );

/** List all change proposals for a contract (newest first). */
export const listProposals = (contractName: string) =>
  apiFetch<ProposalRow[]>(`/contracts/${contractName}/proposals`);

/** Open a new change proposal (editor+ only). */
export const createProposal = (
  contractName: string,
  proposed_yaml: string
) =>
  apiFetch<ProposalRow>(`/contracts/${contractName}/proposals`, {
    method: "POST",
    body: JSON.stringify({ proposed_yaml }),
  });

/**
 * Approve or reject a proposal (reviewer+ only).
 * `decision` must be `"approved"` or `"rejected"`.
 */
export const decideProposal = (
  contractName: string,
  proposalId: string,
  decision: "approved" | "rejected"
) =>
  apiFetch<ProposalRow>(
    `/contracts/${contractName}/proposals/${proposalId}/decide`,
    { method: "POST", body: JSON.stringify({ decision }) }
  );

/**
 * Apply an approved proposal (owner only).
 * Marks the proposal as `applied`; the `proposed_yaml` in the response is the
 * content the owner should use to create a new contract version.
 */
export const applyProposal = (contractName: string, proposalId: string) =>
  apiFetch<ProposalRow>(
    `/contracts/${contractName}/proposals/${proposalId}/apply`,
    { method: "POST" }
  );

// ---------------------------------------------------------------------------
// RFC-031: Provider Data-Quality Scorecard
// ---------------------------------------------------------------------------

/** Per-provider pass/quarantine summary (mirrors `provider_scorecard` view). */
export interface ScorecardSummaryRow {
  source: string;
  contract_name: string;
  total_events: number;
  passed: number;
  quarantined: number;
  quarantine_pct: number;
}

/** Per-provider, per-field violation breakdown (mirrors `provider_field_health` view). */
export interface FieldHealthRow {
  source: string;
  contract_name: string;
  field: string;
  code: string;
  violations: number;
}

/** Active drift signal for a source+field pair. */
export interface DriftSignal {
  source: string;
  contract_name: string;
  field: string;
  signal_type: "null_rate" | "violation_rate";
  baseline_rate: number;
  current_rate: number;
  delta: number;
  window_start: string;
}

/** Full scorecard response from `GET /scorecard/{source}`. */
export interface FullScorecard {
  source: string;
  summary: ScorecardSummaryRow[];
  field_health: FieldHealthRow[];
  drift: DriftSignal[];
}

/** Fetch the full scorecard for a provider source. */
export const getScorecard = (source: string) =>
  apiFetch<FullScorecard>(`/scorecard/${encodeURIComponent(source)}`);

/** Fetch only the active drift signals for a source. */
export const getScorecardDrift = (source: string) =>
  apiFetch<DriftSignal[]>(`/scorecard/${encodeURIComponent(source)}/drift`);

/** Returns the URL for a CSV export of the scorecard — use as an <a href>. */
export const getScorecardExportUrl = (source: string): string =>
  `${BASE}/scorecard/${encodeURIComponent(source)}/export?format=csv`;

export interface FivetranConnectRequest {
  fivetran_api_key: string;
  fivetran_api_secret: string;
  group_id: string;
  contract_ids: string[];
  table_names?: string;
  /** Lowercase identifier, at most 63 characters. Omitted uses a random schema. */
  destination_schema?: string;
}

export interface FivetranConnectResponse {
  connection_id: string;
  setup_url?: string | null;
  status: string;
}

/**
 * Deploy the DataContractGate connector into the caller's Fivetran account.
 * The Fivetran key and secret are sent once and are not stored.
 */
export const connectFivetran = (body: FivetranConnectRequest) =>
  apiFetch<FivetranConnectResponse>("/v1/integrations/fivetran/connect", {
    method: "POST",
    body: JSON.stringify(body),
  });

// ---------------------------------------------------------------------------
// Downstream impact analysis
// ---------------------------------------------------------------------------

export interface ImpactChange {
  field: string;
  kind: string;
  severity: "breaking" | "safe" | string;
  detail: string;
  explanation: string;
}

export interface ImpactAsset {
  key: string;
  kind: string;
  name: string;
  owner: string | null;
  hops: number;
  path: string[];
  explanation: string;
  severity: "breaking" | "safe" | "none" | string;
  changes: ImpactChange[];
}

export interface ImpactReport {
  contract_id?: string;
  version: string;
  base_version: string | null;
  trigger: string;
  summary: string;
  summary_source: "template" | "llm" | string;
  explanation_source: string;
  breaking_count: number;
  safe_count: number;
  affected_count: number;
  changes: ImpactChange[];
  affected: ImpactAsset[];
}

export interface LineageImportResult {
  format: string;
  assets: number;
  edges: number;
  contracts_linked: number;
  unlinked_contracts: string[];
}

export type ImpactResult =
  | { status: "ok"; report: ImpactReport }
  | { status: "upgrade"; message: string; upgrade_url?: string }
  | { status: "unavailable"; message: string }
  | { status: "error"; message: string };

async function impactFetch(path: string, init?: RequestInit): Promise<{ status: number; body: Record<string, unknown> | null }> {
  if (!_apiSession && typeof window !== "undefined") {
    try {
      const { data: { session } } = await createClient().auth.getSession();
      if (session?.access_token) _apiSession = session.access_token;
    } catch {
      // The request still goes out. The API returns 401 if a session is required.
    }
  }
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (_apiSession) headers.authorization = `Bearer ${_apiSession}`;
  else if (API_KEY) headers["x-api-key"] = API_KEY;
  if (init?.headers) {
    new Headers(init.headers).forEach((v, k) => {
      headers[k] = v;
    });
  }
  const res = await fetch(`${BASE}${path}`, { ...init, headers });
  let body: Record<string, unknown> | null = null;
  try {
    body = (await res.json()) as Record<string, unknown>;
  } catch {
    body = null;
  }
  return { status: res.status, body };
}

function impactFromStatus(status: number, body: Record<string, unknown> | null): ImpactResult {
  if (status === 402) {
    return {
      status: "upgrade",
      message: typeof body?.message === "string"
        ? body.message
        : "Downstream impact analysis is included with the Impact plan.",
      upgrade_url: typeof body?.upgrade_url === "string" ? body.upgrade_url : undefined,
    };
  }
  if (status === 503) {
    return {
      status: "unavailable",
      message: typeof body?.message === "string"
        ? body.message
        : "Downstream impact analysis is not available yet.",
    };
  }
  if (status < 200 || status >= 300 || !body) {
    const message = typeof body?.message === "string"
      ? body.message
      : typeof body?.error === "string"
        ? body.error
        : `Request failed: ${status}`;
    return { status: "error", message };
  }
  return { status: "ok", report: body as unknown as ImpactReport };
}

export type LineageImportResponse =
  | { status: "ok"; imported: LineageImportResult }
  | { status: "upgrade"; message: string; upgrade_url?: string }
  | { status: "unavailable"; message: string }
  | { status: "error"; message: string };

/** Replace the org lineage graph from a dbt manifest or an edge list. */
export async function importLineage(
  document: string,
  format = "auto",
  contractId?: string,
): Promise<LineageImportResponse> {
  const { status, body } = await impactFetch("/lineage", {
    method: "POST",
    body: JSON.stringify({
      document,
      format,
      ...(contractId ? { contract_id: contractId } : {}),
    }),
  });
  const result = impactFromStatus(status, body);
  if (result.status !== "ok" || !body) {
    return result.status === "ok"
      ? { status: "error", message: "Lineage import returned an empty body." }
      : result;
  }
  return { status: "ok", imported: body as unknown as LineageImportResult };
}

/** Stored impact for a version, computed on the spot when none is stored. */
export async function getVersionImpact(
  contractId: string,
  version: string,
  signal?: AbortSignal,
): Promise<ImpactResult> {
  const { status, body } = await impactFetch(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/impact`,
    { signal }
  );
  return impactFromStatus(status, body);
}

/** Recompute impact from the current lineage. */
export async function recomputeVersionImpact(
  contractId: string,
  version: string,
  signal?: AbortSignal,
): Promise<ImpactResult> {
  const { status, body } = await impactFetch(
    `/contracts/${contractId}/versions/${encodeURIComponent(version)}/impact`,
    { method: "POST", signal },
  );
  return impactFromStatus(status, body);
}

export interface LineageGraphAsset {
  kind: string;
  key: string;
  name: string;
  owner: string | null;
  contract_id: string | null;
}

export interface LineageGraphEdge {
  from: string;
  to: string;
  edge: string;
  field: string | null;
}

export interface LineageGraph {
  asset_count: number;
  edge_count: number;
  focus_keys: string[];
  assets: LineageGraphAsset[];
  edges: LineageGraphEdge[];
}

export type LineageGraphResult =
  | { status: "ok"; graph: LineageGraph }
  | { status: "upgrade"; message: string; upgrade_url?: string }
  | { status: "unavailable"; message: string }
  | { status: "error"; message: string };

/** The org's lineage graph, with this contract's own asset keys as focus_keys. */
export async function getContractLineageGraph(
  contractId: string,
  signal?: AbortSignal,
): Promise<LineageGraphResult> {
  const { status, body } = await impactFetch(`/contracts/${contractId}/lineage/graph`, { signal });
  const result = impactFromStatus(status, body);
  if (result.status !== "ok" || !body) {
    return result.status === "ok"
      ? { status: "error", message: "Lineage graph returned an empty body." }
      : result;
  }
  return { status: "ok", graph: body as unknown as LineageGraph };
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/**
 * Suggest the next semver for a new draft, bumping the patch component.
 * Accepts `1.0`, `1.0.0`, `2.3.4` and similar; falls back to `1.0.0`
 * if it can't parse.  Used by the Edit modal when the user wants to ship
 * a YAML change as a fresh draft.
 */
export function suggestNextVersion(current: string | null): string {
  if (!current) return "1.0.0";
  const parts = current.trim().split(".");
  const nums = parts.map((p) => parseInt(p, 10));
  if (nums.some((n) => !Number.isFinite(n))) return `${current}.1`;
  while (nums.length < 3) nums.push(0);
  nums[2] += 1;
  return nums.slice(0, 3).join(".");
}
