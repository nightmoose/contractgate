-- Migration 065: self-serve account deletion must be able to delete a
-- normal org's stable/deprecated contract_versions, not just a sandbox org's.
--
-- Bug, verified live on staging: POST /api/account/delete -> HTTP 500 for a
-- normal (free/non-sandbox) org after it deployed a contract.
--
--   1. POST /contracts/deploy inserts contract_versions with state='stable'
--      directly (src/storage/contracts.rs) — there is no "promote from
--      draft" step for a freshly deployed version.
--   2. public.delete_user_account() -> public.delete_solo_orgs_for_user()
--      (migration 053) walks every public table with an org_id column and
--      deletes that org's rows, including contracts, which cascades
--      (ON DELETE CASCADE, migration 003) into contract_versions.
--   3. The BEFORE DELETE trigger contract_versions_deletable_draft_only ->
--      contract_versions_delete_guard() (migration 003, extended by 063)
--      only waives the "only draft versions may be deleted" rule for orgs
--      on the 'sandbox' plan. A normal org's stable version raises P0001,
--      which propagates out of delete_solo_orgs_for_user() and surfaces as
--      a 500 on /api/account/delete. The same helper backs the direct
--      auth.users BEFORE DELETE trigger (cleanup_orgs_on_user_delete,
--      migration 053), so admin-API account deletion hits the same failure.
--
-- Fix: delete_solo_orgs_for_user() marks the specific org it is currently
-- tearing down via a transaction-local GUC (set_config(..., true), cleared
-- right after that org's deletion), and explicitly clears that org's
-- contract_versions — while its contracts rows still exist, so the guard's
-- contract_id -> contracts.id -> contracts.org_id join can resolve them —
-- before the generic org_id walk reaches contracts. contract_versions_
-- delete_guard() allows a non-draft delete when the row's org matches that
-- GUC, in addition to the existing sandbox-plan allowance.
--
-- Why a GUC and not, say, a plan check or a role grant: anon and
-- authenticated never execute delete_solo_orgs_for_user() or
-- delete_user_account() directly (both stay revoked from them below,
-- unchanged from migration 053/040) and have no exposed path to call
-- pg_catalog.set_config() themselves (PostgREST only exposes functions in
-- the public schema that are explicitly granted to them) — so this
-- mechanism gives a client role no way to mark an arbitrary org and delete
-- its stable/deprecated versions outside of a real, full org teardown.
-- Every other org keeps the original "draft only" protection byte for byte,
-- and deleting a single stable/deprecated version directly (contracts row
-- left in place) is still refused for every org, sandbox or not.
--
-- This migration only CREATE OR REPLACEs two existing functions with the
-- same signatures, so existing grants/revokes are untouched and it is safe
-- to apply to the shared staging/prod Supabase project while the
-- currently-running dashboard and gateway keep calling them exactly as
-- they always have.

select set_config('lock_timeout', '5s', true);

-- ── A. contract_versions_delete_guard(): also allow deleting a non-draft
--      version when it belongs to the org currently being torn down by
--      delete_solo_orgs_for_user() ──────────────────────────────────────
create or replace function contract_versions_delete_guard()
returns trigger
language plpgsql
set search_path = public
as $$
declare
    v_plan   text;
    v_org_id uuid;
begin
    if OLD.state = 'draft' then
        return OLD;
    end if;

    select o.plan, o.id into v_plan, v_org_id
    from contracts c
    join orgs o on o.id = c.org_id
    where c.id = OLD.contract_id;

    if v_plan = 'sandbox' then
        return OLD;
    end if;

    -- Set only inside delete_solo_orgs_for_user() (service-role only, no
    -- client-reachable path sets it) for the exact org it is deleting right
    -- now, and cleared immediately after. nullif(...,'') keeps an unset GUC
    -- (empty string / not-set) from matching a NULL v_org_id.
    if v_org_id is not null
       and v_org_id::text = nullif(current_setting('contractgate.org_being_deleted', true), '')
    then
        return OLD;
    end if;

    raise exception
        'only draft versions may be deleted (id=%, state=%)',
        OLD.id, OLD.state;
end;
$$;

-- Trigger definition (BEFORE DELETE ... FOR EACH ROW, migration 003) is
-- unchanged — CREATE OR REPLACE FUNCTION is enough, no DROP/CREATE TRIGGER.

-- ── B. delete_solo_orgs_for_user(): mark the org being deleted, and clear
--      its contract_versions explicitly before the generic org_id walk
--      reaches contracts, exactly like cleanup_expired_sandbox_orgs()
--      (migration 063) does for sandbox orgs ──────────────────────────────
create or replace function public.delete_solo_orgs_for_user(p_user uuid)
returns void
language plpgsql
security definer
set search_path = public, pg_temp
as $$
declare
    v_org     uuid;
    r         record;
    v_pending int;
    v_pass    int;
begin
    if p_user is null then
        return;
    end if;

    for v_org in
        select m.org_id
        from public.org_memberships m
        where m.user_id = p_user
          and (m.deleted_at is null)
          and not exists (
              select 1
              from public.org_memberships x
              where x.org_id = m.org_id
                and x.user_id <> p_user
                and x.deleted_at is null
          )
    loop
        perform set_config('contractgate.org_being_deleted', v_org::text, true);

        -- Clear this org's contract_versions while its contracts rows still
        -- exist, so contract_versions_delete_guard() can resolve them to
        -- this org and allow the non-draft delete. (No-op for orgs with no
        -- deployed contracts.)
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
        delete from public.orgs where id = v_org;

        -- Narrow the window as tightly as possible; the GUC is also
        -- transaction-scoped (set_config(..., true)) so it disappears at
        -- commit/rollback regardless.
        perform set_config('contractgate.org_being_deleted', '', true);
    end loop;
end;
$$;

-- Grants/revokes for both functions are unchanged from migration 053
-- (CREATE OR REPLACE FUNCTION on an existing signature keeps them).
