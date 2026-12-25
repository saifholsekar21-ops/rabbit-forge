-- Supabase-hosted delivery processor for Rabbit Forge.
-- The existing PostgreSQL outbox remains the durable queue and source of truth.
-- Rust API/worker files are intentionally retained as reference and fallback.

create extension if not exists pg_cron;
create extension if not exists pg_net with schema extensions;

create or replace function public.worker_claim_deliveries(
  p_worker_id text,
  p_batch_size integer default 5,
  p_lease_seconds integer default 45
)
returns setof jsonb
language plpgsql
security definer
set search_path = ''
as $$
begin
  if p_worker_id is null or length(p_worker_id) < 1 or length(p_worker_id) > 120 then
    raise exception 'invalid worker id';
  end if;

  return query
  with candidates as materialized (
    select
      o.id as outbox_id,
      d.id as delivery_id,
      gen_random_uuid() as new_lease_token
    from public.outbox o
    join public.deliveries d on d.id = o.delivery_id
    join public.endpoints ep on ep.id = d.endpoint_id
    where ep.enabled = true
      and d.status not in ('delivered'::public.delivery_status, 'dead_lettered'::public.delivery_status)
      and (
        (o.status = 'pending'::public.outbox_status and o.available_at <= now())
        or
        (o.status = 'processing'::public.outbox_status and o.lease_until < now())
      )
    order by o.available_at asc, o.id asc
    for update of o skip locked
    limit greatest(1, least(coalesce(p_batch_size, 5), 10))
  ),
  claimed_outbox as (
    update public.outbox o
    set status = 'processing'::public.outbox_status,
        lease_until = now() + make_interval(secs => greatest(15, least(coalesce(p_lease_seconds, 45), 120))),
        lease_token = c.new_lease_token,
        worker_id = p_worker_id
    from candidates c
    where o.id = c.outbox_id
    returning o.id, o.delivery_id, o.lease_token
  ),
  claimed_deliveries as (
    update public.deliveries d
    set status = 'processing'::public.delivery_status,
        lease_until = now() + make_interval(secs => greatest(15, least(coalesce(p_lease_seconds, 45), 120))),
        lease_token = c.lease_token
    from claimed_outbox c
    where d.id = c.delivery_id
    returning d.id
  )
  select jsonb_build_object(
    'outbox_id', c.id,
    'delivery_id', d.id,
    'lease_token', c.lease_token,
    'workspace_id', d.workspace_id,
    'event_id', e.id,
    'event_type', e.event_type,
    'payload', e.payload,
    'endpoint_url', ep.url,
    'secret_ciphertext_b64', encode(ep.signing_secret_ciphertext, 'base64'),
    'secret_nonce_b64', encode(ep.signing_secret_nonce, 'base64'),
    'attempt_count', d.attempt_count,
    'max_attempts', d.max_attempts
  )
  from claimed_outbox c
  join claimed_deliveries cd on cd.id = c.delivery_id
  join public.deliveries d on d.id = c.delivery_id
  join public.events e on e.id = d.event_id
  join public.endpoints ep on ep.id = d.endpoint_id;
end;
$$;

create or replace function public.worker_record_delivery_result(
  p_outbox_id bigint,
  p_delivery_id uuid,
  p_lease_token uuid,
  p_status_code integer,
  p_duration_ms integer,
  p_error text default null,
  p_response_excerpt text default null
)
returns boolean
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_attempt_count integer;
  v_max_attempts integer;
  v_workspace_id uuid;
  v_attempt_number integer;
  v_success boolean;
  v_delay_seconds integer;
begin
  select d.attempt_count, d.max_attempts, d.workspace_id
    into v_attempt_count, v_max_attempts, v_workspace_id
  from public.deliveries d
  join public.outbox o on o.delivery_id = d.id
  where d.id = p_delivery_id
    and o.id = p_outbox_id
    and d.lease_token = p_lease_token
    and o.lease_token = p_lease_token
    and o.status = 'processing'::public.outbox_status
  for update of d, o;

  if not found then
    return false;
  end if;

  v_attempt_number := v_attempt_count + 1;
  v_success := p_error is null and p_status_code between 200 and 299;

  insert into public.delivery_attempts (
    delivery_id, attempt_number, status, status_code, duration_ms, response_excerpt, error
  ) values (
    p_delivery_id,
    v_attempt_number,
    case when v_success then 'delivered'
         when v_attempt_number >= v_max_attempts then 'failed'
         else 'retrying' end,
    p_status_code,
    greatest(0, coalesce(p_duration_ms, 0)),
    left(p_response_excerpt, 2048),
    left(p_error, 1000)
  );

  if v_success then
    update public.deliveries
    set status = 'delivered'::public.delivery_status,
        attempt_count = v_attempt_number,
        last_status_code = p_status_code,
        last_error = null,
        delivered_at = now(),
        lease_until = null,
        lease_token = null
    where id = p_delivery_id and lease_token = p_lease_token;

    update public.outbox
    set status = 'completed'::public.outbox_status,
        lease_until = null,
        lease_token = null,
        worker_id = null
    where id = p_outbox_id and lease_token = p_lease_token;

    return true;
  end if;

  if v_attempt_number >= v_max_attempts then
    update public.deliveries
    set status = 'dead_lettered'::public.delivery_status,
        attempt_count = v_attempt_number,
        last_status_code = p_status_code,
        last_error = left(coalesce(p_error, 'destination returned a non-success HTTP status'), 1000),
        lease_until = null,
        lease_token = null
    where id = p_delivery_id and lease_token = p_lease_token;

    insert into public.dead_letters (workspace_id, delivery_id, reason)
    values (v_workspace_id, p_delivery_id, left(coalesce(p_error, 'delivery attempts exhausted'), 1000))
    on conflict do nothing;

    update public.outbox
    set status = 'dead_lettered'::public.outbox_status,
        lease_until = null,
        lease_token = null,
        worker_id = null
    where id = p_outbox_id and lease_token = p_lease_token;

    return true;
  end if;

  v_delay_seconds := least(3600, 2 * power(2, least(v_attempt_number, 10))::integer);

  update public.deliveries
  set status = 'retrying'::public.delivery_status,
      attempt_count = v_attempt_number,
      next_attempt_at = now() + make_interval(secs => v_delay_seconds),
      last_status_code = p_status_code,
      last_error = left(coalesce(p_error, 'destination returned a non-success HTTP status'), 1000),
      lease_until = null,
      lease_token = null
  where id = p_delivery_id and lease_token = p_lease_token;

  update public.outbox
  set status = 'pending'::public.outbox_status,
      available_at = now() + make_interval(secs => v_delay_seconds),
      lease_until = null,
      lease_token = null,
      worker_id = null
  where id = p_outbox_id and lease_token = p_lease_token;

  return true;
end;
$$;

revoke all on function public.worker_claim_deliveries(text, integer, integer) from public, anon, authenticated;
revoke all on function public.worker_record_delivery_result(bigint, uuid, uuid, integer, integer, text, text) from public, anon, authenticated;
grant execute on function public.worker_claim_deliveries(text, integer, integer) to service_role;
grant execute on function public.worker_record_delivery_result(bigint, uuid, uuid, integer, integer, text, text) to service_role;

-- Store the internal scheduler token in Vault. The plaintext is not returned by this migration.
select vault.create_secret(
  'https://' || 'gcpcbapftwhzzrmwzfes' || '.supabase.co',
  'rabbit_forge_project_url',
  'Rabbit Forge Supabase project URL for scheduled delivery processing'
);
select vault.create_secret(
  encode(extensions.gen_random_bytes(32), 'hex'),
  'rabbit_forge_worker_token',
  'Internal bearer token for the Rabbit Forge delivery processor'
);

select cron.schedule(
  'rabbit-forge-delivery-processor',
  '* * * * *',
  $job$
    select net.http_post(
      url := (select decrypted_secret from vault.decrypted_secrets where name = 'rabbit_forge_project_url')
        || '/functions/v1/process-deliveries',
      headers := jsonb_build_object(
        'Content-Type', 'application/json',
        'Authorization', 'Bearer ' || (select decrypted_secret from vault.decrypted_secrets where name = 'rabbit_forge_worker_token')
      ),
      body := '{"batch_size":5}'::jsonb,
      timeout_milliseconds := 10000
    );
  $job$
);

-- Keep the schedule paused until Edge Function secrets are configured and deployment is verified.
select cron.alter_job((select jobid from cron.job where jobname = 'rabbit-forge-delivery-processor'), active => false);
