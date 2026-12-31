-- Migration 064: Signup key bootstrap (auto-issue a first API key)
--
-- Lets the dashboard issue a permanent API key automatically on a new user's
-- first authenticated view, instead of sending them to Account to create one
-- by hand. See dashboard/app/api/keys/bootstrap/route.ts and
-- dashboard/components/FirstKeyPanel.tsx.
--
-- Shared-DB warning: staging (contractgate-api-staging) and production
-- (contractgate-api) point at the SAME Supabase Postgres project. This
-- migration must stay 100% additive so the currently-running production
-- binary keeps working unmodified:
--   - New table: nothing outside the new dashboard route reads or writes it.
--   - New function: nothing else calls it. The Rust gateway never touches
--     `signup_key_onboarding` or `bootstrap_signup_key`.
--   - No existing table, column, trigger or constraint is altered.
--   - The rollout cutoff is a constant baked into the function body, not a
--     column default, so it cannot retroactively change behavior for rows
--     inserted before this migration.
--
-- Eligibility (all enforced inside the function, re-checked under an
-- advisory lock so two concurrent calls for the same org can't both win):
--   - The caller is an 'owner' member of the org (never an invited
--     non-owner, never a different org).
--   - The org's plan is not 'sandbox' (sandbox orgs mint their own keys via
--     POST /v1/sandbox/key, src/sandbox.rs; migration 062).
--   - The user's auth.users.created_at (passed in from the already-verified
--     Supabase session, not re-queried against auth.users here — the
--     function does not need SELECT on auth.users) is on or after the fixed
--     rollout cutoff, so existing users never get an automatic key.
--   - The org has no `signup_key_onboarding` row yet (first-time issue) or,
--     for the explicit replace path, already has one (nothing to replace
--     otherwise).
--   - For a first-time issue: the org has no `api_keys` rows at all, active
--     or revoked, automatic or manual. A user who already made a key by hand
--     keeps using that flow untouched.

select set_config('lock_timeout', '5s', true);

-- ── 1. signup_key_onboarding: one row per org that got an automatic key ────

create table if not exists public.signup_key_onboarding (
    org_id     uuid        primary key references public.orgs(id) on delete cascade,
    user_id    uuid        references auth.users(id) on delete set null,
    key_id     uuid        references public.api_keys(id) on delete set null,
    issued_at  timestamptz not null default now()
);

comment on table public.signup_key_onboarding is
    'One row per org that received an automatic signup API key (migration 064). '
    'Presence of a row means "do not auto-issue again"; key_id points at the '
    'current automatic key and is updated in place when the user replaces it. '
    'Written only by public.bootstrap_signup_key(), service_role only.';

-- Service-role only, same deny-all RLS treatment as sandbox_key_mints (062)
-- and the other backend-only tables in 057_security_advisor_fixes.sql.
alter table public.signup_key_onboarding enable row level security;

-- Belt-and-suspenders alongside the RLS policy below: Supabase's default
-- privileges on the public schema grant anon/authenticated table access on
-- creation, so a new table starts out readable/writable by them unless this
-- revokes it explicitly (same pattern as 058_auth_activity.sql,
-- 060_api_request_log.sql).
revoke all on table public.signup_key_onboarding from public, anon, authenticated;
grant select, insert, update on table public.signup_key_onboarding to service_role;

do $$
begin
    if not exists (
        select 1 from pg_policies
        where schemaname = 'public'
          and tablename = 'signup_key_onboarding'
          and policyname = 'deny_client_access'
    ) then
        create policy deny_client_access on public.signup_key_onboarding
            as permissive for all to anon, authenticated
            using (false) with check (false);
    end if;
end
$$;

-- ── 2. bootstrap_signup_key(): atomic first-issue / explicit-replace ───────
--
-- The raw key is generated and hashed in the dashboard route (same CSPRNG
-- path as POST /api/keys) — this function only ever sees the prefix and
-- hash, never the raw key, matching the "only hashes are stored" rule the
-- rest of api_keys already follows.

create or replace function public.bootstrap_signup_key(
    p_org_id           uuid,
    p_user_id          uuid,
    p_user_created_at  timestamptz,
    p_replace          boolean,
    p_key_name         text,
    p_key_prefix       text,
    p_key_hash         text
)
returns table (issued boolean, reason text, key_id uuid, created_at timestamptz)
language plpgsql
security definer
set search_path = public
as $$
declare
    -- Fixed cutoff: only users created on or after this instant are
    -- eligible. Existing users (and anyone created before this rolls out)
    -- never get an automatic key. Intentionally a literal, not a column, so
    -- it can never drift per-row.
    v_rollout_cutoff constant timestamptz := '2026-12-31T00:00:00Z';
    v_is_owner        boolean;
    v_plan            text;
    v_existing        record;
    v_has_any_key     boolean;
    v_new_key_id      uuid;
    v_issued_at       timestamptz;
begin
    if p_org_id is null or p_user_id is null then
        return query select false, 'bad_request', null::uuid, null::timestamptz;
        return;
    end if;

    -- Serialize concurrent calls for the same org (Strict Mode double effect,
    -- two tabs) so the "no existing key" check below can't race past itself.
    perform pg_advisory_xact_lock(hashtextextended('signup_key_onboarding:' || p_org_id::text, 20261231));

    select exists (
        select 1 from public.org_memberships
        where org_id = p_org_id and user_id = p_user_id
          and role = 'owner' and deleted_at is null
    ) into v_is_owner;
    if not v_is_owner then
        return query select false, 'not_owner', null::uuid, null::timestamptz;
        return;
    end if;

    select plan into v_plan from public.orgs where id = p_org_id and deleted_at is null;
    if v_plan is null then
        return query select false, 'org_not_found', null::uuid, null::timestamptz;
        return;
    end if;
    if v_plan = 'sandbox' then
        return query select false, 'sandbox_org', null::uuid, null::timestamptz;
        return;
    end if;

    if p_user_created_at is null or p_user_created_at < v_rollout_cutoff then
        return query select false, 'before_rollout', null::uuid, null::timestamptz;
        return;
    end if;

    select * into v_existing from public.signup_key_onboarding where org_id = p_org_id;

    if p_replace then
        if v_existing.org_id is null then
            return query select false, 'no_prior_key', null::uuid, null::timestamptz;
            return;
        end if;

        -- Revoke the previous automatic key (idempotent: a no-op if it was
        -- already revoked, e.g. a second Replace click).
        update public.api_keys
           set revoked_at = now()
         where id = v_existing.key_id
           and org_id = p_org_id
           and revoked_at is null;

        insert into public.api_keys (user_id, org_id, name, key_prefix, key_hash)
        values (p_user_id, p_org_id, p_key_name, p_key_prefix, p_key_hash)
        returning api_keys.id, api_keys.created_at into v_new_key_id, v_issued_at;

        update public.signup_key_onboarding
           set key_id = v_new_key_id, user_id = p_user_id, issued_at = v_issued_at
         where org_id = p_org_id;

        return query select true, null::text, v_new_key_id, v_issued_at;
        return;
    end if;

    -- First-time issue path.
    if v_existing.org_id is not null then
        return query select false, 'already_issued', v_existing.key_id, v_existing.issued_at;
        return;
    end if;

    select exists (select 1 from public.api_keys where org_id = p_org_id) into v_has_any_key;
    if v_has_any_key then
        return query select false, 'org_has_keys', null::uuid, null::timestamptz;
        return;
    end if;

    insert into public.api_keys (user_id, org_id, name, key_prefix, key_hash)
    values (p_user_id, p_org_id, p_key_name, p_key_prefix, p_key_hash)
    returning api_keys.id, api_keys.created_at into v_new_key_id, v_issued_at;

    insert into public.signup_key_onboarding (org_id, user_id, key_id, issued_at)
    values (p_org_id, p_user_id, v_new_key_id, v_issued_at);

    return query select true, null::text, v_new_key_id, v_issued_at;
end;
$$;

comment on function public.bootstrap_signup_key(uuid, uuid, timestamptz, boolean, text, text, text) is
    'Service-role only. Atomically issues (or, with p_replace, replaces) the one automatic '
    'signup API key for an org. See dashboard/app/api/keys/bootstrap/route.ts.';

revoke all on function public.bootstrap_signup_key(uuid, uuid, timestamptz, boolean, text, text, text) from public, anon, authenticated;
grant execute on function public.bootstrap_signup_key(uuid, uuid, timestamptz, boolean, text, text, text) to service_role;

notify pgrst, 'reload schema';
