-- Migration 060: lightweight /v1/* request visibility log.
--
-- One row per /v1/* API call (ingest, egress, passed-events list, version
-- probe), written fire-and-forget by the Rust gateway's existing background
-- write queue. Purely operational — "who is calling which /v1 route, how
-- often, and how fast" — not a billing or audit source (audit_log already
-- owns that). Additive only; no existing table or column is touched.
--
-- Written only by the Rust gateway over `DATABASE_URL` (direct Postgres),
-- never through PostgREST, so it gets the same deny-all RLS treatment as
-- the other backend-only tables fixed by 057_security_advisor_fixes.sql
-- (rls_enabled_no_policy) rather than the org-scoped policies used for
-- dashboard-visible tables.
--
-- Retention mirrors 037_log_retention.sql's pattern (a purge function plus
-- an hourly pg_cron job, guarded so this file still applies where pg_cron
-- is unavailable) but is a flat 30 days regardless of plan: this table has
-- no plan-tiered promise like audit_log's 7/90/365-day retention.

create table if not exists public.api_request_log (
    id          bigint generated always as identity primary key,
    org_id      uuid,
    key_prefix  text,
    method      text        not null,
    path        text        not null,
    status      smallint    not null,
    latency_ms  integer     not null,
    created_at  timestamptz not null default now()
);

-- Retention sweep scans by created_at; org_id supports an optional future
-- per-org query without needing a second index up front.
create index if not exists api_request_log_created_at_idx
    on public.api_request_log (created_at);

create index if not exists api_request_log_org_id_idx
    on public.api_request_log (org_id)
    where org_id is not null;

alter table public.api_request_log enable row level security;

revoke all on table public.api_request_log from public, anon, authenticated;

do $$
begin
    if not exists (
        select 1 from pg_policies
        where schemaname = 'public'
          and tablename = 'api_request_log'
          and policyname = 'deny_client_access'
    ) then
        create policy deny_client_access on public.api_request_log
            as permissive for all to anon, authenticated
            using (false) with check (false);
    end if;
end
$$;

create or replace function public.purge_expired_api_request_log(p_batch integer default 20000)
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
            select id from public.api_request_log
            where created_at < now() - interval '30 days'
            limit p_batch
        ) t;

        exit when v_ids is null;

        delete from public.api_request_log where id = any (v_ids);
        get diagnostics v_n = row_count;
        v_deleted := v_deleted + v_n;

        exit when v_n < p_batch;
    end loop;

    return v_deleted;
end;
$$;

revoke execute on function public.purge_expired_api_request_log(integer) from public, anon, authenticated;

do $$
begin
    if exists (select 1 from pg_available_extensions where name = 'pg_cron') then
        execute 'create extension if not exists pg_cron';
        execute $cron$select cron.schedule('purge-api-request-log', '27 * * * *', 'select public.purge_expired_api_request_log()')$cron$;
    else
        raise notice 'pg_cron not available: purge_expired_api_request_log() is not scheduled here';
    end if;
end
$$;
