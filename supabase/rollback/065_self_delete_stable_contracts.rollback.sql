-- Rollback for 065_self_delete_stable_contracts.sql
--
-- Restores contract_versions_delete_guard() and delete_solo_orgs_for_user()
-- to their migration-063/053 definitions (sandbox-plan allowance only).
-- Safe to run with the dashboard still deployed: self-serve deletion of a
-- normal org that deployed a contract will go back to failing with the
-- original 500 (the bug this migration fixed), but nothing else changes
-- shape — no column or table added by 065 to drop.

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
    end loop;
end;
$$;
