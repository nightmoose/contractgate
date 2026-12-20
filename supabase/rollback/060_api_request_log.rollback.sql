-- Rollback for 060_api_request_log.sql
do $$
begin
    if exists (select 1 from pg_available_extensions where name = 'pg_cron')
       and exists (select 1 from cron.job where jobname = 'purge-api-request-log') then
        perform cron.unschedule('purge-api-request-log');
    end if;
end
$$;

drop function if exists public.purge_expired_api_request_log(integer);
drop table if exists public.api_request_log;
