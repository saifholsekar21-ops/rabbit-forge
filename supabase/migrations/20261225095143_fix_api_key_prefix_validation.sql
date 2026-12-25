-- Correctly compare the complete 8-character API-key prefix.
create or replace function public.ingest_event(
  p_api_key text,
  p_idempotency_key text,
  p_event_type text,
  p_payload jsonb,
  p_payload_sha256_hex text
)
returns jsonb
language plpgsql
security definer
set search_path = ''
as $$
declare
  v_key_hash bytea;
  v_api_key_id uuid;
  v_workspace_id uuid;
  v_event_id uuid;
  v_existing_hash bytea;
  v_endpoint_id uuid;
  v_delivery_id uuid;
  v_queued integer := 0;
  v_payload_hash bytea;
begin
  if p_api_key is null or left(p_api_key, 8) <> 'rf_live_' or length(p_api_key) < 32 then
    return jsonb_build_object('http_status', 401, 'error', 'invalid_api_key', 'message', 'A valid x-api-key header is required.');
  end if;
  if p_idempotency_key is null or length(p_idempotency_key) < 1 or length(p_idempotency_key) > 200 then
    return jsonb_build_object('http_status', 400, 'error', 'invalid_idempotency_key', 'message', 'Provide an Idempotency-Key header of 1–200 characters.');
  end if;
  if p_event_type is null or length(btrim(p_event_type)) < 1 or length(p_event_type) > 200 then
    return jsonb_build_object('http_status', 400, 'error', 'invalid_event_type', 'message', 'event_type must contain 1–200 characters.');
  end if;
  if p_payload_sha256_hex is null or p_payload_sha256_hex !~ '^[0-9a-fA-F]{64}$' then
    return jsonb_build_object('http_status', 400, 'error', 'invalid_payload_hash', 'message', 'Request payload hash is invalid.');
  end if;

  v_key_hash := extensions.digest(convert_to(p_api_key, 'UTF8'), 'sha256');
  v_payload_hash := decode(p_payload_sha256_hex, 'hex');

  select id, workspace_id into v_api_key_id, v_workspace_id
  from public.api_keys where key_hash = v_key_hash and revoked_at is null;
  if not found then
    return jsonb_build_object('http_status', 401, 'error', 'invalid_api_key', 'message', 'The API key is invalid or revoked.');
  end if;

  insert into public.events (workspace_id, event_type, idempotency_key, payload, payload_sha256)
  values (v_workspace_id, btrim(p_event_type), p_idempotency_key, p_payload, v_payload_hash)
  on conflict (workspace_id, idempotency_key) do nothing
  returning id into v_event_id;

  if v_event_id is null then
    select id, payload_sha256 into v_event_id, v_existing_hash
    from public.events where workspace_id = v_workspace_id and idempotency_key = p_idempotency_key;
    if v_existing_hash <> v_payload_hash then
      return jsonb_build_object('http_status', 409, 'error', 'idempotency_conflict', 'message', 'This Idempotency-Key was already used with a different request body.');
    end if;
    return jsonb_build_object('http_status', 200, 'event_id', v_event_id, 'accepted', true, 'deliveries_queued', 0, 'duplicate', true);
  end if;

  for v_endpoint_id in
    select ep.id from public.endpoints ep
    where ep.workspace_id = v_workspace_id and ep.enabled = true
      and (ep.subscribed_events @> array[btrim(p_event_type)]::text[] or '*' = any(ep.subscribed_events))
  loop
    insert into public.deliveries (workspace_id, event_id, endpoint_id)
    values (v_workspace_id, v_event_id, v_endpoint_id) returning id into v_delivery_id;
    insert into public.outbox (delivery_id) values (v_delivery_id);
    v_queued := v_queued + 1;
  end loop;

  update public.api_keys set last_used_at = now() where id = v_api_key_id;
  return jsonb_build_object('http_status', 202, 'event_id', v_event_id, 'accepted', true, 'deliveries_queued', v_queued, 'duplicate', false);
end;
$$;

revoke all on function public.ingest_event(text, text, text, jsonb, text) from public, anon, authenticated;
grant execute on function public.ingest_event(text, text, text, jsonb, text) to service_role;
