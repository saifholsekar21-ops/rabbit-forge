# Supabase-hosted event ingestion and delivery

The Cloudflare Worker is being replaced with Supabase Edge Functions while the existing Rust services remain in the repository as a reference and fallback.

## Request path

1. Clients send `POST /functions/v1/ingest-event` with `x-api-key` and `idempotency-key`.
2. The Edge Function validates request size and shape, hashes the raw request body, and calls the restricted `public.ingest_event` database function.
3. PostgreSQL verifies the hashed API key, enforces idempotency, writes the event, creates matching delivery rows, and inserts outbox rows in one transaction.
4. The scheduled `process-deliveries` Edge Function claims outbox work using short leases and `FOR UPDATE SKIP LOCKED`.
5. Delivery outcomes are recorded atomically, with bounded exponential retry and dead-letter handling.

## Endpoints

- Event ingestion: `POST /functions/v1/ingest-event`
- Internal worker: `POST /functions/v1/process-deliveries` (custom Vault-backed bearer token; never call from browser code)

## Required configuration

The Edge Functions need Supabase-provided `SUPABASE_URL` and `SUPABASE_SERVICE_ROLE_KEY` runtime secrets. The delivery processor additionally needs:

- `RABBIT_FORGE_WORKER_TOKEN`: set this to the value stored in Vault under `rabbit_forge_worker_token`.
- `ENDPOINT_SECRET_ENCRYPTION_KEY`: the exact base64-encoded 32-byte key used to encrypt existing endpoint secrets. If no endpoint secrets exist yet, generate a new random 32-byte key and use the same value for the Rust API and Edge Function.

Never expose the service-role key, worker token, or encryption key to browser code, GitHub, or chat.

## Scheduler state

The one-minute `pg_cron` job exists but is deliberately disabled until the delivery function secrets are configured and a safe test is complete. Enable it only after those steps.

## Important security limitation

The Edge delivery function currently checks HTTPS, resolves A/AAAA records, rejects private/reserved addresses, rejects IP literals, and disables redirects. The standard Edge Function `fetch()` does not pin the validated DNS answer to the connection, leaving a DNS-rebinding/TOCTOU gap. This implementation is a preview, not production-approved for arbitrary webhook destinations, until DNS pinning or equivalent egress enforcement is verified.

## Delivery guarantees

Delivery is at-least-once, not exactly-once. A remote endpoint may process a request even if Rabbit Forge times out before recording success, so duplicates are possible. A committed event means accepted into durable storage, not delivered.
