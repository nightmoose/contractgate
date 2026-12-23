-- Migration 063: sandbox cleanup must be able to delete stable
-- contract_versions, and one org's failure must not block the rest.
--
-- Bug, live on staging: `SELECT public.cleanup_expired_sandbox_orgs()` aborts
-- entirely as soon as an expired sandbox org deployed at least one contract:
--
--   1. `POST /contracts/deploy` inserts `contract_versions` directly with
--      `state = 'stable'` (src/storage/contracts.rs) — sandbox contracts are
--      never in `draft`.
--   2. The cleanup function's generic `org_id` walk (migration 062) reaches
--      `contracts` and deletes it, which cascades (`ON DELETE CASCADE`,
--      migration 003) into `contract_versions`.
--   3. The `BEFORE DELETE` trigger `contract_versions_deletable_draft_only`
--      raises `P0001` ("only draft versions may be deleted") for that
--      non-draft row.
--   4. The cleanup function's per-table handler only catches
--      `foreign_key_violation`, not `P0001`, so the exception propagates all
--      the way out and the whole batch — every expired sandbox org, not just
--      the one that deployed — never gets cleaned up.
--
-- Fix, two parts:
--   A. `contract_versions_delete_guard()` may now also allow deleting a
--      non-draft version when it resolves (via contract_id -> contracts.id
--      -> contracts.org_id -> orgs.plan) to an org on the 'sandbox' plan.
--      Every other org keeps the original "draft only" protection byte for
--      byte.
--   B. `cleanup_expired_sandbox_orgs()` deletes a sandbox org's
--      `contract_versions` explicitly, while its `contracts` rows still
--      exist (so the guard's join above can resolve them), *before* the
--      generic walk reaches `contracts`. It also wraps each org's cleanup in
--      its own sub-transaction so one org erroring out (for any reason)
--      can't block the rest of the batch, and never touches a row that
--      isn't still an expired sandbox org.
--
-- This migration is purely additive (CREATE OR REPLACE on two existing
-- functions, no schema change), so it is safe to apply to the shared
-- staging/prod Supabase project (nmhoehpveqkkpfegkzpn) while the
-- currently-running prod binary — which calls
-- `cleanup_expired_sandbox_orgs()` the exact same way it always has — keeps
-- running unmodified.

select set_config('lock_timeout', '5s', true);

-- ── A. contract_versions_delete_guard(): sandbox-org non-draft versions may
--      be deleted; every other org keeps the original protection ───────────
--
-- contract_versions has no org_id column of its own (migration 003); the
-- only reliable path to the owning org is contract_id -> contracts.id ->
-- contracts.org_id -> orgs.plan.
--
-- Cascade-ordering note: when a DELETE on `contracts` cascades into
-- `contract_versions` (ON DELETE CASCADE, migration 003), this BEFORE DELETE
-- trigger fires *after* the parent `contracts` row is already gone from the
-- table (same transaction; the command counter has already advanced), so the
-- join below returns no rows for a cascaded delete whose parent contract was
-- deleted in the same statement. That's why `cleanup_expired_sandbox_orgs()`
-- (part B) deletes a sandbox org's `contract_versions` explicitly *before*
-- deleting its `contracts` rows — so this join still resolves. Any other
-- code path that deletes a `contracts` row directly, without first clearing
-- its `contract_versions`, still gets the original "only draft versions may
-- be deleted" failure on the cascaded rows for any org this join can't
-- resolve to 'sandbox' — the fail-safe we want for every real org.
create or replace function contract_versions_delete_guard()
returns trigger
language plpgsql
set search_path = public
as $$
declare
    v_plan text;
begin
    if OLD.state = 'draft' then
        return OLD;
    end if;

    select o.plan into v_plan
    from contracts c
    join orgs o on o.id = c.org_id
    where c.id = OLD.contract_id;

    if v_plan = 'sandbox' then
        return OLD;
    end if;

    raise exception
        'only draft versions may be deleted (id=%, state=%)',
        OLD.id, OLD.state;
end;
$$;

-- Trigger definition (BEFORE DELETE ... FOR EACH ROW, migration 003) is
-- unchanged — CREATE OR REPLACE FUNCTION is enough, no DROP/CREATE TRIGGER.

-- ── B. cleanup_expired_sandbox_orgs(): per-org isolation + explicit
--      contract_versions cleanup before the generic org_id walk reaches
--      contracts ──────────────────────────────────────────────────────────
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
        -- Nested block = its own sub-transaction (savepoint): if anything
        -- below raises, this org's partial work rolls back, a WARNING is
        -- logged, and the loop moves on to the next expired org instead of
        -- aborting the whole batch.
        begin
            -- Clear this org's contract_versions while its contracts rows
            -- still exist, so contract_versions_delete_guard() can resolve
            -- them to this sandbox org and allow non-draft deletes. (No-op
            -- for orgs with no deployed contracts.)
            delete from public.contract_versions cv
            using public.contracts c
            where cv.contract_id = c.id
              and c.org_id = v_org;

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

            -- Belt-and-braces: re-assert plan = 'sandbox' right at the final
            -- delete so this can never remove a non-sandbox org, even under
            -- a pathological race with a plan change mid-loop.
            delete from public.orgs where id = v_org and plan = 'sandbox';
            v_deleted := v_deleted + 1;
        exception when others then
            raise warning
                'cleanup_expired_sandbox_orgs: skipping org % after error: %',
                v_org, sqlerrm;
        end;
    end loop;

    return v_deleted;
end;
$$;

revoke all on function public.cleanup_expired_sandbox_orgs(integer) from public, anon, authenticated;
