-- Migration 056: scope idempotency_keys to org_id (CL-33).
--
-- idempotency_keys (migration 011) is keyed on `key` alone. The gateway's
-- POST /v1/ingest/{contract_id} handler now checks contract ownership and
-- API-key scope before it will serve a cached HIT or Conflict response (see
-- v1_ingest.rs), which already stops a foreign API key from replaying a
-- victim org's cached response. This migration adds org_id as a second,
-- belt-and-suspenders layer: the lookup also filters on org_id, so a row
-- that was written (or has since been overwritten) by a different org can
-- never match, even for the same key string and contract_id.
--
-- Staging and production share this database (Supabase project
-- nmhoehpveqkkpfegkzpn). This migration is additive only:
--   - org_id is added nullable, and backfilled from the owning contract.
--   - A new UNIQUE (org_id, key) index is added.
--   - The existing PRIMARY KEY / UNIQUE constraint on `key` alone is NOT
--     dropped. The production binary running at the time this migration is
--     applied still stores via `INSERT ... ON CONFLICT (key) DO UPDATE` and
--     does not write org_id at all; that statement keeps succeeding
--     unchanged (org_id is simply left NULL on its rows) until the gateway
--     build that writes org_id is promoted. A mixed deploy (old binary on
--     one instance, new binary on another, same database) cannot break
--     either binary's store or lookup.
--
-- Follow-up (not in this migration): once every gateway instance writes
-- org_id, drop the bare `UNIQUE(key)` / primary key on `key` alone so two
-- different orgs may legitimately reuse the same key string without
-- colliding on the same row. Track that as its own migration + RFC note;
-- doing it here would break the current production binary's store path.

alter table public.idempotency_keys
    add column if not exists org_id uuid references public.orgs(id) on delete cascade;

comment on column public.idempotency_keys.org_id is
    'Owning org, backfilled from contracts.org_id (CL-33). Nullable: rows '
    'written before this column existed, and rows written by a pre-rollout '
    'binary during a mixed deploy, may still be NULL. A NULL org_id only '
    'matches a lookup that also has no org_id (dev CONTRACTGATE_DEV_NO_AUTH '
    'escape hatch) — see idempotency::lookup''s `IS NOT DISTINCT FROM`.';

-- Backfill from the owning contract. contracts is soft-delete only, so a
-- row whose contract_id has no match should be rare; it is left NULL and
-- simply falls out of idempotency scope until its 24h TTL sweep.
update public.idempotency_keys k
set    org_id = c.org_id
from   public.contracts c
where  k.contract_id = c.id
  and  k.org_id is null;

-- Forward-looking composite uniqueness. Under the still-present bare
-- UNIQUE(key) above, this can never actually be violated today (key alone
-- already guarantees at most one row), so it is a no-op constraint-wise
-- until the follow-up drops UNIQUE(key) — at which point this is the
-- constraint that takes over. Adding it now, while it's a no-op, means the
-- follow-up migration only has to drop the old constraint, not also add
-- this one under time pressure.
create unique index if not exists idempotency_keys_org_key_idx
    on public.idempotency_keys (org_id, key);
