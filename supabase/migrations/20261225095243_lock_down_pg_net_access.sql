-- Attempt to restrict pg_net to the server-side scheduler.
-- Note: on this Supabase project the net schema is owned by supabase_admin,
-- so the project postgres role cannot remove the extension owner's PUBLIC ACL.
-- The cron job runs as postgres; keep the net schema out of exposed Data API schemas.
revoke all on schema net from public, anon, authenticated;
revoke all on all functions in schema net from public, anon, authenticated;
revoke all on all tables in schema net from public, anon, authenticated;
revoke all on all sequences in schema net from public, anon, authenticated;
grant usage on schema net to postgres;
grant execute on function net.http_post(text, jsonb, jsonb, jsonb, integer) to postgres;
