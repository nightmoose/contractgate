-- Migration 055: semantic contract search prototype (RFC-122).
--
-- Opt-in, staging-only feature behind the runtime flag
-- CONTRACT_SEARCH_ENABLED (default off; production fly.toml does not set
-- it). See docs/rfcs/122-semantic-contract-search.md.
--
-- The `vector` extension (pgvector) is available on the shared Supabase
-- project but was not installed before this migration. This migration
-- installs it and creates the embeddings table ONLY if the extension can
-- actually be created on this Postgres instance. A CI or self-host
-- Postgres image without the pgvector contrib module (plain `postgres:16`,
-- used by this repo's migrations-check and compose smoke tests) cannot
-- create the extension, and that must not fail the migration run. The DO
-- block below catches that case, logs a notice, and returns without
-- creating the table. The gateway already handles an absent table: its
-- contract-search routes answer 503 ("schema missing") even when
-- CONTRACT_SEARCH_ENABLED=true, the same pattern migration 054 established
-- for downstream lineage/impact.
do $$
begin
    begin
        create extension if not exists vector;
    exception when others then
        raise notice 'contract_search: vector extension unavailable (%), skipping embeddings table', sqlerrm;
        return;
    end;

    if not exists (select 1 from pg_extension where extname = 'vector') then
        raise notice 'contract_search: vector extension did not install, skipping embeddings table';
        return;
    end if;

    create table if not exists public.contract_search_embeddings (
        id                  uuid        primary key default gen_random_uuid(),
        org_id              uuid        not null references public.orgs(id) on delete cascade,
        contract_id         uuid        not null references public.contracts(id) on delete cascade,
        contract_version_id uuid        not null references public.contract_versions(id) on delete cascade,
        -- Dimension must match contract_search_embed::EMBEDDING_DIM in the gateway.
        embedding           vector(256) not null,
        -- Tag so a future embedding change can be detected and reindexed
        -- without a schema migration.
        embedding_algo      text        not null default 'hashed-trigram-v1',
        -- Cached field names for the duplicate/conflict heuristics' first
        -- pass; the authoritative field definitions are re-read from
        -- contract_versions.parsed_json at query time.
        field_names         text[]      not null default '{}',
        indexed_at          timestamptz not null default now(),
        constraint contract_search_embeddings_contract_unique unique (contract_id)
    );

    comment on table public.contract_search_embeddings is
        'Prototype semantic search index (RFC-122): one row per contract, built from its latest stable version. embedding is a deterministic hashed-character-trigram vector computed in the gateway, not a hosted model. Org-scoped, service-role only (no anon/authenticated policy, matching contract_families). Gated by CONTRACT_SEARCH_ENABLED, off by default and enabled only on staging.';

    comment on column public.contract_search_embeddings.embedding is
        'L2-normalized hashed-trigram vector. Not a hosted-model embedding; relatedness is lexical, not learned semantics.';

    create index if not exists contract_search_embeddings_org_idx
        on public.contract_search_embeddings (org_id);

    -- RLS enabled, no policy added: only the service-role gateway connection
    -- reads or writes this table, same convention as contract_families
    -- (migration 050). Tenant isolation is enforced in application code
    -- (every query in src/contract_search.rs filters on org_id), and with
    -- RLS on, anon/authenticated PostgREST roles get zero rows regardless.
    alter table public.contract_search_embeddings enable row level security;
end
$$;
