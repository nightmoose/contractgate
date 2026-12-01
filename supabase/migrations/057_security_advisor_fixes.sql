-- 057_security_advisor_fixes.sql
--
-- Clears the remaining actionable items from the 2026-12-01 Supabase security advisor run.
-- Additive and behavior-preserving. Applied to prod (nmhoehpveqkkpfegkzpn) 2026-12-01 as
-- "057_security_advisor_fixes". Rollback: supabase/rollback/057_security_advisor_fixes.rollback.sql
--
-- 1. function_search_path_mutable (WARN, 3). Same fix and convention as migration 031 section 4.
--    All three bodies schema-qualify their relations (public.contracts) and use only pg_catalog builtins.
ALTER FUNCTION public.log_retention_days(text)             SET search_path = public;
ALTER FUNCTION public.orgs_schedule_payload_redaction()    SET search_path = public;
ALTER FUNCTION public.quarantine_events_fill_org_id()      SET search_path = public;

-- 2. rls_enabled_no_policy (INFO, 15). These tables are written and read only by the Rust gateway
--    (DATABASE_URL, direct Postgres) or by the dashboard with the service-role key. RLS with no policy
--    already denies anon and authenticated; an explicit deny-all policy states that intent and clears
--    the lint. No behavior change. Guarded so it is a no-op for any table a database does not have.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'contract_families', 'contract_family_links', 'contract_impact_reports',
        'contract_search_embeddings', 'idempotency_keys', 'lineage_assets', 'lineage_edges',
        'org_monthly_usage', 'public_contract_families', 'public_contract_family_links',
        'public_contracts', 'slack_conversations', 'slack_leads', 'stripe_failed_events',
        'stripe_processed_events'
    ] LOOP
        IF to_regclass(format('public.%I', t)) IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM pg_policies
                           WHERE schemaname = 'public' AND tablename = t AND policyname = 'deny_client_access') THEN
            EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t);
            EXECUTE format(
                'CREATE POLICY deny_client_access ON public.%I AS PERMISSIVE FOR ALL TO anon, authenticated USING (false) WITH CHECK (false)',
                t);
        END IF;
    END LOOP;
END
$$;

-- Not changed here, on purpose (see PR description):
--   * get_my_org_ids / get_my_org_contract_ids / get_my_org_contract_names / get_my_collab_contract_ids:
--     executable by authenticated by design; every org-scoped RLS policy calls them as the signed-in user (008/013/039).
--   * extension "vector" in public: moving it needs a coordinated change to search_path and the contract_search queries.
--   * auth_leaked_password_protection: Supabase Auth dashboard toggle, not SQL.
