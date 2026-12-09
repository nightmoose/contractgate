-- Migration 058: idempotency uniqueness is per tenant (follow-up to 056).
--
-- Migration 056 added org_id and a UNIQUE index idempotency_keys_org_key_idx
-- on (org_id, key), but left PRIMARY KEY (key) / idempotency_keys_pkey in
-- place. Two orgs sending the same Idempotency-Key therefore still collide
-- on one row: the second org's store overwrites the first.
--
-- This migration:
--   1. Adds UNIQUE (org_id, key) NULLS NOT DISTINCT so the dev no-auth case
--      (NULL org_id) still dedupes on key. The 056 index treats NULLs as
--      distinct, which would allow duplicate NULL-org rows once the primary
--      key is gone.
--   2. Drops idempotency_keys_org_key_idx (the 056 index).
--   3. Drops idempotency_keys_pkey. key stays NOT NULL.
--
-- ROLLOUT ORDER: staging and production share one database. Apply this ONLY
-- after the gateway build whose store() uses ON CONFLICT (org_id, key) is
-- running on every instance (prod included). The previous build's
-- ON CONFLICT (key) fails without the primary key.
--
-- Idempotent to re-run.

create unique index if not exists idempotency_keys_org_key_nn_idx
    on public.idempotency_keys (org_id, key) nulls not distinct;

drop index if exists public.idempotency_keys_org_key_idx;

alter table public.idempotency_keys drop constraint if exists idempotency_keys_pkey;

alter table public.idempotency_keys alter column key set not null;
