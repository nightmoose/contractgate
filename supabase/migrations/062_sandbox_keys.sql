-- Migration 062: Sandbox keys (POST /v1/sandbox/key)
--
-- Lets a coding agent or evaluator get a working `cg_live_...` key with zero
-- human signup: mint an ephemeral org + key, try the full deploy -> ingest ->
-- egress flow, then either let it expire (48h) or sign up for a free
-- permanent key. See src/sandbox.rs for the handler and src/plan.rs for the
-- Sandbox tier's limits.
--
-- Shared-DB warning: staging (contractgate-api-staging) and production
-- (contractgate-api) point at the SAME Supabase Postgres project
-- (nmhoehpveqkkpfegkzpn). This migration must stay 100% additive so the
-- currently-running production binary keeps working unmodified:
--   - New column defaults (NULL) mean every existing row is untouched.
--   - `orgs_plan_valid` only grows the allowed set.
--   - `api_keys.user_id` goes nullable (see below) rather than introducing a
--     fabricated row in auth.users, which the Rust gateway doesn't own.
--   - New table, new function: nothing else references them, so a prod
--     binary that has never heard of "sandbox" cannot be affected by them.
--
-- `api_keys.user_id` nullable, not a fabricated system user:
--   A sandbox org has no real Supabase auth.users row to own its key, and
--   `user_id` is `not null references auth.users(id) on delete cascade`
--   (migration 006). Two ways to satisfy that: insert a synthetic "system"
--   row into auth.users (owned by Supabase Auth, schema not fully under our
--   control — risky to INSERT into directly), or make the column nullable.
--   We take the nullable path. It is safe for the *currently running* prod
--   binary: the only Rust code that reads `api_keys.user_id` back out of the
--   database is `api_key_auth.rs`'s `ApiKeyRow` (checked against the current
--   source tree), and a NULL there surfaces as a row-decode error, which that
--   code already treats as a transient DB error -> plain 401 (see
--   `verify_against_db`), not a panic or a 500. Every other reader of this
--   table is the TypeScript dashboard behind `user_id = auth.uid()` RLS
--   (migration 012), which a NULL never matches, so a sandbox key can never
--   be listed as "mine" by a real signed-in user. The FK stays exactly as
--   it was (`on delete cascade`); NULL simply never participates in it.

select set_config('lock_timeout', '5s', true);

-- ── 1. orgs.plan: add 'sandbox' ──────────────────────────────────────────────

alter table public.orgs drop constraint if exists orgs_plan_valid;
alter table public.orgs
    add constraint orgs_plan_valid
    check (plan in (
        'free',
        'starter',
        'growth',
        'enterprise',
        'aisg_free',
        'aisg_starter',
        'aisg_pro',
        'impact',
        'sandbox'
    ));

comment on column public.orgs.plan is
    'Billing plan: free | starter | growth | enterprise | aisg_free | aisg_starter | aisg_pro | impact | sandbox. '
    'sandbox is an ephemeral, unauthenticated-mint trial org (POST /v1/sandbox/key); see orgs.expires_at. '
    'Feature membership and caps are constants in the gateway, not in this check.';

-- log_retention_days(text) and orgs_schedule_payload_redaction() already fall
-- back to the Free-tier branch (`else 7` / no special-cased transition) for
-- any plan string they don't recognize, which is exactly right for 'sandbox'
-- — no change needed to either function.

-- ── 2. Expiry columns (NULL = never expires; every existing row stays NULL) ──

alter table public.orgs
    add column if not exists expires_at timestamptz;

alter table public.api_keys
    add column if not exists expires_at timestamptz;

comment on column public.orgs.expires_at is
    'NULL for every normal org (never expires). Set for sandbox orgs: now() + 48h at mint time. '
    'public.cleanup_expired_sandbox_orgs() hard-deletes the org and its rows once this passes.';

comment on column public.api_keys.expires_at is
    'NULL for every normal key (never expires). Set to the owning sandbox org''s expires_at at mint '
    'time. api_key_auth.rs rejects an expired key with 401 sandbox_key_expired.';

create index if not exists orgs_expires_at_idx
    on public.orgs (expires_at)
    where expires_at is not null;

-- ── 3. api_keys.user_id: nullable (sandbox keys have no real auth.users row) ─

alter table public.api_keys alter column user_id drop not null;

comment on column public.api_keys.user_id is
    'Owning Supabase user. NULL only for sandbox keys (POST /v1/sandbox/key), which have no human '
    'owner. A NULL never matches the "user_id = auth.uid()" RLS policy, so a sandbox key never '
    'appears in any real user''s key list. FK is unchanged (on delete cascade); NULL never '
    'participates in it.';

-- ── 4. sandbox_key_mints: DB-backed per-IP daily mint cap ───────────────────
--
-- One row per successful mint. `ip_hash` is SHA-256(salt || client ip), never
-- the raw address. Rolling 24h window: COUNT(*) WHERE ip_hash = $1 AND
-- minted_at > now() - interval '24 hours'. org_id is set once the org exists;
-- nullable so the mint row can be inserted before (or even if, on a very odd
-- failure path) the org insert that follows in the same transaction.

create table if not exists public.sandbox_key_mints (
    id         bigint generated always as identity primary key,
    ip_hash    text        not null,
    minted_at  timestamptz not null default now(),
    org_id     uuid        references public.orgs(id) on delete set null
);

create index if not exists sandbox_key_mints_ip_hash_minted_at_idx
    on public.sandbox_key_mints (ip_hash, minted_at desc);

comment on table public.sandbox_key_mints is
    'One row per POST /v1/sandbox/key success. Backs the 3-per-IP-per-24h mint cap in src/sandbox.rs. '
    'ip_hash is SHA-256(salt || client ip) — the raw address is never stored. Rows older than 48h are '
    'purged by purge_expired_sandbox_key_mints().';

-- Written only by the Rust gateway over DATABASE_URL (direct Postgres),
-- never through PostgREST — same deny-all RLS treatment as the other
-- backend-only tables in 057_security_advisor_fixes.sql.
alter table public.sandbox_key_mints enable row level security;

do $$
begin
    if not exists (
        select 1 from pg_policies
        where schemaname = 'public'
          and tablename = 'sandbox_key_mints'
          and policyname = 'deny_client_access'
    ) then
        create policy deny_client_access on public.sandbox_key_mints
            as permissive for all to anon, authenticated
            using (false) with check (false);
    end if;
end
$$;

create or replace function public.purge_expired_sandbox_key_mints(p_batch integer default 20000)
returns integer
language plpgsql
security definer
set search_path = public
as $$
declare
    v_ids     bigint[];
    v_deleted integer := 0;
    v_n       integer;
begin
    loop
        select array_agg(id) into v_ids
        from (
            select id from public.sandbox_key_mints
            where minted_at < now() - interval '48 hours'
            limit p_batch
        ) t;

        exit when v_ids is null;

        delete from public.sandbox_key_mints where id = any (v_ids);
        get diagnostics v_n = row_count;
        v_deleted := v_deleted + v_n;

        exit when v_n < p_batch;
    end loop;

    return v_deleted;
end;
$$;

revoke all on function public.purge_expired_sandbox_key_mints(integer) from public, anon, authenticated;

-- ── 5. cleanup_expired_sandbox_orgs(): hard-delete expired sandbox orgs ─────
--
-- Sandbox orgs are high-churn and not real customers, so (unlike the
-- "never lose data" soft-delete policy for normal orgs, migration 012) they
-- are physically deleted once expired. `org_id` FKs onto `orgs` are
-- ON DELETE RESTRICT (migration 012), so every child row must go first; this
-- walks every table with an `org_id` column in passes, exactly like
-- `delete_solo_orgs_for_user()` (migration 053), because FK dependency order
-- between those child tables isn't known statically here.

create or replace function public.cleanup_expired_sandbox_orgs(p_batch integer default 500)
returns integer
language plpgsql
security definer
set search_path = public, pg_temp
as $$
declare
    v_org     uuid;
    v_deleted integer := 0;
    r         record;
    v_pending int;
    v_pass    int;
begin
    for v_org in
        select id from public.orgs
        where plan = 'sandbox'
          and expires_at is not null
          and expires_at <= now()
        limit p_batch
    loop
        for v_pass in 1..10 loop
            v_pending := 0;
            for r in
                select c.table_schema, c.table_name
                from information_schema.columns c
                join information_schema.tables t
                  on t.table_schema = c.table_schema and t.table_name = c.table_name
                where c.table_schema = 'public'
                  and c.column_name = 'org_id'
                  and c.data_type = 'uuid'
                  and t.table_type = 'BASE TABLE'
                  and c.table_name <> 'orgs'
            loop
                begin
                    execute format('delete from %I.%I where org_id = $1',
                                   r.table_schema, r.table_name) using v_org;
                exception when foreign_key_violation then
                    v_pending := v_pending + 1;
                end;
            end loop;
            exit when v_pending = 0;
        end loop;
        delete from public.orgs where id = v_org;
        v_deleted := v_deleted + 1;
    end loop;

    return v_deleted;
end;
$$;

revoke all on function public.cleanup_expired_sandbox_orgs(integer) from public, anon, authenticated;

-- ── 6. Optional pg_cron hooks ────────────────────────────────────────────────
--
-- Belt-and-braces: src/main.rs also runs this cleanup from a tokio background
-- task every 15 minutes, so the gateway doesn't depend on pg_cron being
-- available. Guarded the same way as 057/060 so this file still applies where
-- pg_cron is unavailable (e.g. local/CI Postgres).

do $$
begin
    if exists (select 1 from pg_available_extensions where name = 'pg_cron') then
        execute 'create extension if not exists pg_cron';
        execute $cron$select cron.schedule('cleanup-expired-sandbox-orgs', '*/15 * * * *', 'select public.cleanup_expired_sandbox_orgs()')$cron$;
        execute $cron$select cron.schedule('purge-expired-sandbox-key-mints', '11 * * * *', 'select public.purge_expired_sandbox_key_mints()')$cron$;
    else
        raise notice 'pg_cron not available: sandbox cleanup is not scheduled here (src/main.rs runs it from a background task)';
    end if;
end
$$;
