/**
 * Semantic contract search API client (RFC-122).
 * Graceful capability results so UI can hide on 404, show upgrade on plan_limit,
 * and tolerate a missing `close_match` (treated as true).
 */

import { createClient } from "@/lib/supabase/client";

const BASE = process.env.NEXT_PUBLIC_API_URL ?? "http://localhost:3001";
const API_KEY = process.env.NEXT_PUBLIC_API_KEY ?? "";

let _apiSession: string | null = null;

/** Kept in sync with dashboard/lib/api.ts setApiSession. */
export function setContractSearchSession(token: string | null): void {
  _apiSession = token;
}

export interface RelatedResultItem {
  contract_id: string;
  name: string;
  latest_stable_version: string | null;
  similarity: number;
}

export interface RelatedResponse {
  contract_id: string;
  results: RelatedResultItem[];
}

export interface DuplicateCandidate {
  contract_id: string;
  name: string;
  similarity: number;
  field_overlap: number;
  reason: string;
}

export interface ConflictCandidate {
  contract_id: string;
  name: string;
  similarity: number;
  field_overlap: number;
  conflicts: string[];
  reason: string;
}

export interface DuplicatesResponse {
  contract_id: string;
  likely_duplicates: DuplicateCandidate[];
  likely_conflicts: ConflictCandidate[];
}

export interface SuggestNeighbor {
  contract_id: string;
  name: string;
  similarity: number;
  overlapping_fields: string[];
}

export interface SuggestResponse {
  field_count: number;
  sample_count: number;
  yaml_sketch: string;
  nearest: SuggestNeighbor[];
  close_match?: boolean;
}

export interface ReindexResponse {
  indexed: number;
  skipped_no_stable_version: number;
  total_contracts: number;
}

export type SearchCapability<T> =
  | { status: "ok"; data: T }
  | { status: "disabled" }
  | { status: "not_indexed"; message: string }
  | { status: "plan_limit"; message: string }
  | { status: "unavailable"; message: string }
  | { status: "error"; message: string };

async function searchFetch(
  path: string,
  init?: RequestInit,
): Promise<{ status: number; body: Record<string, unknown> | null }> {
  if (!_apiSession && typeof window !== "undefined") {
    try {
      const {
        data: { session },
      } = await createClient().auth.getSession();
      if (session?.access_token) _apiSession = session.access_token;
    } catch {
      // proceed; backend returns 401 when auth is required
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

function messageFromBody(body: Record<string, unknown> | null, fallback: string): string {
  if (body && typeof body.message === "string") return body.message;
  if (body && typeof body.error === "string") return body.error;
  return fallback;
}

function isSearchGloballyDisabled(status: number, body: Record<string, unknown> | null): boolean {
  if (status !== 404) return false;
  const err = typeof body?.error === "string" ? body.error : "";
  return err.includes("contract search is not enabled");
}

function isNotIndexed(status: number, body: Record<string, unknown> | null): boolean {
  if (status !== 404) return false;
  const err = typeof body?.error === "string" ? body.error : "";
  return err.includes("not indexed for search");
}

function isPlanLimit(status: number, body: Record<string, unknown> | null): boolean {
  if (status !== 402 && status !== 403) return false;
  return body?.error === "plan_limit" || body?.code === "plan_limit";
}

export function capabilityFromStatus<T>(
  status: number,
  body: Record<string, unknown> | null,
  parseOk: (raw: Record<string, unknown>) => T,
): SearchCapability<T> {
  if (isSearchGloballyDisabled(status, body)) {
    return { status: "disabled" };
  }
  if (isPlanLimit(status, body)) {
    return {
      status: "plan_limit",
      message: messageFromBody(body, "Contract search requires a paid plan."),
    };
  }
  if (status === 503) {
    return {
      status: "unavailable",
      message: messageFromBody(
        body,
        "Semantic contract search is not available until migration 055 is applied.",
      ),
    };
  }
  if (isNotIndexed(status, body)) {
    return {
      status: "not_indexed",
      message: messageFromBody(body, "This contract is not indexed for search yet."),
    };
  }
  if (status < 200 || status >= 300 || !body) {
    return {
      status: "error",
      message: messageFromBody(body, `Request failed: ${status}`),
    };
  }
  return { status: "ok", data: parseOk(body) };
}

/** Missing `close_match` means neighbors may be shown (backward compatible). */
export function suggestShowsNeighbors(data: SuggestResponse): boolean {
  const close = data.close_match !== false;
  return close && data.nearest.length > 0;
}

function parseRelated(body: Record<string, unknown>): RelatedResponse {
  const results = Array.isArray(body.results) ? body.results : [];
  return {
    contract_id: String(body.contract_id ?? ""),
    results: results.map((r) => {
      const row = r as Record<string, unknown>;
      return {
        contract_id: String(row.contract_id ?? ""),
        name: String(row.name ?? ""),
        latest_stable_version:
          row.latest_stable_version == null ? null : String(row.latest_stable_version),
        similarity: Number(row.similarity ?? 0),
      };
    }),
  };
}

function parseDuplicates(body: Record<string, unknown>): DuplicatesResponse {
  const dup = Array.isArray(body.likely_duplicates) ? body.likely_duplicates : [];
  const conf = Array.isArray(body.likely_conflicts) ? body.likely_conflicts : [];
  return {
    contract_id: String(body.contract_id ?? ""),
    likely_duplicates: dup.map((r) => {
      const row = r as Record<string, unknown>;
      return {
        contract_id: String(row.contract_id ?? ""),
        name: String(row.name ?? ""),
        similarity: Number(row.similarity ?? 0),
        field_overlap: Number(row.field_overlap ?? 0),
        reason: String(row.reason ?? ""),
      };
    }),
    likely_conflicts: conf.map((r) => {
      const row = r as Record<string, unknown>;
      return {
        contract_id: String(row.contract_id ?? ""),
        name: String(row.name ?? ""),
        similarity: Number(row.similarity ?? 0),
        field_overlap: Number(row.field_overlap ?? 0),
        conflicts: Array.isArray(row.conflicts)
          ? row.conflicts.map((c) => String(c))
          : [],
        reason: String(row.reason ?? ""),
      };
    }),
  };
}

function parseSuggest(body: Record<string, unknown>): SuggestResponse {
  const nearest = Array.isArray(body.nearest) ? body.nearest : [];
  const closeMatch = body.close_match;
  return {
    field_count: Number(body.field_count ?? 0),
    sample_count: Number(body.sample_count ?? 0),
    yaml_sketch: String(body.yaml_sketch ?? ""),
    nearest: nearest.map((r) => {
      const row = r as Record<string, unknown>;
      return {
        contract_id: String(row.contract_id ?? ""),
        name: String(row.name ?? ""),
        similarity: Number(row.similarity ?? 0),
        overlapping_fields: Array.isArray(row.overlapping_fields)
          ? row.overlapping_fields.map((f) => String(f))
          : [],
      };
    }),
    ...(typeof closeMatch === "boolean" ? { close_match: closeMatch } : {}),
  };
}

function parseReindex(body: Record<string, unknown>): ReindexResponse {
  return {
    indexed: Number(body.indexed ?? 0),
    skipped_no_stable_version: Number(body.skipped_no_stable_version ?? 0),
    total_contracts: Number(body.total_contracts ?? 0),
  };
}

export async function fetchSearchRelated(
  contractId: string,
  limit = 10,
  signal?: AbortSignal,
): Promise<SearchCapability<RelatedResponse>> {
  const q = new URLSearchParams({ contract_id: contractId, limit: String(limit) });
  const { status, body } = await searchFetch(`/contracts/search/related?${q}`, { signal });
  return capabilityFromStatus(status, body, parseRelated);
}

export async function fetchSearchDuplicates(
  contractId: string,
  signal?: AbortSignal,
): Promise<SearchCapability<DuplicatesResponse>> {
  const q = new URLSearchParams({ contract_id: contractId });
  const { status, body } = await searchFetch(`/contracts/search/duplicates?${q}`, { signal });
  return capabilityFromStatus(status, body, parseDuplicates);
}

export async function fetchSearchSuggest(
  params: {
    name?: string;
    notes?: string;
    samples: unknown[];
  },
  signal?: AbortSignal,
): Promise<SearchCapability<SuggestResponse>> {
  const { status, body } = await searchFetch("/contracts/search/suggest", {
    method: "POST",
    body: JSON.stringify(params),
    signal,
  });
  return capabilityFromStatus(status, body, parseSuggest);
}

export async function fetchSearchReindex(
  signal?: AbortSignal,
): Promise<SearchCapability<ReindexResponse>> {
  const { status, body } = await searchFetch("/contracts/search/reindex", {
    method: "POST",
    body: JSON.stringify({}),
    signal,
  });
  return capabilityFromStatus(status, body, parseReindex);
}