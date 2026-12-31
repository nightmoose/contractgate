"use client";

import { useState, useEffect, useCallback } from "react";
import { createClient } from "@/lib/supabase/client";
import { useOrg, planDisplayName, isFreePlan, paidPlansPhrase } from "@/lib/org";
import { useSelfHosted } from "@/lib/use-paid-features";
import { useBrand } from "@/components/BrandProvider";
import { useRouter } from "next/navigation";
import type { User } from "@supabase/supabase-js";
import AuthGate from "@/components/AuthGate";
import { HelpTarget } from "@/components/help/HelpTarget";
import { DEMO_MODE } from "@/lib/demo";
import DemoFeatureUnavailable from "@/components/DemoFeatureUnavailable";
import UsageWidget from "@/components/UsageWidget";
import ProfileSecurity from "@/components/account/ProfileSecurity";
import OrgIdCard from "@/components/account/OrgIdCard";
import { getPayloadStorage, setPayloadStorage } from "@/lib/api";
import type { PayloadStorageStatus } from "@/lib/api";
import { STARTER_KEY_NAME } from "@/lib/api-key-issuance";
import { buildFirstKeyScript, resolveScriptApiBase } from "@/lib/first-key-script";

// RFC-056: API key issuance and revocation now go through /api/keys (server-side).
// The browser no longer generates or hashes keys; the raw key is returned once
// from POST /api/keys and must be shown to the user immediately.

// ── Types ─────────────────────────────────────────────────────────────────────
interface ApiKey {
  id: string;
  name: string;
  key_prefix: string;
  created_at: string;
  last_used_at: string | null;
  revoked_at: string | null;
  is_active: boolean;
}

interface OrgMember {
  user_id: string;
  /** Resolved server-side via /api/org/members (auth.users is not in public schema). */
  email: string | null;
  role: "owner" | "admin" | "member";
  joined_at: string;
}

interface OrgInvite {
  id: string;
  email: string;
  role: "admin" | "member";
  expires_at: string;
  created_at: string;
}

// ── Helpers ───────────────────────────────────────────────────────────────────
function formatDate(iso: string | null): string {
  if (!iso) return "Never";
  return new Date(iso).toLocaleDateString("en-US", {
    month: "short", day: "numeric", year: "numeric",
  });
}

function CopyButton({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      onClick={() => { navigator.clipboard.writeText(text); setCopied(true); setTimeout(() => setCopied(false), 2000); }}
      className="ml-2 text-xs text-slate-500 hover:text-green-400 transition-colors"
    >
      {copied ? "✓ Copied" : "Copy"}
    </button>
  );
}

// ── Page ──────────────────────────────────────────────────────────────────────
function AccountContent() {
  const router = useRouter();
  const supabase = createClient();
  const { org } = useOrg();
  const selfHosted = useSelfHosted();
  const brand = useBrand();
  const aisg = brand === "aisg";

  const [user, setUser] = useState<User | null>(null);
  const [keys, setKeys] = useState<ApiKey[]>([]);
  const [loading, setLoading] = useState(true);

  // New key creation state
  const [showNewKeyForm, setShowNewKeyForm] = useState(false);
  const [newKeyName, setNewKeyName] = useState("");
  const [creating, setCreating] = useState(false);
  const [createdKey, setCreatedKey] = useState<string | null>(null);

  // Revocation state
  const [revoking, setRevoking] = useState<string | null>(null);

  // Starter key (RFC-124 signup key bootstrap) fallback replacement state,
  // for a user who missed FirstKeyPanel's one-time reveal entirely.
  const [replacingStarterKey, setReplacingStarterKey] = useState(false);
  const [starterKeyError, setStarterKeyError] = useState<string | null>(null);
  const [starterKeyResult, setStarterKeyResult] = useState<string | null>(null);

  // RFC-085: per-member role change / remove state (owner/admin only).
  const [memberActionError, setMemberActionError] = useState<string | null>(null);
  const [changingRole, setChangingRole] = useState<string | null>(null);
  const [removingMember, setRemovingMember] = useState<string | null>(null);

  // GitHub integration state
  interface GitHubConfig {
    id?: string;
    repo: string;
    path_prefix: string;
    branch: string;
    has_token: boolean;
  }
  const [ghConfig, setGhConfig] = useState<GitHubConfig | null>(null);
  const [ghLoadError, setGhLoadError] = useState<string | null>(null);
  const [ghRepo, setGhRepo] = useState("");
  const [ghPrefix, setGhPrefix] = useState("contracts/");
  const [ghBranch, setGhBranch] = useState("main");
  const [ghToken, setGhToken] = useState("");
  const [ghSaving, setGhSaving] = useState(false);
  const [ghSaveError, setGhSaveError] = useState<string | null>(null);
  const [ghSaveOk, setGhSaveOk] = useState(false);
  const [ghDeleting, setGhDeleting] = useState(false);

  // Org members + invites state
  const [members, setMembers] = useState<OrgMember[]>([]);
  const [invites, setInvites] = useState<OrgInvite[]>([]);
  const [showInviteForm, setShowInviteForm] = useState(false);
  const [inviteEmail, setInviteEmail] = useState("");
  const [inviteRole, setInviteRole] = useState<"admin" | "member">("member");
  const [inviting, setInviting] = useState(false);
  const [inviteError, setInviteError] = useState<string | null>(null);
  const [inviteSent, setInviteSent] = useState<string | null>(null);
  const [revokingInvite, setRevokingInvite] = useState<string | null>(null);

  const loadGitHubConfig = useCallback(async () => {
    setGhLoadError(null);
    try {
      const res = await fetch("/api/github/config");
      if (!res.ok) { setGhLoadError("Failed to load GitHub config"); return; }
      const data = await res.json();
      if (data) {
        setGhConfig(data);
        setGhRepo(data.repo ?? "");
        setGhPrefix(data.path_prefix ?? "contracts/");
        setGhBranch(data.branch ?? "main");
      } else {
        setGhConfig(null);
      }
    } catch {
      setGhLoadError("Failed to load GitHub config");
    }
  }, []);

  const loadKeys = useCallback(async () => {
    const { data, error } = await supabase
      .from("api_keys")
      .select("id, name, key_prefix, created_at, last_used_at, revoked_at, is_active")
      .order("created_at", { ascending: false });
    if (!error && data) setKeys(data);
  }, [supabase]);

  useEffect(() => {
    supabase.auth.getUser().then(({ data: { user } }) => {
      if (!user) { router.push("/auth/login"); return; }
      setUser(user);
      Promise.all([loadKeys(), loadGitHubConfig()]).finally(() => setLoading(false));
    });
  }, [supabase, router, loadKeys, loadGitHubConfig]);

  // RFC-056: key creation goes through POST /api/keys (server-side).
  // The route generates the raw key, hashes it, and inserts via service role.
  // The raw key is returned exactly once and must never be stored client-side.
  async function handleCreateKey(e: React.FormEvent) {
    e.preventDefault();
    if (!newKeyName.trim() || !user) return;
    setCreating(true);

    try {
      const res = await fetch("/api/keys", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: newKeyName.trim() }),
      });

      const data = await res.json();
      if (!res.ok) {
        console.error("Failed to create key:", data.error ?? res.status);
        return;
      }

      // raw_key is returned exactly once — surface it to the user immediately.
      setCreatedKey(data.raw_key as string);
      setNewKeyName("");
      setShowNewKeyForm(false);
      await loadKeys();
    } catch (err) {
      console.error("Failed to create key:", err);
    } finally {
      setCreating(false);
    }
  }

  // RFC-056: revocation goes through DELETE /api/keys (server-side, service role).
  async function handleRevoke(keyId: string) {
    if (!confirm("Revoke this API key? Any connector using it will stop authenticating within 60 seconds.")) return;
    setRevoking(keyId);
    try {
      const res = await fetch("/api/keys", {
        method: "DELETE",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ id: keyId }),
      });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        console.error("Failed to revoke key:", data.error ?? res.status);
      }
    } catch (err) {
      console.error("Failed to revoke key:", err);
    }
    await loadKeys();
    setRevoking(null);
  }

  // RFC-124: fallback for a user who missed FirstKeyPanel's one-time reveal
  // of their automatically issued starter key entirely (closed the tab,
  // dismissed it unread, or never saw it render). Goes through the same
  // atomic replace path FirstKeyPanel's "Replace this key" button uses.
  async function handleReplaceStarterKey() {
    if (!confirm("Replace your starter key? If one was issued automatically, it stops working within 60 seconds.")) return;
    setReplacingStarterKey(true);
    setStarterKeyError(null);
    try {
      const res = await fetch("/api/keys/bootstrap", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ replace: true }),
      });
      const data = await res.json();
      if (data.issued) {
        setStarterKeyResult(data.raw_key as string);
        await loadKeys();
      } else if (data.reason === "no_prior_key") {
        setStarterKeyError("No automatic starter key was issued for this account, use + New key instead.");
      } else {
        setStarterKeyError("Could not replace the starter key right now.");
      }
    } catch {
      setStarterKeyError("Network error, please try again");
    } finally {
      setReplacingStarterKey(false);
    }
  }

  // Load org members and pending invites when org is resolved.
  const loadOrgData = useCallback(async (orgId: string) => {
    // Members are fetched via the server route so we can join auth.users.email.
    // Invites stay on the client (RLS lets owners/admins read them directly).
    const [membersRes, { data: invitesData }] = await Promise.all([
      fetch(`/api/org/members?org_id=${encodeURIComponent(orgId)}`).then((r) =>
        r.ok ? (r.json() as Promise<{ members: OrgMember[] }>) : { members: [] }
      ),
      supabase
        .from("org_invites")
        .select("id, email, role, expires_at, created_at")
        .eq("org_id", orgId)
        .is("accepted_at", null)
        .is("revoked_at", null)
        .gt("expires_at", new Date().toISOString())
        .order("created_at", { ascending: false }),
    ]);
    setMembers(membersRes.members ?? []);
    if (invitesData) setInvites(invitesData as OrgInvite[]);
  }, [supabase]);

  useEffect(() => {
    if (org?.org_id) loadOrgData(org.org_id);
  }, [org?.org_id, loadOrgData]);

  async function handleSendInvite(e: React.FormEvent) {
    e.preventDefault();
    if (!inviteEmail.trim() || !org || !user) return;
    setInviting(true);
    setInviteError(null);
    setInviteSent(null);
    try {
      const token = crypto.randomUUID();
      const { error } = await supabase.from("org_invites").insert({
        org_id: org.org_id,
        email: inviteEmail.trim().toLowerCase(),
        role: inviteRole,
        invited_by: user.id,
        token,
      });
      if (error) throw error;
      setInviteSent(inviteEmail.trim());
      setInviteEmail("");
      setShowInviteForm(false);
      await loadOrgData(org.org_id);
    } catch (err: unknown) {
      setInviteError(err instanceof Error ? err.message : "Failed to send invite");
    } finally {
      setInviting(false);
    }
  }

  async function handleRevokeInvite(inviteId: string) {
    if (!org) return;
    if (!confirm("Revoke this invite? The link will stop working immediately.")) return;
    setRevokingInvite(inviteId);
    await supabase
      .from("org_invites")
      .update({ revoked_at: new Date().toISOString() })
      .eq("id", inviteId);
    await loadOrgData(org.org_id);
    setRevokingInvite(null);
  }

  // RFC-085: change a member's role via PATCH /api/org/members.
  async function handleChangeRole(userId: string, role: "owner" | "admin" | "member") {
    if (!org) return;
    setChangingRole(userId);
    setMemberActionError(null);
    try {
      const res = await fetch("/api/org/members", {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ org_id: org.org_id, user_id: userId, role }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        setMemberActionError(data.error ?? "Failed to change role");
        return;
      }
      await loadOrgData(org.org_id);
    } catch {
      setMemberActionError("Network error — please try again");
    } finally {
      setChangingRole(null);
    }
  }

  // RFC-085: soft-remove a member via DELETE /api/org/members.
  async function handleRemoveMember(userId: string, email: string | null) {
    if (!org) return;
    if (!confirm(`Remove ${email ?? "this member"} from the org? They will lose access immediately.`)) return;
    setRemovingMember(userId);
    setMemberActionError(null);
    try {
      const res = await fetch("/api/org/members", {
        method: "DELETE",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ org_id: org.org_id, user_id: userId }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        setMemberActionError(data.error ?? "Failed to remove member");
        return;
      }
      await loadOrgData(org.org_id);
    } catch {
      setMemberActionError("Network error — please try again");
    } finally {
      setRemovingMember(null);
    }
  }

  async function handleSaveGitHubConfig(e: React.FormEvent) {
    e.preventDefault();
    setGhSaving(true);
    setGhSaveError(null);
    setGhSaveOk(false);
    try {
      const body: Record<string, string> = {
        repo: ghRepo.trim(),
        path_prefix: ghPrefix.trim(),
        branch: ghBranch.trim() || "main",
      };
      if (ghToken.trim()) body.github_token = ghToken.trim();
      const res = await fetch("/api/github/config", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const data = await res.json();
      if (!res.ok) {
        setGhSaveError(data.error ?? "Failed to save");
      } else {
        setGhConfig(data);
        setGhToken(""); // clear — token is never returned
        setGhSaveOk(true);
        setTimeout(() => setGhSaveOk(false), 3000);
      }
    } catch {
      setGhSaveError("Network error — please try again");
    } finally {
      setGhSaving(false);
    }
  }

  async function handleDeleteGitHubConfig() {
    if (!confirm("Remove GitHub integration? Contracts will no longer sync to GitHub.")) return;
    setGhDeleting(true);
    try {
      await fetch("/api/github/config", { method: "DELETE" });
      setGhConfig(null);
      setGhRepo(""); setGhPrefix("contracts/"); setGhBranch("main"); setGhToken("");
    } finally {
      setGhDeleting(false);
    }
  }

  async function handleSignOut() {
    await supabase.auth.signOut();
    // Hard navigation: a client push left the signed-out tab on /account
    // rendering the AuthGate sample (tester polish round).
    window.location.assign("/auth/login");
  }

  if (loading) {
    return (
      <div className="flex items-center justify-center h-64">
        <div className="text-slate-500 text-sm animate-pulse">Loading account…</div>
      </div>
    );
  }

  const activeKeys = keys.filter((k) => k.is_active);
  const revokedKeys = keys.filter((k) => !k.is_active);

  // RFC-124: an automatically issued key always carries this exact name, so
  // its presence (active or already revoked) stands in for "this org went
  // through signup key bootstrap" without a second request to check.
  const hasStarterKey = keys.some((k) => k.name === STARTER_KEY_NAME);
  const starterKeyScript = starterKeyResult
    ? buildFirstKeyScript({
        apiBase: resolveScriptApiBase(process.env.NEXT_PUBLIC_API_URL),
        brand,
        rawKey: starterKeyResult,
      })
    : "";

  // RFC-085: management controls (invite, revoke, change-role, remove) render
  // only for owner/admin. A plain member sees a read-only roster.
  const canManage = org?.role === "owner" || org?.role === "admin";

  return (
    <div className="max-w-2xl mx-auto py-10 px-4">
      {/* Header */}
      <div className="flex items-start justify-between mb-8">
        <div>
          <HelpTarget id="page.account">
            <h1 className="text-2xl font-bold text-slate-100">Account</h1>
          </HelpTarget>
          <p className="text-slate-500 text-sm mt-1">{user?.email}</p>
          {org && (
            <p className="text-xs text-slate-600 mt-1 flex items-center gap-1.5">
              <span className="inline-block w-1.5 h-1.5 rounded-full bg-green-500" />
              <span className="font-mono text-slate-500">{org.org_name}</span>
              <span className="text-slate-700">·</span>
              <span className="text-slate-600 capitalize">{org.role}</span>
              <span className="text-slate-700">·</span>
              <code className="font-mono text-slate-500 select-all" title="Organization ID">{org.org_id}</code>
              <button
                type="button"
                onClick={() => navigator.clipboard.writeText(org.org_id).catch(() => undefined)}
                className="text-[10px] px-1.5 py-0.5 rounded bg-[#1f2937] hover:bg-[#374151] text-slate-400"
                title="Copy organization ID"
              >
                Copy ID
              </button>
            </p>
          )}
        </div>
        <button
          onClick={handleSignOut}
          className="text-sm text-slate-500 hover:text-slate-300 transition-colors"
        >
          Sign out
        </button>
      </div>

      {/* Billing / Stripe status */}
      {org && (
        <div className="bg-[#111827] border border-[#1f2937] rounded-2xl p-6 mb-8">
          <div className="flex items-center justify-between mb-3">
            <div>
              <HelpTarget id="account.billing">
                <div className="text-sm font-semibold text-slate-200">Billing</div>
              </HelpTarget>
              <div className="text-xs text-slate-500">
                Plan: <span className="font-medium text-slate-300">{planDisplayName(org.plan)}</span>
                {planStatusLabel(org.plan, org.plan_status) && (
                  <span className="ml-1 text-slate-400">({planStatusLabel(org.plan, org.plan_status)})</span>
                )}
              </div>
            </div>
            {selfHosted === true ? (
              <span className="text-xs text-slate-400">Paid features included</span>
            ) : isFreePlan(org.plan) ? (
              <a href="/pricing" className="text-xs px-3 py-1 rounded bg-green-600 hover:bg-green-500 text-white font-medium">Upgrade</a>
            ) : (
              <button
                onClick={async () => {
                  // Open the tab synchronously inside the click gesture; browsers
                  // block window.open() after an await (gesture context is lost),
                  // so we grab the tab now and set its URL once the portal responds.
                  const portalTab = window.open('', '_blank', 'noopener');
                  try {
                    const res = await fetch('/api/stripe/portal', { method: 'POST' });
                    const data = await res.json();
                    if (data.url) {
                      if (portalTab) portalTab.location.href = data.url;
                      else window.open(data.url, '_blank', 'noopener'); // popup blocked: retry
                    } else {
                      portalTab?.close();
                      alert(data.error || 'Could not open billing portal');
                    }
                  } catch {
                    portalTab?.close();
                    alert('Failed to open Stripe portal');
                  }
                }}
                className="text-xs px-3 py-1 rounded bg-[#1f2937] hover:bg-[#374151] text-slate-200 font-medium"
              >
                Manage subscription →
              </button>
            )}
          </div>
          {!isFreePlan(org.plan) && !isComplimentary(org.plan, org.plan_status) && <SubscriptionDetails />}
          <p className="text-[11px] text-slate-500">
            Self-serve upgrades use Stripe Checkout (in-app from the pricing page).
          </p>
        </div>
      )}

      <OrgIdCard orgId={org?.org_id} />

      <ProfileSecurity user={user} />

      {/* Per-org monthly usage (RFC-083) */}
      {org && <UsageWidget />}

      {/* Event payload storage (RFC-086) — owner/admin only */}
      {org && canManage && <EventPayloadStorageSection />}

      {/* Newly created key banner — shown once, then dismissed */}
      {createdKey && (
        <div className="mb-6 bg-green-900/20 border border-green-700/40 rounded-xl p-5">
          <div className="flex items-start justify-between">
            <div>
              <p className="text-sm font-semibold text-green-400 mb-1">
                ✓ API key created — copy it now
              </p>
              <p className="text-xs text-slate-500 mb-3">
                This is the only time this key will be shown. Store it in a secrets manager or password vault.
              </p>
            </div>
            <button
              onClick={() => setCreatedKey(null)}
              className="text-slate-500 hover:text-slate-300 text-lg leading-none ml-4"
            >
              ×
            </button>
          </div>
          <div className="flex items-center gap-2 bg-[#0a0d12] border border-[#374151] rounded-lg px-4 py-3">
            <code className="text-green-400 text-sm font-mono flex-1 break-all">{createdKey}</code>
            <CopyButton text={createdKey} />
          </div>
        </div>
      )}

      {/* API Keys section */}
      <section>
        <div className="flex items-center justify-between mb-4">
          <div>
            <HelpTarget id="account.api-keys">
              <h2 className="text-lg font-semibold text-slate-100">API Keys</h2>
            </HelpTarget>
            <p className="text-xs text-slate-500 mt-0.5">
              {aisg ? (
                <>
                  Pass as <code className="text-slate-400">api_key=</code> to
                  the <code className="text-slate-400">LLMGate</code> SDK, or as
                  the <code className="text-slate-400">x-api-key</code> header
                  on <code className="text-slate-400">/egress/&#123;contract_id&#125;</code>.
                </>
              ) : (
                <>
                  Use these in your Kafka connector config as{" "}
                  <code className="text-slate-400">contractgate.api.key</code>.
                </>
              )}
            </p>
          </div>
          {!showNewKeyForm && (
            <button
              onClick={() => setShowNewKeyForm(true)}
              className="text-sm bg-green-600 hover:bg-green-500 text-white rounded-lg px-4 py-2 transition-colors"
            >
              + New key
            </button>
          )}
        </div>

        {/* RFC-124: recovery for a missed one-time reveal, shown only when
            this org actually went through signup key bootstrap. */}
        {hasStarterKey && (
          starterKeyResult ? (
            <div className="mb-6 bg-green-900/20 border border-green-700/40 rounded-xl p-5">
              <div className="flex items-start justify-between">
                <div>
                  <p className="text-sm font-semibold text-green-400 mb-1">
                    Starter key replaced, copy it now
                  </p>
                  <p className="text-xs text-slate-500 mb-3">
                    This is the only time this key will be shown.
                  </p>
                </div>
                <button
                  onClick={() => setStarterKeyResult(null)}
                  className="text-slate-500 hover:text-slate-300 text-lg leading-none ml-4"
                >
                  ×
                </button>
              </div>
              <div className="flex items-center gap-2 bg-[#0a0d12] border border-[#374151] rounded-lg px-4 py-3">
                <code className="text-green-400 text-sm font-mono flex-1 break-all">{starterKeyResult}</code>
                <CopyButton text={starterKeyResult} />
              </div>
              <div className="mt-4">
                <div className="flex items-center justify-between mb-1.5">
                  <p className="text-xs font-medium text-slate-400">
                    Deploy a starter contract and make one validation call
                  </p>
                  <CopyButton text={starterKeyScript} />
                </div>
                <pre className="bg-[#0a0d12] border border-[#1f2937] rounded-lg p-4 text-xs text-slate-300 font-mono overflow-x-auto whitespace-pre">
                  {starterKeyScript}
                </pre>
              </div>
            </div>
          ) : (
            <div className="mb-4 flex items-center gap-3">
              <button
                onClick={handleReplaceStarterKey}
                disabled={replacingStarterKey}
                className="text-xs text-slate-500 hover:text-slate-300 underline decoration-dotted disabled:opacity-50"
              >
                {replacingStarterKey ? "Checking…" : "Missed your starter key? Replace it"}
              </button>
              {starterKeyError && <p className="text-xs text-red-400">{starterKeyError}</p>}
            </div>
          )
        )}

        {/* New key form */}
        {showNewKeyForm && (
          <form
            onSubmit={handleCreateKey}
            className="mb-4 bg-[#111827] border border-[#1f2937] rounded-xl p-4 flex gap-3 items-end"
          >
            <div className="flex-1">
              <label className="block text-xs text-slate-400 mb-1.5">Key name</label>
              <input
                type="text"
                required
                autoFocus
                value={newKeyName}
                onChange={(e) => setNewKeyName(e.target.value)}
                placeholder="e.g. Production S3 connector"
                maxLength={80}
                className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors"
              />
            </div>
            <button
              type="submit"
              disabled={creating || !newKeyName.trim()}
              className="bg-green-600 hover:bg-green-500 disabled:opacity-50 text-white rounded-lg px-4 py-2 text-sm font-medium transition-colors whitespace-nowrap"
            >
              {creating ? "Creating…" : "Create"}
            </button>
            <button
              type="button"
              onClick={() => { setShowNewKeyForm(false); setNewKeyName(""); }}
              className="text-slate-500 hover:text-slate-300 text-sm px-2 py-2 transition-colors"
            >
              Cancel
            </button>
          </form>
        )}

        {/* Active keys */}
        {activeKeys.length === 0 && !showNewKeyForm ? (
          <div className="bg-[#111827] border border-[#1f2937] rounded-xl p-8 text-center">
            <p className="text-slate-500 text-sm mb-4">
              {aisg
                ? "No API keys yet. Create one to start validating LLM output with the LLMGate SDK."
                : "No API keys yet. Create one to start using the Kafka connector."}
            </p>
            <button
              onClick={() => setShowNewKeyForm(true)}
              className="text-sm bg-green-600 hover:bg-green-500 text-white rounded-lg px-4 py-2 transition-colors"
            >
              Create your first API key
            </button>
          </div>
        ) : (
          <div className="space-y-2">
            {activeKeys.map((key) => (
              <div
                key={key.id}
                className="bg-[#111827] border border-[#1f2937] rounded-xl px-4 py-3.5 flex items-center gap-4"
              >
                <div className="flex-1 min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-medium text-slate-200 truncate">{key.name}</span>
                    <span className="text-xs bg-green-900/30 text-green-400 border border-green-700/30 px-1.5 py-0.5 rounded">active</span>
                  </div>
                  <div className="flex items-center gap-4 mt-1 text-xs text-slate-600">
                    <span>
                      <code className="text-slate-500 font-mono">{key.key_prefix}…</code>
                    </span>
                    <span>Created {formatDate(key.created_at)}</span>
                    <span>Last used: {formatDate(key.last_used_at)}</span>
                  </div>
                </div>
                <button
                  onClick={() => handleRevoke(key.id)}
                  disabled={revoking === key.id}
                  className="text-xs text-slate-600 hover:text-red-400 disabled:opacity-40 transition-colors whitespace-nowrap"
                >
                  {revoking === key.id ? "Revoking…" : "Revoke"}
                </button>
              </div>
            ))}
          </div>
        )}

        {/* Revoked keys (collapsed) */}
        {revokedKeys.length > 0 && (
          <details className="mt-4">
            <summary className="text-xs text-slate-600 hover:text-slate-400 cursor-pointer select-none">
              {revokedKeys.length} revoked key{revokedKeys.length > 1 ? "s" : ""}
            </summary>
            <div className="mt-2 space-y-2">
              {revokedKeys.map((key) => (
                <div
                  key={key.id}
                  className="bg-[#0d1117] border border-[#1f2937] rounded-xl px-4 py-3 flex items-center gap-4 opacity-50"
                >
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="text-sm text-slate-400 line-through truncate">{key.name}</span>
                      <span className="text-xs text-red-500/60">revoked</span>
                    </div>
                    <div className="mt-0.5 text-xs text-slate-700">
                      <code className="font-mono">{key.key_prefix}…</code>
                      {" · "}Revoked {formatDate(key.revoked_at)}
                    </div>
                  </div>
                </div>
              ))}
            </div>
          </details>
        )}
      </section>

      {/* ── Org Members ─────────────────────────────────────────────────── */}
      {org && (
        <section className="mt-10">
          <div className="flex items-center justify-between mb-4">
            <div>
              <HelpTarget id="account.team">
                <h2 className="text-lg font-semibold text-slate-100">Team Members</h2>
              </HelpTarget>
              <p className="text-xs text-slate-500 mt-0.5">
                <span className="font-mono text-slate-400">{org.slug}</span>
                {" · "}
                {members.length} member{members.length !== 1 ? "s" : ""}
              </p>
            </div>
            {canManage && !showInviteForm && (
              <button
                onClick={() => { setShowInviteForm(true); setInviteSent(null); setInviteError(null); }}
                className="text-sm bg-indigo-600 hover:bg-indigo-500 text-white rounded-lg px-4 py-2 transition-colors"
              >
                + Invite member
              </button>
            )}
          </div>

          {/* Member action errors (role change / remove) — 403/409 surfaced inline */}
          {memberActionError && (
            <div className="mb-4 bg-red-900/20 border border-red-700/40 rounded-xl px-4 py-3 flex items-center justify-between">
              <p className="text-sm text-red-400">{memberActionError}</p>
              <button onClick={() => setMemberActionError(null)} className="text-slate-500 hover:text-slate-300 ml-4">×</button>
            </div>
          )}

          {/* Invite success flash */}
          {inviteSent && (
            <div className="mb-4 bg-green-900/20 border border-green-700/40 rounded-xl px-4 py-3 flex items-center justify-between">
              <p className="text-sm text-green-400">
                ✓ Invite sent to <strong>{inviteSent}</strong> — they&apos;ll receive a link to join.
              </p>
              <button onClick={() => setInviteSent(null)} className="text-slate-500 hover:text-slate-300 ml-4">×</button>
            </div>
          )}

          {/* Invite form */}
          {showInviteForm && (
            <form
              onSubmit={handleSendInvite}
              className="mb-4 bg-[#111827] border border-[#1f2937] rounded-xl p-4 space-y-3"
            >
              <p className="text-xs text-slate-400 font-medium uppercase tracking-wider">Invite by email</p>
              <div className="flex gap-3 items-end flex-wrap">
                <div className="flex-1 min-w-[200px]">
                  <label className="block text-xs text-slate-400 mb-1.5">Email address</label>
                  <input
                    type="email"
                    required
                    autoFocus
                    value={inviteEmail}
                    onChange={(e) => setInviteEmail(e.target.value)}
                    placeholder="colleague@company.com"
                    className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-indigo-600 focus:ring-1 focus:ring-indigo-600/50 transition-colors"
                  />
                </div>
                <div>
                  <label className="block text-xs text-slate-400 mb-1.5">Role</label>
                  <select
                    value={inviteRole}
                    onChange={(e) => setInviteRole(e.target.value as "admin" | "member")}
                    className="bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 focus:outline-none focus:border-indigo-600 transition-colors"
                  >
                    <option value="member">Member</option>
                    {org.role === "owner" && <option value="admin">Admin</option>}
                  </select>
                </div>
                <button
                  type="submit"
                  disabled={inviting || !inviteEmail.trim()}
                  className="bg-indigo-600 hover:bg-indigo-500 disabled:opacity-50 text-white rounded-lg px-4 py-2 text-sm font-medium transition-colors whitespace-nowrap"
                >
                  {inviting ? "Sending…" : "Send invite"}
                </button>
                <button
                  type="button"
                  onClick={() => { setShowInviteForm(false); setInviteEmail(""); setInviteError(null); }}
                  className="text-slate-500 hover:text-slate-300 text-sm px-2 py-2 transition-colors"
                >
                  Cancel
                </button>
              </div>
              {inviteError && (
                <p className="text-sm text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2">
                  {inviteError}
                </p>
              )}
            </form>
          )}

          {/* Member list */}
          <div className="space-y-2">
            {members.map((m) => {
              const isYou = m.user_id === user?.id;
              // Row actions never render on the current user's own row —
              // both as sane UX and belt-and-suspenders against a user
              // demoting/removing themselves out of the last-owner slot
              // (the authoritative guard is server-side, see lib/org/authz.ts).
              const showRowActions = canManage && !isYou;
              const isBusy = changingRole === m.user_id || removingMember === m.user_id;
              return (
                <div
                  key={m.user_id}
                  className="bg-[#111827] border border-[#1f2937] rounded-xl px-4 py-3 flex items-center gap-3"
                >
                  <div className="w-8 h-8 rounded-full bg-indigo-900/50 border border-indigo-700/30 flex items-center justify-center text-xs text-indigo-300 font-medium shrink-0">
                    {((isYou ? user?.email : m.email) ?? "?")[0]?.toUpperCase() ?? "?"}
                  </div>
                  <div className="flex-1 min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="text-sm text-slate-200 truncate">
                        {(isYou ? user?.email : m.email) ?? m.user_id}
                      </span>
                      {isYou && (
                        <span className="text-xs text-slate-600 bg-[#1f2937] px-1.5 py-0.5 rounded">You</span>
                      )}
                    </div>
                    <p className="text-xs text-slate-600 mt-0.5">
                      Joined {formatDate(m.joined_at)}
                    </p>
                  </div>

                  {showRowActions ? (
                    <>
                      <select
                        value={m.role}
                        disabled={isBusy || (m.role === "owner" && org.role !== "owner")}
                        onChange={(e) => handleChangeRole(m.user_id, e.target.value as "owner" | "admin" | "member")}
                        className="text-xs bg-[#0a0d12] border border-[#374151] rounded-lg px-2 py-1 text-slate-300 capitalize disabled:opacity-40 focus:outline-none focus:border-indigo-600"
                        title={m.role === "owner" && org.role !== "owner" ? "Only an owner can change another owner's role" : "Change role"}
                      >
                        <option value="member">Member</option>
                        <option value="admin">Admin</option>
                        {/* Owner option only offered when the actor is themselves an owner. */}
                        {(org.role === "owner" || m.role === "owner") && (
                          <option value="owner">Owner</option>
                        )}
                      </select>
                      <button
                        onClick={() => handleRemoveMember(m.user_id, m.email)}
                        disabled={isBusy || (m.role === "owner" && org.role !== "owner")}
                        className="text-xs text-slate-600 hover:text-red-400 disabled:opacity-40 transition-colors whitespace-nowrap"
                      >
                        {removingMember === m.user_id ? "Removing…" : "Remove"}
                      </button>
                    </>
                  ) : (
                    <span className={`text-xs px-2 py-0.5 rounded-full font-medium capitalize ${
                      m.role === "owner"
                        ? "bg-amber-900/30 text-amber-400"
                        : m.role === "admin"
                        ? "bg-indigo-900/30 text-indigo-400"
                        : "bg-slate-800 text-slate-400"
                    }`}>
                      {m.role}
                    </span>
                  )}
                </div>
              );
            })}
          </div>

          {/* Pending invites */}
          {invites.length > 0 && (
            <div className="mt-4">
              <p className="text-xs text-slate-500 uppercase tracking-wider mb-2">
                Pending invites ({invites.length})
              </p>
              <div className="space-y-2">
                {invites.map((inv) => (
                  <div
                    key={inv.id}
                    className="bg-[#0d1117] border border-[#1f2937] border-dashed rounded-xl px-4 py-3 flex items-center gap-3"
                  >
                    <div className="w-8 h-8 rounded-full bg-slate-800/50 border border-slate-700/30 flex items-center justify-center text-xs text-slate-500">
                      ✉
                    </div>
                    <div className="flex-1 min-w-0">
                      <p className="text-sm text-slate-300">{inv.email}</p>
                      <p className="text-xs text-slate-600 mt-0.5">
                        Expires {formatDate(inv.expires_at)}
                        {" · "}
                        <span className="capitalize">{inv.role}</span>
                      </p>
                    </div>
                    {(org.role === "owner" || org.role === "admin") && (
                      <button
                        onClick={() => handleRevokeInvite(inv.id)}
                        disabled={revokingInvite === inv.id}
                        className="text-xs text-slate-600 hover:text-red-400 disabled:opacity-40 transition-colors whitespace-nowrap"
                      >
                        {revokingInvite === inv.id ? "Revoking…" : "Revoke"}
                      </button>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}
        </section>
      )}

      {/* ── GitHub Integration ─────────────────────────────────────────────── */}
      <section className="mt-10">
        <div className="flex items-center justify-between mb-4">
          <div>
            <h2 className="text-base font-semibold text-slate-100 flex items-center gap-2">
              {/* GitHub mark */}
              <svg height="16" viewBox="0 0 16 16" width="16" fill="currentColor" className="text-slate-400" aria-hidden="true">
                <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
              </svg>
              GitHub Integration
            </h2>
            <p className="text-xs text-slate-500 mt-0.5">
              Sync contract YAML to a GitHub repo when you promote a version.
            </p>
          </div>
          {ghConfig && (
            <span className="text-xs px-2 py-1 bg-green-900/20 text-green-400 border border-green-700/30 rounded-full">
              Connected
            </span>
          )}
        </div>

        {ghLoadError && (
          <div className="mb-4 bg-red-900/20 border border-red-700/40 rounded-lg px-3 py-2.5 text-sm text-red-400">
            {ghLoadError}
          </div>
        )}

        {ghConfig && (
          <div className="mb-4 bg-[#0d1117] border border-[#1f2937] rounded-xl px-4 py-3 flex items-center justify-between gap-4">
            <div className="min-w-0">
              <p className="text-sm text-slate-200 font-mono truncate">{ghConfig.repo}</p>
              <p className="text-xs text-slate-500 mt-0.5">
                Branch: <span className="text-slate-400">{ghConfig.branch}</span>
                {" · "}
                Prefix: <span className="text-slate-400 font-mono">{ghConfig.path_prefix || "/"}</span>
                {" · "}
                Token: <span className={ghConfig.has_token ? "text-green-400" : "text-red-400"}>
                  {ghConfig.has_token ? "Set" : "Not set"}
                </span>
              </p>
            </div>
          </div>
        )}

        <form onSubmit={handleSaveGitHubConfig} className="bg-[#111827] border border-[#1f2937] rounded-xl p-5 space-y-4">
          <div>
            <label className="block text-sm text-slate-400 mb-1.5">
              Repository <span className="text-slate-600">(owner/repo)</span>
            </label>
            <input
              type="text"
              required
              value={ghRepo}
              onChange={(e) => setGhRepo(e.target.value)}
              placeholder="acme-corp/data-contracts"
              className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors font-mono"
            />
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="block text-sm text-slate-400 mb-1.5">Path prefix</label>
              <input
                type="text"
                value={ghPrefix}
                onChange={(e) => setGhPrefix(e.target.value)}
                placeholder="contracts/"
                className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors font-mono"
              />
              <p className="text-xs text-slate-600 mt-1">Directory inside the repo</p>
            </div>
            <div>
              <label className="block text-sm text-slate-400 mb-1.5">Branch</label>
              <input
                type="text"
                value={ghBranch}
                onChange={(e) => setGhBranch(e.target.value)}
                placeholder="main"
                className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors font-mono"
              />
            </div>
          </div>

          <div>
            <label className="block text-sm text-slate-400 mb-1.5">
              GitHub Personal Access Token
              {ghConfig?.has_token && (
                <span className="ml-2 text-xs text-slate-600">(leave blank to keep existing token)</span>
              )}
            </label>
            <input
              type="password"
              value={ghToken}
              onChange={(e) => setGhToken(e.target.value)}
              placeholder={ghConfig?.has_token ? "••••••••  (already set)" : "github_pat_…"}
              className="w-full bg-[#0a0d12] border border-[#374151] rounded-lg px-3 py-2 text-sm text-slate-200 placeholder-slate-600 focus:outline-none focus:border-green-600 focus:ring-1 focus:ring-green-600/50 transition-colors font-mono"
            />
            <p className="text-xs text-slate-600 mt-1">
              Needs <span className="font-mono text-slate-500">contents:write</span> scope. Stored server-side, never sent to the browser.
            </p>
          </div>

          {ghSaveError && (
            <div className="bg-red-900/20 border border-red-700/40 rounded-lg px-3 py-2.5 text-sm text-red-400">
              {ghSaveError}
            </div>
          )}
          {ghSaveOk && (
            <div className="bg-green-900/20 border border-green-700/40 rounded-lg px-3 py-2.5 text-sm text-green-400">
              ✓ GitHub integration saved
            </div>
          )}

          <div className="flex items-center justify-between pt-1">
            <button
              type="submit"
              disabled={ghSaving}
              className="bg-green-600 hover:bg-green-500 disabled:opacity-50 disabled:cursor-not-allowed text-white rounded-lg px-4 py-2 text-sm font-medium transition-colors"
            >
              {ghSaving ? "Saving…" : ghConfig ? "Update" : "Save"}
            </button>

            {ghConfig && (
              <button
                type="button"
                onClick={handleDeleteGitHubConfig}
                disabled={ghDeleting}
                className="text-xs text-slate-600 hover:text-red-400 disabled:opacity-40 transition-colors"
              >
                {ghDeleting ? "Removing…" : "Remove integration"}
              </button>
            )}
          </div>
        </form>
      </section>

      {/* Quick-reference box — Kafka Connect doesn't apply to AISchemaGate
          (which validates LLM output, not streaming data), so the section is
          hidden for the AISG brand. */}
      {!aisg && (
        <section className="mt-10 p-5 bg-[#111827] border border-[#1f2937] rounded-xl">
          <h3 className="text-sm font-semibold text-slate-300 mb-3">Using your key in Kafka Connect</h3>
          <p className="text-xs text-slate-500 mb-3">
            Add these lines to your connector properties, replacing the placeholders:
          </p>
          <pre className="text-xs text-slate-400 font-mono bg-[#0a0d12] rounded-lg p-3 overflow-x-auto leading-relaxed">
{`transforms=contractgate
transforms.contractgate.type=io.datacontractgate.connect.smt.ContractGateValidator
transforms.contractgate.contractgate.api.url=https://api.datacontractgate.com
transforms.contractgate.contractgate.api.key=<your key>
transforms.contractgate.contractgate.contract.id=<your contract UUID>`}
          </pre>
          <p className="text-xs text-slate-600 mt-2">
            See the{" "}
            <a href="/docs/kafka-connect" className="text-green-500 hover:text-green-400">
              full Kafka Connect docs →
            </a>
          </p>
        </section>
      )}
    </div>
  );
}

// ── Event payload storage (RFC-086) ────────────────────────────────────────────
/** Stripe statuses meaning "no live subscription". */
const ENDED_STATUSES = new Set(["canceled", "incomplete_expired"]);

/**
 * A paid plan whose Stripe subscription has ended (or never existed) was set
 * by hand — e.g. a comped org. Don't show the stale "(canceled)".
 */
function isComplimentary(plan: Parameters<typeof isFreePlan>[0], status?: string | null): boolean {
  return !isFreePlan(plan) && plan !== "enterprise" && (!status || ENDED_STATUSES.has(status));
}

function planStatusLabel(plan: Parameters<typeof isFreePlan>[0], status?: string | null): string | null {
  if (isFreePlan(plan)) return null;
  if (isComplimentary(plan, status)) return "complimentary";
  return status ?? null;
}

interface SubInfo {
  status: string;
  trial_end: number | null;
  cancel_at_period_end: boolean;
  cancel_at: number | null;
  current_period_end: number | null;
}

/** Trial end and pending cancellation, read live from Stripe. */
function SubscriptionDetails() {
  const [sub, setSub] = useState<SubInfo | null>(null);
  useEffect(() => {
    fetch("/api/stripe/subscription")
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => setSub(d?.subscription ?? null))
      .catch(() => setSub(null));
  }, []);
  if (!sub) return null;
  const day = (t: number) =>
    new Date(t * 1000).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
  const endsAt = sub.cancel_at ?? (sub.cancel_at_period_end ? sub.current_period_end : null);
  return (
    <div className="text-xs text-slate-400 mb-3 space-y-1">
      {sub.status === "trialing" && sub.trial_end && <p>Trial ends {day(sub.trial_end)}.</p>}
      {endsAt ? (
        <p className="text-amber-400">
          Cancellation scheduled: Pro ends {day(endsAt)}, then the account moves to Free.
        </p>
      ) : (
        sub.status !== "trialing" && sub.current_period_end && <p>Renews {day(sub.current_period_end)}.</p>
      )}
    </div>
  );
}

function EventPayloadStorageSection() {
  const [status, setStatus] = useState<PayloadStorageStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const brand = useBrand();
  const brandName = brand === "aisg" ? "AISchemaGate" : "DataContractGate";

  useEffect(() => {
    getPayloadStorage()
      .then(setStatus)
      .catch((e) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoading(false));
  }, []);

  async function toggle(next: boolean) {
    if (!next) {
      const ok = confirm(
        "Turn off event payload storage?\n\nThis immediately PURGES every stored event body for your org (audit, quarantine, and passed-event export). " +
          "Audit records and violation history are kept — only the source data is removed. " +
          "Quarantined events without a stored body can no longer be replayed. This cannot be undone."
      );
      if (!ok) return;
    }
    setSaving(true);
    setError(null);
    try {
      setStatus(await setPayloadStorage(next));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }

  if (loading || !status) return null;

  return (
    <section className="bg-[#111827] border border-[#1f2937] rounded-2xl p-6 mb-8">
      <div className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <div className="text-sm font-semibold text-slate-200">Event Payload Storage</div>
          <p className="text-xs text-slate-500 mt-1 max-w-md">
            When on, {brandName} retains the (post-transform) body of each event
            in the audit log, quarantine store, and passed-event export. Required
            for quarantine replay.
            When off, only metadata is kept — what failed and why, never the source
            data.
          </p>
        </div>

        {status.eligible ? (
          <button
            onClick={() => toggle(!status.enabled)}
            disabled={saving}
            role="switch"
            aria-checked={status.enabled}
            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors disabled:opacity-50 ${
              status.enabled ? "bg-green-600" : "bg-[#374151]"
            }`}
          >
            <span
              className={`inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${
                status.enabled ? "translate-x-6" : "translate-x-1"
              }`}
            />
          </button>
        ) : (
          <a
            href="/pricing"
            className="text-xs px-3 py-1 rounded bg-green-600 hover:bg-green-500 text-white font-medium whitespace-nowrap"
          >
            Upgrade to enable
          </a>
        )}
      </div>

      <p className="text-[11px] text-slate-500 mt-3">
        {status.eligible
          ? status.enabled
            ? "On — event bodies are stored. Turning this off purges all stored bodies org-wide."
            : "Off — only metadata is stored. Quarantined events can't be replayed until this is on."
          : `Event payload storage is a paid-plan feature (${paidPlansPhrase()}).`}
      </p>

      {error && (
        <p className="text-sm text-red-400 bg-red-900/20 border border-red-800/40 rounded p-2 mt-3">
          {error}
        </p>
      )}
    </section>
  );
}

export default function AccountPage() {
  if (DEMO_MODE) {
    return (
      <DemoFeatureUnavailable
        feature="API Keys & Account"
        reason="API key management, GitHub sync, and team invites need a real org. They are included on Self-Hosted Free and on DataContractGate Cloud."
      />
    );
  }
  return (
    <AuthGate page="account">
      <AccountContent />
    </AuthGate>
  );
}
