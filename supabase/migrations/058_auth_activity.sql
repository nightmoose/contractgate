-- Migration 058: sign-up and sign-in activity, plus an owner alert pump.
--
-- Additive only. Older application code does not read these objects.
-- auth_activity stores no tokens, passwords, IPs, or emails. There is no
-- foreign key to auth.users, so deleting a user neither blocks nor cascades
-- the history away.
--
-- Local/CI auth.users (migration 006) lacks raw_app_meta_data. Hosted
-- Supabase already has the column. The migration role does not own
-- auth.users, and ADD COLUMN still requires ownership even when the
-- column exists, so alter only when information_schema shows it missing.

do $$
begin
    if not exists (
        select 1
        from information_schema.columns
        where table_schema = 'auth'
          and table_name = 'users'
          and column_name = 'raw_app_meta_data'
    ) then
        alter table auth.users
            add column raw_app_meta_data jsonb;
    end if;
end
$$;

create table if not exists public.auth_activity (
    id          bigint generated always as identity primary key,
    user_id     uuid        not null,
    event       text        not null check (event in ('signup', 'signin')),
    provider    text,
    created_at  timestamptz not null default now(),
    alerted_at  timestamptz
);

create index if not exists auth_activity_created_at_idx
    on public.auth_activity (created_at desc);

create index if not exists auth_activity_unalerted_id_idx
    on public.auth_activity (id)
    where alerted_at is null;

alter table public.auth_activity enable row level security;

revoke all on table public.auth_activity from public, anon, authenticated;
grant select, update on table public.auth_activity to service_role;

-- Trigger functions. AFTER-row return values are ignored, so the exception
-- handler returns null and authentication is never blocked by a logging failure.
create or replace function public.record_auth_signup()
returns trigger
language plpgsql
security definer
set search_path = public, pg_temp
as $$
begin
    begin
        insert into public.auth_activity (user_id, event, provider)
        values (
            new.id,
            'signup',
            coalesce(new.raw_app_meta_data->>'provider', 'email')
        );
    exception
        when others then
            return null;
    end;
    return new;
end;
$$;

create or replace function public.record_auth_signin()
returns trigger
language plpgsql
security definer
set search_path = public, pg_temp
as $$
begin
    begin
        insert into public.auth_activity (user_id, event, provider)
        values (
            new.id,
            'signin',
            coalesce(new.raw_app_meta_data->>'provider', 'email')
        );
    exception
        when others then
            return null;
    end;
    return new;
end;
$$;

revoke all on function public.record_auth_signup() from public, anon, authenticated;
revoke all on function public.record_auth_signin() from public, anon, authenticated;

-- Names sort with the other auth.users triggers and do not replace them.
create trigger on_auth_user_activity_signup
    after insert on auth.users
    for each row
    execute function public.record_auth_signup();

create trigger on_auth_user_activity_signin
    after update of last_sign_in_at on auth.users
    for each row
    when (
        new.last_sign_in_at is distinct from old.last_sign_in_at
        and new.last_sign_in_at is not null
    )
    execute function public.record_auth_signin();

create or replace view public.auth_activity_recent
with (security_invoker = true) as
select
    a.id,
    a.user_id,
    a.event,
    a.provider,
    a.created_at,
    a.alerted_at,
    u.email
from public.auth_activity a
left join auth.users u on u.id = a.user_id
order by a.created_at desc
limit 200;

revoke all on public.auth_activity_recent from public, anon, authenticated;
grant select on public.auth_activity_recent to service_role;

-- One atomic claim for the dashboard route. PostgREST cannot express the
-- subquery update, so the service role calls this function.
create or replace function public.claim_auth_activity_batch(p_limit integer default 50)
returns table (
    id bigint,
    user_id uuid,
    event text,
    provider text,
    created_at timestamptz
)
language plpgsql
security definer
set search_path = public, pg_temp
as $$
begin
    return query
    update public.auth_activity
       set alerted_at = now()
     where auth_activity.id in (
         select pending.id
           from public.auth_activity pending
          where pending.alerted_at is null
          order by pending.id
          limit least(coalesce(p_limit, 50), 50)
     )
    returning
        auth_activity.id,
        auth_activity.user_id,
        auth_activity.event,
        auth_activity.provider,
        auth_activity.created_at;
end;
$$;

revoke all on function public.claim_auth_activity_batch(integer) from public, anon, authenticated;
grant execute on function public.claim_auth_activity_batch(integer) to service_role;

-- Alert pump. pg_net and pg_cron exist on hosted Supabase and not on the
-- plain Postgres CI database. Dynamic SQL keeps this file applicable either way.
do $$
begin
    if exists (select 1 from pg_available_extensions where name = 'pg_net')
       and exists (select 1 from pg_available_extensions where name = 'pg_cron') then
        execute 'create extension if not exists pg_net';
        execute 'create extension if not exists pg_cron';
        execute $fn$
            create or replace function public.notify_auth_activity(
                p_url text default 'https://app.datacontractgate.com/api/internal/auth-activity'
            )
            returns void
            language plpgsql
            security definer
            set search_path = public, pg_temp
            as $body$
            begin
                begin
                    if not exists (
                        select 1 from public.auth_activity where alerted_at is null limit 1
                    ) then
                        return;
                    end if;
                    perform net.http_post(
                        url := p_url,
                        body := '{}'::jsonb,
                        headers := '{"Content-Type":"application/json"}'::jsonb,
                        timeout_milliseconds := 8000
                    );
                exception
                    when others then
                        return;
                end;
            end;
            $body$;
        $fn$;
        execute 'revoke all on function public.notify_auth_activity(text) from public, anon, authenticated';
        execute $cron$
            do $sched$
            begin
                if exists (
                    select 1 from cron.job where jobname = 'notify-auth-activity'
                ) then
                    perform cron.unschedule('notify-auth-activity');
                end if;
                perform cron.schedule(
                    'notify-auth-activity',
                    '* * * * *',
                    'select public.notify_auth_activity()'
                );
            end
            $sched$;
        $cron$;
    else
        raise notice 'pg_net or pg_cron not available: notify_auth_activity() is not scheduled here';
    end if;
end
$$;
