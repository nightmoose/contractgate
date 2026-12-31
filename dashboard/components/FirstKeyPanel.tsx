"use client";

/**
 * FirstKeyPanel — auto-issues a new user's first API key on their first
 * authenticated dashboard view and shows it exactly once, with a copyable
 * terminal script that deploys a starter contract and makes one validation
 * call against the same API the dashboard itself talks to.
 *
 * Mounted once from ClientOrgProvider (root layout), so it runs regardless
 * of which page an auth redirect (including a preserved `next` path) lands
 * the user on. Gated to skip: demo mode, logged-out visitors, /auth pages,
 * and anyone who isn't the owner of their primary org — non-owners (e.g. an
 * invited member) and sandbox/demo sessions can never be eligible, so there
 * is no point calling the bootstrap endpoint for them.
 *
 * POST /api/keys/bootstrap is the source of truth for eligibility (migration
 * 064's bootstrap_signup_key, re-checked server-side under an advisory
 * lock); this component only decides whether to ask and how to render the
 * answer. It is safe to call repeatedly — a second call for an org that
 * already has an automatic key just returns `{ issued: false, reason:
 * "already_issued" }` and nothing new is shown.
 */

import { useEffect, useRef, useState } from "react";
import { usePathname } from "next/navigation";
import { DEMO_MODE } from "@/lib/demo";
import { useOrg } from "@/lib/org";
import { useBrand } from "@/components/BrandProvider";
import { useVisitorAuthed } from "@/components/VisitorSession";
import { buildFirstKeyScript, resolveScriptApiBase } from "@/lib/first-key-script";

type PanelState =
  | { kind: "hidden" }
  | { kind: "issued"; rawKey: string; keyPrefix: string }
  | { kind: "already"; keyPrefix: string | null };

function dismissedStorageKey(orgId: string): string {
  return `cg_first_key_ack_${orgId}`;
}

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

export default function FirstKeyPanel() {
  const pathname = usePathname() || "/";
  const authed = useVisitorAuthed();
  const { org, loading: orgLoading } = useOrg();
  const brand = useBrand();

  const [state, setState] = useState<PanelState>({ kind: "hidden" });
  const [replacing, setReplacing] = useState(false);
  const attemptedForOrg = useRef<string | null>(null);

  const onAuthPage = pathname.startsWith("/auth");
  const eligibleToAsk =
    !DEMO_MODE && !onAuthPage && authed !== false && !orgLoading && org?.role === "owner";

  useEffect(() => {
    if (!eligibleToAsk || !org) return;
    if (attemptedForOrg.current === org.org_id) return;
    attemptedForOrg.current = org.org_id;

    if (typeof window !== "undefined" && window.sessionStorage.getItem(dismissedStorageKey(org.org_id))) {
      return;
    }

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
        } else if (data.reason === "already_issued") {
          setState({ kind: "already", keyPrefix: data.key_prefix ?? null });
        }
        // Every other reason (not_owner, sandbox_org, before_rollout,
        // org_has_keys, feature_disabled, unavailable, ...) stays hidden.
      } catch {
        // Network error — stay hidden. Account page remains the fallback.
      }
    })();
  }, [eligibleToAsk, org]);

  async function handleReplace() {
    if (!org) return;
    if (!window.confirm("Replace your starter key? The current one stops working within 60 seconds.")) {
      return;
    }
    setReplacing(true);
    try {
      const res = await fetch("/api/keys/bootstrap", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ replace: true }),
      });
      const data = await res.json();
      if (data.issued) {
        setState({ kind: "issued", rawKey: data.raw_key, keyPrefix: data.key_prefix });
      }
    } catch {
      // Leave the "already shown" banner up — the Account page can still revoke/recreate.
    } finally {
      setReplacing(false);
    }
  }

  function dismissAlready() {
    if (org && typeof window !== "undefined") {
      window.sessionStorage.setItem(dismissedStorageKey(org.org_id), "1");
    }
    setState({ kind: "hidden" });
  }

  if (state.kind === "hidden") return null;

  if (state.kind === "already") {
    return (
      <div className="fixed bottom-4 right-4 z-50 w-full max-w-sm bg-[#0f1117] border border-[#1f2937] rounded-xl shadow-2xl p-4">
        <div className="flex items-start justify-between gap-3">
          <div>
            <p className="text-sm font-medium text-slate-200">Your first key was already shown</p>
            <p className="text-xs text-slate-500 mt-1">
              {state.keyPrefix ? <>Starts with <code className="text-slate-400">{state.keyPrefix}</code>. </> : null}
              It can only be displayed once. Find it in Account, or replace it.
            </p>
          </div>
          <button
            onClick={dismissAlready}
            className="text-slate-500 hover:text-slate-300 text-lg leading-none"
            aria-label="Dismiss"
          >
            ×
          </button>
        </div>
        <div className="mt-3 flex items-center gap-3">
          <button
            onClick={handleReplace}
            disabled={replacing}
            className="text-xs px-3 py-1.5 rounded bg-[#1f2937] hover:bg-[#374151] text-slate-200 font-medium disabled:opacity-50"
          >
            {replacing ? "Replacing…" : "Replace this key"}
          </button>
          <a href="/account" className="text-xs text-slate-500 hover:text-slate-300">
            Go to Account →
          </a>
        </div>
      </div>
    );
  }

  const apiBase = resolveScriptApiBase(process.env.NEXT_PUBLIC_API_URL);
  const script = buildFirstKeyScript({ apiBase, brand, rawKey: state.rawKey });
  const productName = brand === "aisg" ? "AISchemaGate" : "DataContractGate";

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="w-full max-w-2xl bg-[#0f1117] border border-[#1f2937] rounded-2xl shadow-2xl overflow-hidden">
        <div className="flex items-start justify-between px-6 py-4 border-b border-[#1f2937]">
          <div>
            <h2 className="text-base font-semibold text-slate-100">Your {productName} API key is ready</h2>
            <p className="text-xs text-slate-500 mt-0.5">
              Copy it now — this is the only time it will be shown.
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
            Run this in a terminal you trust — the key stays in your shell history. Manage or
            revoke it any time from Account.
          </p>
        </div>
      </div>
    </div>
  );
}
