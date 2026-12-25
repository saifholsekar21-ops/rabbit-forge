# Supabase delivery processor

Rabbit Forge keeps PostgreSQL as the source of truth. The existing `public.outbox` table is the durable work queue; it is not replaced by a second queue that can drift from delivery state.

## Components

- The Supabase `ingest-event` Edge Function now validates API keys and delegates to a restricted PostgreSQL function that persists event/delivery/outbox rows transactionally. The Rust API remains intact as a reference and fallback.
- `public.worker_claim_deliveries` claims due outbox rows with `FOR UPDATE SKIP LOCKED`, short leases and per-claim tokens.
- `process-deliveries` is an internal Supabase Edge Function. It claims a small batch, signs requests with HMAC-SHA256, and records success/failure through a restricted database RPC.
- `pg_cron` invokes the Edge Function once per minute through `pg_net`.
- The Rust worker is intentionally retained and can be used as a fallback. Do not run both processors concurrently against the same outbox during a cutover.

## Required Edge Function secrets

Set these in Supabase Dashboard → Edge Functions → Secrets:

- `RABBIT_FORGE_WORKER_TOKEN`: copy the generated value from Supabase Vault secret `rabbit_forge_worker_token`. Do not commit it or paste it into chat.
- `ENDPOINT_SECRET_ENCRYPTION_KEY`: the same 32-byte base64 key used when endpoint signing secrets were encrypted. It must decode to exactly 32 bytes.
- `SUPABASE_URL` and `SUPABASE_SERVICE_ROLE_KEY` are Supabase-provided runtime secrets. Never expose the service-role key in the dashboard/browser.

## Important security limitation

The Edge Function performs HTTPS-only checks, rejects literal IPs, resolves A/AAAA records, rejects private/reserved results, and disables redirects. However, the standard Edge Function `fetch()` path does not pin the validated DNS answer to the socket connection. That leaves a DNS-rebinding/TOCTOU gap. Therefore this implementation is a migration preview, **not approved for production webhook delivery** until outbound DNS pinning or an equivalent egress control is implemented and verified. Keep the Rust worker as the trusted fallback for destinations until then.

## Delivery semantics

- Delivery is at-least-once. A timeout after the remote endpoint processes a request can result in a duplicate retry.
- The database commit of an event is acceptance, not proof of delivery.
- Expired leases make interrupted work eligible for recovery.
- Redirects are rejected rather than followed.
- A 2xx response is success; other statuses and network errors are retried with bounded exponential backoff, then dead-lettered.

## Cutover checklist

1. Deploy the migration and Edge Function.
2. Set the required Edge Function secrets.
3. Verify the scheduler's authenticated invocation.
4. Test HMAC, idempotency, retry, dead-letter, replay and cross-workspace isolation.
5. Resolve the DNS pinning limitation before enabling this processor for production traffic.
6. Stop the Rust worker only after the replacement is proven; never run both against the same outbox concurrently.


## pg_net privilege note

This project currently has Supabase-managed `pg_net` 0.20.4. The `net` schema is owned by `supabase_admin`, so the project `postgres` role cannot remove the extension owner's PUBLIC ACL; attempted REVOKE statements are retained in migration history but do not change that ACL. The scheduler job runs as `postgres`, and `net` must not be added to the Data API exposed schemas. Treat direct database credentials as privileged: pg_net's request queue can temporarily contain request headers until the request is sent.

Supabase announced pg_net 1.0.0 will stop granting PUBLIC access to the `net` schema, tables and sequence, with platform rollout planned for the week of 25 January 2027. Recheck the extension version and ACLs after the project receives that upgrade: [Supabase pg_net 1.0.0 changelog](https://supabase.com/changelog/pg-net-1-0-0-stops-granting-public).
