-- Per-tenant idempotency uniqueness (migration 059).
-- Run against a database with every migration applied:
--   psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f tests/sql/idempotency_per_tenant.sql
-- The script rolls back, so it leaves no rows behind.
-- contract_id has no foreign key on idempotency_keys. org_id references orgs.

begin;

insert into public.orgs (id, name, slug, plan)
values
    ('11111111-1111-4111-8111-111111111111', 'idempotency tenant a', 'idem-tenant-a-059', 'free'),
    ('22222222-2222-4222-8222-222222222222', 'idempotency tenant b', 'idem-tenant-b-059', 'free');

-- (i) two orgs, same key: both inserts succeed, two rows, own body_hash and response.
insert into idempotency_keys
    (key, contract_id, org_id, body_hash, status_code, response, expires_at)
values
    ('shared-key', 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', '11111111-1111-4111-8111-111111111111', 'hash-a', 200, '{"org":"a"}'::jsonb, now() + interval '24 hours')
on conflict (org_id, key) do update
    set contract_id = excluded.contract_id,
        org_id      = excluded.org_id,
        body_hash   = excluded.body_hash,
        status_code = excluded.status_code,
        response    = excluded.response,
        expires_at  = excluded.expires_at;

insert into idempotency_keys
    (key, contract_id, org_id, body_hash, status_code, response, expires_at)
values
    ('shared-key', 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', '22222222-2222-4222-8222-222222222222', 'hash-b', 201, '{"org":"b"}'::jsonb, now() + interval '24 hours')
on conflict (org_id, key) do update
    set contract_id = excluded.contract_id,
        org_id      = excluded.org_id,
        body_hash   = excluded.body_hash,
        status_code = excluded.status_code,
        response    = excluded.response,
        expires_at  = excluded.expires_at;

do $$
declare
    n int;
    hash_a text;
    hash_b text;
    resp_a jsonb;
    resp_b jsonb;
begin
    select count(*) into n
    from idempotency_keys
    where key = 'shared-key';
    if n <> 2 then
        raise exception 'expected 2 rows for shared-key across two orgs, got %', n;
    end if;

    select body_hash, response into hash_a, resp_a
    from idempotency_keys
    where key = 'shared-key'
      and org_id = '11111111-1111-4111-8111-111111111111';
    select body_hash, response into hash_b, resp_b
    from idempotency_keys
    where key = 'shared-key'
      and org_id = '22222222-2222-4222-8222-222222222222';

    if hash_a is distinct from 'hash-a' or resp_a is distinct from '{"org":"a"}'::jsonb then
        raise exception 'org a row was overwritten: hash=%, response=%', hash_a, resp_a;
    end if;
    if hash_b is distinct from 'hash-b' or resp_b is distinct from '{"org":"b"}'::jsonb then
        raise exception 'org b row was overwritten: hash=%, response=%', hash_b, resp_b;
    end if;
end $$;

-- (ii) same org, same key again: update in place. Other org stays untouched.
insert into idempotency_keys
    (key, contract_id, org_id, body_hash, status_code, response, expires_at)
values
    ('shared-key', 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', '11111111-1111-4111-8111-111111111111', 'hash-a2', 202, '{"org":"a2"}'::jsonb, now() + interval '24 hours')
on conflict (org_id, key) do update
    set contract_id = excluded.contract_id,
        org_id      = excluded.org_id,
        body_hash   = excluded.body_hash,
        status_code = excluded.status_code,
        response    = excluded.response,
        expires_at  = excluded.expires_at;

do $$
declare
    n_a int;
    n_all int;
    resp_a jsonb;
    resp_b jsonb;
begin
    select count(*) into n_a
    from idempotency_keys
    where key = 'shared-key'
      and org_id = '11111111-1111-4111-8111-111111111111';
    if n_a <> 1 then
        raise exception 'expected 1 row for org a after replay, got %', n_a;
    end if;

    select count(*) into n_all
    from idempotency_keys
    where key = 'shared-key';
    if n_all <> 2 then
        raise exception 'expected still 2 shared-key rows after org a replay, got %', n_all;
    end if;

    select response into resp_a
    from idempotency_keys
    where key = 'shared-key'
      and org_id = '11111111-1111-4111-8111-111111111111';
    select response into resp_b
    from idempotency_keys
    where key = 'shared-key'
      and org_id = '22222222-2222-4222-8222-222222222222';

    if resp_a is distinct from '{"org":"a2"}'::jsonb then
        raise exception 'org a response was not replaced, got %', resp_a;
    end if;
    if resp_b is distinct from '{"org":"b"}'::jsonb then
        raise exception 'org b row changed during org a replay, got %', resp_b;
    end if;
end $$;

-- (iii) lookup() predicate returns only the caller org's row.
do $$
declare
    n int;
    resp jsonb;
begin
    select count(*), max(response::text)::jsonb into n, resp
    from idempotency_keys
    where key = 'shared-key'
      and contract_id = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
      and org_id is not distinct from '11111111-1111-4111-8111-111111111111'::uuid
      and expires_at > now();
    if n <> 1 or resp is distinct from '{"org":"a2"}'::jsonb then
        raise exception 'lookup for org a returned % rows, response %', n, resp;
    end if;

    select count(*) into n
    from idempotency_keys
    where key = 'shared-key'
      and contract_id = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'
      and org_id is not distinct from '22222222-2222-4222-8222-222222222222'::uuid
      and expires_at > now();
    if n <> 1 then
        raise exception 'lookup for org b returned % rows', n;
    end if;

    select count(*) into n
    from idempotency_keys
    where key = 'shared-key'
      and contract_id = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
      and org_id is not distinct from '22222222-2222-4222-8222-222222222222'::uuid
      and expires_at > now();
    if n <> 0 then
        raise exception 'lookup leaked org a row to org b, count %', n;
    end if;
end $$;

-- (iv) NULL org_id, same key twice: still one row.
insert into idempotency_keys
    (key, contract_id, org_id, body_hash, status_code, response, expires_at)
values
    ('null-org-key', 'cccccccc-cccc-4ccc-8ccc-cccccccccccc', null, 'hash-null', 200, '{"org":null}'::jsonb, now() + interval '24 hours')
on conflict (org_id, key) do update
    set contract_id = excluded.contract_id,
        org_id      = excluded.org_id,
        body_hash   = excluded.body_hash,
        status_code = excluded.status_code,
        response    = excluded.response,
        expires_at  = excluded.expires_at;

insert into idempotency_keys
    (key, contract_id, org_id, body_hash, status_code, response, expires_at)
values
    ('null-org-key', 'cccccccc-cccc-4ccc-8ccc-cccccccccccc', null, 'hash-null-2', 200, '{"org":"null2"}'::jsonb, now() + interval '24 hours')
on conflict (org_id, key) do update
    set contract_id = excluded.contract_id,
        org_id      = excluded.org_id,
        body_hash   = excluded.body_hash,
        status_code = excluded.status_code,
        response    = excluded.response,
        expires_at  = excluded.expires_at;

do $$
declare
    n int;
    resp jsonb;
begin
    select count(*), max(response::text)::jsonb into n, resp
    from idempotency_keys
    where key = 'null-org-key'
      and org_id is null;
    if n <> 1 or resp is distinct from '{"org":"null2"}'::jsonb then
        raise exception 'NULL org_id key should be one updated row, got % rows, response %', n, resp;
    end if;
end $$;

-- (v) the global primary key is gone.
do $$
declare
    n int;
begin
    select count(*) into n
    from pg_constraint
    where conname = 'idempotency_keys_pkey'
      and conrelid = 'public.idempotency_keys'::regclass;
    if n <> 0 then
        raise exception 'idempotency_keys_pkey still exists';
    end if;
end $$;

rollback;
