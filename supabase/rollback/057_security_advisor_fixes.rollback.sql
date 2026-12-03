-- Rollback for 057_security_advisor_fixes.sql
ALTER FUNCTION public.log_retention_days(text)             RESET search_path;
ALTER FUNCTION public.orgs_schedule_payload_redaction()    RESET search_path;
ALTER FUNCTION public.quarantine_events_fill_org_id()      RESET search_path;
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'contract_families','contract_family_links','contract_impact_reports','contract_search_embeddings',
        'idempotency_keys','lineage_assets','lineage_edges','org_monthly_usage','public_contract_families',
        'public_contract_family_links','public_contracts','slack_conversations','slack_leads',
        'stripe_failed_events','stripe_processed_events'
    ] LOOP
        EXECUTE format('DROP POLICY IF EXISTS deny_client_access ON public.%I', t);
    END LOOP;
END
$$;
