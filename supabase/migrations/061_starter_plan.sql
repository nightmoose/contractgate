-- Migration 061: Starter plan (`starter`, `aisg_starter`).
--
-- Adds the stored plan values between Free and Pro. Starter is paid:
-- 2,500,000 validations / month, 90-day log retention, 25 contracts,
-- payload storage / replay, and the other paid gates. Feature membership
-- and event/contract caps live in src/plan.rs; this migration only lets
-- Postgres store the new plan strings and keeps retention + payload-grace
-- in sync with Pro.
--
-- `aisg_starter` is the AISchemaGate product-line value (same pattern as
-- `aisg_pro`): limits match `starter`, and a cancelled subscription returns
-- to `aisg_free`.
--
-- Idempotent: DROP CONSTRAINT IF EXISTS / ADD CONSTRAINT, CREATE OR REPLACE
-- functions. Safe to re-run.

select set_config('lock_timeout', '5s', true);

alter table public.orgs drop constraint if exists orgs_plan_valid;
alter table public.orgs
    add constraint orgs_plan_valid
    check (plan in (
        'free',
        'starter',
        'growth',
        'enterprise',
        'aisg_free',
        'aisg_starter',
        'aisg_pro',
        'impact'
    ));

comment on column public.orgs.plan is
    'Billing plan: free | starter | growth | enterprise | aisg_free | aisg_starter | aisg_pro | impact. '
    'starter / aisg_starter is Starter ($39/mo): paid gates, 2.5M events, 25 contracts, 90-day retention. '
    'Feature membership and caps are constants in the gateway, not in this check.';

create or replace function public.log_retention_days(p_plan text)
returns integer
language sql
immutable
as $$
    select case
        when p_plan in ('starter', 'aisg_starter', 'growth', 'aisg_pro', 'impact') then 90
        when p_plan = 'enterprise' then 365
        else 7
    end
$$;

-- Leaving Starter for Free schedules the same 30-day body grace as leaving Pro.
-- Returning to Starter (or any other paid plan) clears a pending redaction.
create or replace function public.orgs_schedule_payload_redaction()
returns trigger
language plpgsql
as $$
begin
    if new.plan is distinct from old.plan then
        if old.plan in ('starter', 'aisg_starter', 'growth', 'aisg_pro', 'enterprise', 'impact')
           and new.plan in ('free', 'aisg_free') then
            new.payload_redact_after := now() + interval '30 days';
        elsif new.plan in ('starter', 'aisg_starter', 'growth', 'aisg_pro', 'enterprise', 'impact') then
            new.payload_redact_after := null;
        end if;
    end if;
    return new;
end;
$$;
