"use client";

/**
 * FirstKeyPanel — auto-issues a new user's first API key on their first
 * authenticated dashboard view and shows it exactly once, with a copyable
 * terminal script that deploys a starter contract and makes one validation
 * call against the same API the dashboard itself talks to.
 *
 * Mounted once from ClientOrgProvider (root layout), so it runs regardless
 * of which page an auth redirect (including a preserved `next` path) lands
 * the user on. The root layout itself never remounts on a client-side
 * navigation, so this component tracks sign-in/out itself instead of
 * trusting only the layout's one-time VisitorSession value:
 *   - /auth/login signs in via this same browser's Supabase client
 *     (signInWithPassword), which fires onAuthStateChange directly.
 *   - /auth/confirm verifies the token in a server action and redirects;
 *     the session cookie changes without this client ever calling an auth
 *     method, so onAuthStateChange alone would miss it. Re-checking
 *     getUser() on every navigation (pathname change) catches that case.
 * Once a signed-in user id is known, the actual eligibility-check-and-render
 * logic lives in a child keyed on that id, so a sign-out or a switch to a
 * different user remounts it: useOrg()/useBrand() resolve fresh instead of
 * carrying over whoever was signed in when the layout first mounted, and
 * any previously displayed key is cleared along with the remount.
 *
 * Gated to skip: demo mode, logged-out visitors, /auth pages, and anyone
 * who isn't the owner of their primary org — non-owners (e.g. an invited
 * member) can never be eligible, so there is no point calling the bootstrap
 * endpoint for them.
 *
 * POST /api/keys/bootstrap is the source of truth for eligibility (migration
 * 064's bootstrap_signup_key, re-checked server-side under an advisory
 * lock); this component only decides whether to ask and how to render the
 * answer. It is safe to call repeatedly — a second call for an org that
 * already has an automatic key just returns `{ issued: false, reason:
 * "already_issued" }` and nothing is shown here; a user who missed the
 * one-time reveal recovers it from Account instead (see app/account/page.tsx).
 */

import { useEffect, useRef, useState } from "react";
import { usePathname } from "next/navigation";
import { DEMO_MODE } from "@/lib/demo";
import { useOrg } from "@/lib/org";
import { useBrand } from "@/components/BrandProvider";
import { createClient } from "@/lib/supabase/client";
import { buildFirstKeyScript, resolveScriptApiBase } from "@/lib/first-key-script";

type PanelState = { kind: "hidden" } | { kind: "issued"; rawKey: string; keyPrefix: string };

function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      onClick={() => {
        navigator.clipboard.writeText(text);
        setCopied(true);
        setTimeout(() => setCopied(false), 2000);
      }}
      className="text-xs text-slate-500 hover:text-green-400 transition-colors whitespace-nowrap"
    >
      {copied ? "✓ Copied" : label}
    </button>
  );
}

/**
 * The live signed-in user id, from Supabase's own auth state rather than the
 * root layout's one-time render. undefined = not resolved yet, null = signed
 * out. Re-subscribes (and re-checks getUser()) on every navigation so a
 * session established server-side (email confirm) is picked up even though
 * this client never called an auth method for it.
 */
function useLiveAuthUserId(): string | null | undefined {
  const pathname = usePathname();
  const [userId, setUserId] = useState<string | null | undefined>(undefined);

  useEffect(() => {
    const supabase = createClient();
    let cancelled = false;

    supabase.auth.getUser().then(({ data: { user } }) => {
      if (!cancelled) setUserId(user?.id ?? null);
    });

    const {
      data: { subscription },
    } = supabase.auth.onAuthStateChange((_event, session) => {
      setUserId(session?.user?.id ?? null);
    });

    return () => {
      cancelled = true;
      subscription.unsubscribe();
    };
  }, [pathname]);

  return userId;
}

export default function FirstKeyPanel() {
  const userId = useLiveAuthUserId();
  if (DEMO_MODE || !userId) return null;
  // Keyed on the signed-in user: a sign-out unmounts this (clearing any
  // displayed key) and a different user mounts a fresh instance that
  // resolves its own org/brand instead of a stale one.
  return <FirstKeyPanelForUser key={userId} />;
}

function FirstKeyPanelForUser() {
  const pathname = usePathname() || "/";
  const { org, loading: orgLoading } = useOrg();
  const brand = useBrand();

  const [state, setState] = useState<PanelState>({ kind: "hidden" });
  const attemptedForOrg = useRef<string | null>(null);

  const onAuthPage = pathname.startsWith("/auth");
  const eligibleToAsk = !onAuthPage && !orgLoading && org?.role === "owner";

  useEffect(() => {
    if (!eligibleToAsk || !org) return;
    if (attemptedForOrg.current === org.org_id) return;
    attemptedForOrg.current = org.org_id;

    (async () => {
      try {
        const res = await fetch("/api/keys/bootstrap", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({}),
        });
        const data = await res.json();
        if (data.issued) {
          setState({ kind: "issued", rawKey: data.raw_key, keyPrefix: data.key_prefix });
        }
        // Every other reason (already_issued, not_owner, sandbox_org,
        // before_rollout, org_has_keys, feature_disabled, unavailable, ...)
        // stays hidden. Account's "Missed your starter key?" is the recovery
        // path for already_issued.
      } catch {
        // Network error, stay hidden. Account page remains the fallback.
      }
    })();
  }, [eligibleToAsk, org]);

  if (state.kind === "hidden") return null;

  const apiBase = resolveScriptApiBase(process.env.NEXT_PUBLIC_API_URL);
  const script = buildFirstKeyScript({ apiBase, brand, rawKey: state.rawKey });
  const productName = brand === "aisg" ? "AISchemaGate" : "DataContractGate";

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="first-key-panel-title"
        className="w-full max-w-2xl max-h-[90vh] overflow-y-auto bg-[#0f1117] border border-[#1f2937] rounded-2xl shadow-2xl"
      >
        <div className="flex items-start justify-between px-6 py-4 border-b border-[#1f2937]">
          <div>
            <h2 id="first-key-panel-title" className="text-base font-semibold text-slate-100">
              Your {productName} API key is ready
            </h2>
            <p className="text-xs text-slate-500 mt-0.5">
              Copy it now, this is the only time it will be shown.
            </p>
          </div>
          <button
            onClick={() => setState({ kind: "hidden" })}
            className="text-slate-500 hover:text-slate-300 text-xl leading-none"
            aria-label="Close"
          >
            ×
          </button>
        </div>

        <div className="p-6 space-y-4">
          <div className="flex items-center gap-2 bg-[#0a0d12] border border-[#374151] rounded-lg px-4 py-3">
            <code className="text-green-400 text-sm font-mono flex-1 break-all">{state.rawKey}</code>
            <CopyButton text={state.rawKey} label="Copy key" />
          </div>

          <div>
            <div className="flex items-center justify-between mb-1.5">
              <p className="text-xs font-medium text-slate-400">
                Deploy a starter contract and make one validation call
              </p>
              <CopyButton text={script} label="Copy script" />
            </div>
            <pre className="bg-[#0a0d12] border border-[#1f2937] rounded-lg p-4 text-xs text-slate-300 font-mono overflow-x-auto whitespace-pre">
              {script}
            </pre>
          </div>

          <p className="text-[11px] text-slate-600">
            Run this in a terminal you trust, the key stays in your shell history. Manage or
            revoke it any time from Account.
          </p>
        </div>
      </div>
    </div>
  );
}
