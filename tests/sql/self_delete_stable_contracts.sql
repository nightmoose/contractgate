-- Self-serve account deletion must remove a normal org's stable contract
-- versions (migration 065). Run against a database with every migration
-- applied:
--   psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f tests/sql/self_delete_stable_contracts.sql
-- The script rolls back, so it leaves no rows behind.

begin;

insert into auth.users (id, email) values
  ('aaaaaaaa-0000-4000-8000-000000000001', 'solo-user-065@example.com'),
  ('aaaaaaaa-0000-4000-8000-000000000002', 'other-user-065@example.com');

insert into public.orgs (id, name, slug, plan) values
  ('bbbbbbbb-0000-4000-8000-000000000001', 'Solo Org 065', 'solo-org-065-test', 'free'),
  ('bbbbbbbb-0000-4000-8000-000000000002', 'Other Org 065', 'other-org-065-test', 'free');

insert into public.org_memberships (org_id, user_id, role) values
  ('bbbbbbbb-0000-4000-8000-000000000001', 'aaaaaaaa-0000-4000-8000-000000000001', 'owner'),
  ('bbbbbbbb-0000-4000-8000-000000000002', 'aaaaaaaa-0000-4000-8000-000000000002', 'owner');

insert into public.contracts (id, org_id, name) values
  ('cccccccc-0000-4000-8000-000000000001', 'bbbbbbbb-0000-4000-8000-000000000001', 'solo-contract-065');

insert into public.contract_versions (id, contract_id, version, state, yaml_content, promoted_at) values
  ('dddddddd-0000-4000-8000-000000000001', 'cccccccc-0000-4000-8000-000000000001', '1.0.0', 'stable', 'kind: Contract', now());

-- (i) Deleting a stable version directly, outside whole-org teardown, is
-- still refused for a normal (non-sandbox) org.
do $$
begin
    begin
        delete from public.contract_versions where id = 'dddddddd-0000-4000-8000-000000000001';
        raise exception 'direct delete of a stable version should have been blocked';
    exception when sqlstate 'P0001' then
        null; -- expected
    end;
end $$;

-- (ii) Self-serve deletion of the solo org's owner succeeds end-to-end:
-- the org, its contract, and its stable contract_version are all gone.
select public.delete_user_account('aaaaaaaa-0000-4000-8000-000000000001'::uuid);

do $$
declare
    n int;
begin
    select count(*) into n from public.orgs where id = 'bbbbbbbb-0000-4000-8000-000000000001';
    if n <> 0 then raise exception 'solo org still exists after delete_user_account'; end if;

    select count(*) into n from public.contract_versions where id = 'dddddddd-0000-4000-8000-000000000001';
    if n <> 0 then raise exception 'stable contract_version still exists after delete_user_account'; end if;

    if coalesce(current_setting('contractgate.org_being_deleted', true), '') <> '' then
        raise exception 'contractgate.org_being_deleted GUC was not cleared after teardown';
    end if;

    select count(*) into n from public.orgs where id = 'bbbbbbbb-0000-4000-8000-000000000002';
    if n <> 1 then raise exception 'unrelated org was affected by another org''s deletion'; end if;
end $$;

rollback;
