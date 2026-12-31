# RFC-124: Signup key bootstrap

**Status:** Shipped
**Date:** 2026-12-30
**Depends on:** RFC-056 (server-side API key issuance), migration 053 (org
provisioning on email confirm), migration 062 (sandbox keys)

Auto-issues a new user's first permanent API key on their first
authenticated dashboard view, instead of sending them to Account to create
one by hand, and shows a copyable terminal script that deploys a starter
contract and makes one `dry_run=true` validation call.

## Decisions

1. **Trigger point:** the dashboard's first authenticated view, not the
   signup/email-confirm/OAuth database triggers. Confirmation can happen on
   another device, mail scanners prefetch confirmation links, and some auth
   paths need a confirmation POST — a dashboard-side trigger covers every
   entry point (email, OAuth) without touching `handle_new_user()` /
   `handle_user_email_confirmed()` (migration 053).
2. **Key generation stays in the dashboard, not the database.** The raw key
   is generated and hashed the same way as `POST /api/keys` (RFC-056),
   extracted into `dashboard/lib/api-key-issuance.ts`. The database only
   ever sees `key_prefix` / `key_hash` — generating the key inside a
   Postgres trigger would mean either storing it recoverably or never
   showing it.
3. **Atomicity:** `public.bootstrap_signup_key()` (migration 064) takes an
   advisory lock on the org, re-checks eligibility, and inserts the key row
   and the `signup_key_onboarding` row in one transaction. Two concurrent
   calls for the same org (React Strict Mode, two browser tabs) can only
   ever produce one key.
4. **Eligibility**, enforced in the database function so it can't drift from
   the dashboard route: caller is an `owner` of the resolved org; the org's
   plan is not `sandbox`; the user was created on or after a fixed rollout
   cutoff (`2026-12-31T00:00:00Z`, a literal in the function body); the org
   has no prior `api_keys` rows (active, revoked, or manual) and no prior
   `signup_key_onboarding` row.
5. **Show-once, with one explicit replacement path.** The raw key lives only
   in React state (`FirstKeyPanel`). A refresh, a closed tab, or a lost
   response loses the plaintext; the panel then shows "Your first key was
   already shown" with a **Replace this key** button that atomically revokes
   the prior automatic key and issues a new one, also shown once. Nothing is
   ever silently replaced. The Account page carries the same replace action
   for a user who missed `FirstKeyPanel` entirely.
6. **Kill switch, not a rollout flag.** `AUTO_SIGNUP_KEY_ENABLED=false` turns
   the feature off without a Vercel env var having to be newly set for it to
   be on — it defaults to enabled, so staging verification and a later
   production promotion don't depend on anyone touching environment config.
7. **Fail open.** If the migration hasn't run yet on a given database (RPC
   call errors, e.g. function/table not found), the bootstrap route returns
   `{ issued: false, reason: "unavailable" }` rather than a 500. Sign-in and
   the rest of the dashboard never depend on this feature existing.
8. **The script targets the live API, not a fixed host.** It reads
   `NEXT_PUBLIC_API_URL` (the same value the rest of the dashboard calls),
   so a staging dashboard renders a script that calls the staging API; it
   falls back to `https://api.datacontractgate.com` only when that env var
   is unset. `curl --fail` on the deploy step stops the script if the deploy
   itself fails.

## Files

- `supabase/migrations/064_signup_key_bootstrap.sql` /
  `supabase/rollback/064_signup_key_bootstrap.rollback.sql`
- `dashboard/lib/api-key-issuance.ts` (shared with `POST /api/keys`)
- `dashboard/app/api/keys/bootstrap/route.ts`
- `dashboard/lib/first-key-script.ts`
- `dashboard/components/FirstKeyPanel.tsx`, mounted from
  `dashboard/components/ClientOrgProvider.tsx`
- `dashboard/app/account/page.tsx` (replacement fallback action)
- `dashboard/app/home-page.tsx` (empty-state link to Account)

## Not done here

Optional `Authorization: Bearer` support for API keys and a standalone JSON
Schema contract importer are tracked separately; neither is part of this
change.
