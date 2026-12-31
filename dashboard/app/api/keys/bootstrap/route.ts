/**
 * POST /api/keys/bootstrap — Auto-issue a user's first API key.
 *
 * Called once by FirstKeyPanel on a new user's first authenticated dashboard
 * view (after email confirmation or OAuth). Reuses the same CSPRNG key
 * generation as POST /api/keys (dashboard/lib/api-key-issuance.ts); the
 * eligibility check and the insert itself happen atomically in
 * public.bootstrap_signup_key() (migration 064) under an advisory lock, so
 * two concurrent calls for the same org (React Strict Mode, two tabs) can
 * only ever produce one key.
 *
 * Eligibility (re-checked authoritatively in the database function):
 *   - Session user is an 'owner' of the resolved org.
 *   - The org is not a sandbox org.
 *   - The user was created on or after the fixed rollout cutoff.
 *   - The org has no api_keys rows yet (first-time issue), or, for an
 *     explicit replace, already went through this once before.
 *
 * Returns 200 either way — this is advisory, not an error surface. `issued`
 * tells the caller whether `raw_key` is present. Never 500s on a routine
 * "not eligible" outcome; a genuinely broken call (bad session, migration
 * not applied yet) also degrades to `{ issued: false }` so a signup never
 * fails because this endpoint had a bad day.
 */

import { createClient } from "@/lib/supabase/server";
import { NextResponse } from "next/server";
import { DEMO_MODE } from "@/lib/demo";
import {
  getServiceClient,
  resolveOrgId,
  isSameOrigin,
  generateUniqueApiKey,
} from "@/lib/api-key-issuance";

const KEY_NAME = "Starter key";

function noStore(body: Record<string, unknown>, status = 200) {
  return NextResponse.json(body, { status, headers: { "Cache-Control": "no-store" } });
}

export async function POST(request: Request) {
  if (!isSameOrigin(request)) {
    return noStore({ issued: false, reason: "forbidden" }, 403);
  }

  // Kill switch: default ON, AUTO_SIGNUP_KEY_ENABLED=false turns it off
  // without a dashboard revert. See migration 064's rollback notes.
  if (process.env.AUTO_SIGNUP_KEY_ENABLED === "false") {
    return noStore({ issued: false, reason: "feature_disabled" });
  }

  // Demo mode has no real Supabase session and no real orgs — never applies.
  if (DEMO_MODE) {
    return noStore({ issued: false, reason: "demo_mode" });
  }

  const supabase = await createClient();
  const {
    data: { user },
  } = await supabase.auth.getUser();
  if (!user) {
    return noStore({ issued: false, reason: "not_signed_in" }, 401);
  }

  let body: { replace?: unknown };
  try {
    body = await request.json();
  } catch {
    body = {};
  }
  const replace = body.replace === true;

  const orgId = await resolveOrgId(user.id);
  if (!orgId) {
    return noStore({ issued: false, reason: "no_org" });
  }

  const svc = getServiceClient();
  const { rawKey, keyPrefix, keyHash } = await generateUniqueApiKey(async (prefix) => {
    const { count } = await svc
      .from("api_keys")
      .select("id", { count: "exact", head: true })
      .eq("key_prefix", prefix);
    return (count ?? 0) > 0;
  });

  const { data, error } = await svc.rpc("bootstrap_signup_key", {
    p_org_id: orgId,
    p_user_id: user.id,
    p_user_created_at: user.created_at,
    p_replace: replace,
    p_key_name: KEY_NAME,
    p_key_prefix: keyPrefix,
    p_key_hash: keyHash,
  });

  if (error) {
    // Most likely cause: migration 064 hasn't been applied to this database
    // yet (function or table missing). Fail open — never block sign-in or
    // the dashboard over a missing optional feature.
    console.error("[POST /api/keys/bootstrap] rpc error:", error.message);
    return noStore({ issued: false, reason: "unavailable" });
  }

  const result = Array.isArray(data) ? data[0] : data;
  if (!result?.issued) {
    // "already_issued" means an automatic key exists from an earlier visit
    // (FirstKeyPanel can offer Replace). Look up its prefix for display —
    // never the hash, never anything that could reconstruct the raw key.
    if (result?.reason === "already_issued" && result.key_id) {
      const { data: existing } = await svc
        .from("api_keys")
        .select("key_prefix")
        .eq("id", result.key_id)
        .maybeSingle();
      return noStore({
        issued: false,
        reason: "already_issued",
        key_prefix: existing?.key_prefix ?? null,
      });
    }
    return noStore({ issued: false, reason: result?.reason ?? "ineligible" });
  }

  // raw_key is returned exactly once — the caller must show it immediately.
  return noStore({
    issued: true,
    raw_key: rawKey,
    id: result.key_id,
    name: KEY_NAME,
    key_prefix: keyPrefix,
    created_at: result.created_at,
  });
}
