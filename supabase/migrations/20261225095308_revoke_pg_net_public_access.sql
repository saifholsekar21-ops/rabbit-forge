-- Explicitly attempt to remove PUBLIC pg_net privileges.
-- Current Supabase pg_net 0.20.4 schema ownership prevents the project postgres
-- role from changing the extension owner's PUBLIC ACL. This is documented here
-- so the migration history does not imply that the grants were successfully removed.
revoke usage on schema net from PUBLIC;
revoke execute on function net.http_post(text, jsonb, jsonb, jsonb, integer) from PUBLIC;
revoke all on all functions in schema net from PUBLIC;
revoke all on all tables in schema net from PUBLIC;
revoke all on all sequences in schema net from PUBLIC;
