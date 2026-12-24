# Rabbit Forge Cloudflare Delivery Worker

This Worker is the free-tier hosted delivery path. The existing Rust API and worker remain in `services/` as the self-hosted implementation.

## Current scope

- `GET /health` health response.
- `POST /v1/events` API-key authenticated event ingestion.
- PostgreSQL persistence through Cloudflare Hyperdrive.
- Cloudflare Queues producer/consumer for asynchronous webhook delivery.
- HMAC-SHA256 signatures and AES-256-GCM endpoint-secret decryption.
- Idempotency-key conflict detection.

## Required Cloudflare resources

Create these resources in the Rabbit Forge Cloudflare account:

1. Queue `rabbit-forge-deliveries`.
2. Queue `rabbit-forge-dead-letters`.
3. Hyperdrive configuration named `rabbit-forge-db` connected to the Rabbit Forge Supabase PostgreSQL database.
4. Worker secrets: `SUPABASE_URL`, `SUPABASE_PUBLISHABLE_KEY`, and `ENDPOINT_SECRET_ENCRYPTION_KEY`.

Copy `wrangler.toml.example` to `wrangler.toml`, then add the Hyperdrive ID returned by Cloudflare. Do not commit database credentials or secrets.

## Free-tier constraints

Cloudflare Workers Free currently allows 100,000 requests/day and 10 ms CPU per invocation. Queues Free currently includes 10,000 operations/day and 24-hour message retention. This is suitable for a small demo, not a production SLA. See the official Cloudflare limits and pricing pages.

## Important hardening still required before production

The first implementation intentionally is not marked production-ready. In particular:

- Add DNS/IP pinning or a controlled egress proxy to prevent DNS-rebinding SSRF; URL scheme checks alone are insufficient.
- Make event persistence and queue publication crash-safe with a transactional outbox dispatcher. The current direct publish after database commit has a failure window.
- Add workspace dashboard management endpoints, endpoint secret rotation, and a full replay/DLQ lifecycle.
- Add integration tests against a disposable PostgreSQL database and Cloudflare Queues.
- Align queue retry exhaustion with persisted attempt counters and ensure each retry is recorded exactly once.
