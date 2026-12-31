-- Rollback for 064_signup_key_bootstrap.sql
--
-- Safe to run with the dashboard still deployed: set AUTO_SIGNUP_KEY_ENABLED=false
-- first (or revert the dashboard route) so nothing calls bootstrap_signup_key()
-- while it's being dropped. Keys already issued through it remain valid —
-- this only removes the issuance path, not any api_keys row it created.

revoke all on function public.bootstrap_signup_key(uuid, uuid, timestamptz, boolean, text, text, text) from service_role;
drop function if exists public.bootstrap_signup_key(uuid, uuid, timestamptz, boolean, text, text, text);
drop table if exists public.signup_key_onboarding;
