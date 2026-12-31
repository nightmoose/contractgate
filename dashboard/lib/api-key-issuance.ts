/**
 * Shared API key generation and CSRF helpers (RFC-056 base, extended for the
 * signup key bootstrap route).
 *
 * Key format (must match api_key_auth.rs exactly):
 *   raw  = "cg_live_" + 48 lowercase hex chars  (56 chars total)
 *   prefix = raw[0..12]
 *   hash   = base64( sha256(raw_as_utf8_bytes) )  — standard base64, no padding difference
 *
 * Extracted from dashboard/app/api/keys/route.ts so the signup key bootstrap
 * route (dashboard/app/api/keys/bootstrap/route.ts) can issue a key with the
 * exact same shape without a second generation path.
 */

import crypto from "crypto";
import { createClient as createServiceClient } from "@supabase/supabase-js";
import { supabaseServerUrl } from "@/lib/supabase/env";

/** Name given to every key issued through the signup bootstrap path (first-time or replace). */
export const STARTER_KEY_NAME = "Starter key";

/**
 * True when a parsed JSON request body asked for an explicit replace.
 * `body` may be `null` (a literal JSON `null` body is valid JSON, not a
 * parse error) as well as any other JSON value, so this never assumes an
 * object shape the way a direct `body.replace` access would.
 */
export function wantsReplace(body: unknown): boolean {
  return !!body && typeof body === "object" && (body as { replace?: unknown }).replace === true;
}

export function getServiceClient() {
  return createServiceClient(
    supabaseServerUrl(),
    process.env.SUPABASE_SERVICE_ROLE_KEY!
  );
}

/** Resolve the session user's primary org via org_memberships (earliest joined_at). */
export async function resolveOrgId(userId: string): Promise<string | null> {
  const svc = getServiceClient();
  const { data } = await svc
    .from("org_memberships")
    .select("org_id")
    .eq("user_id", userId)
    .is("deleted_at", null)
    .order("joined_at", { ascending: true })
    .limit(1)
    .single();
  return data?.org_id ?? null;
}

/**
 * Same-origin CSRF check: Origin (or Referer) host must match the request
 * Host header.  Browser same-origin requests always send one of these; a
 * cross-origin request from an attacker-controlled page will either send a
 * different origin or (on older browsers) no origin at all.
 *
 * Rejects if neither header is present — a missing origin from a
 * same-origin browser fetch should not happen in practice.
 */
export function isSameOrigin(request: Request): boolean {
  const host = request.headers.get("host");
  if (!host) return false;

  const origin = request.headers.get("origin");
  const referer = request.headers.get("referer");
  const source = origin ?? referer;
  if (!source) return false;

  try {
    return new URL(source).host === host;
  } catch {
    return false;
  }
}

export interface GeneratedApiKey {
  rawKey: string;
  keyPrefix: string;
  keyHash: string;
}

/** `cg_live_` + 48 lowercase hex chars (24 CSPRNG bytes) = 56 chars total. */
function generateApiKey(): GeneratedApiKey {
  const rawKey = `cg_live_${crypto.randomBytes(24).toString("hex")}`;
  const keyPrefix = rawKey.slice(0, 12);
  const keyHash = crypto.createHash("sha256").update(rawKey, "utf8").digest("base64");
  return { rawKey, keyPrefix, keyHash };
}

/**
 * Generates a key, regenerating on the (astronomically unlikely, but checked
 * because the metric matches on this 12-char prefix) chance that `key_prefix`
 * already exists on another row. Gives up after a fixed number of attempts
 * rather than looping forever against a persistently failing check.
 */
export async function generateUniqueApiKey(
  prefixExists: (keyPrefix: string) => Promise<boolean>,
  maxAttempts = 5
): Promise<GeneratedApiKey> {
  let candidate = generateApiKey();
  for (let attempt = 1; attempt < maxAttempts; attempt++) {
    if (!(await prefixExists(candidate.keyPrefix))) return candidate;
    candidate = generateApiKey();
  }
  return candidate;
}
