# Rabbit Forge

**Every event delivered. Every failure recoverable.**

Rabbit Forge is an open-source webhook delivery platform. It is being built to accept events durably, deliver them asynchronously, expose every delivery attempt, and make failures recoverable.

> **Status: migration preview — not production-ready.** The Supabase schema and two Edge Functions are deployed. The delivery scheduler is deliberately paused, there are no live API keys/endpoints/events yet, and outbound DNS pinning still needs a production-grade solution. Do not send production traffic through this preview.

## Product principles

- At-least-once delivery; never promise exactly-once delivery.
- An event is accepted only after its database transaction commits.
- Retries are observable, bounded, and configurable.
- Webhook destinations must pass strict SSRF validation.
- Workspace data is isolated at the database and API layers.
- PostgreSQL is the initial durable queue; another broker will be considered only after measurements justify it.

## Stack

| Area | Technology |
| --- | --- |
| Dashboard | Next.js, React, TypeScript |
| Design system | [Meta Astryx](https://github.com/meta/astryx) + Rabbit Forge components |
| Event ingestion and delivery processing | Supabase Edge Functions + PostgreSQL outbox | Deployed; scheduler paused pending secrets and security tests |
| Reference/fallback services | Rust, Axum, Tokio | Retained in repository; not removed |
| Persistence | Supabase PostgreSQL |
| Dashboard hosting | Vercel |
| Legacy hosted implementation | Cloudflare Worker + Queues | Retained temporarily; cleanup deferred until cutover tests pass |
| Rust service hosting | Render | No Rabbit Forge services deployed; paid blueprint was not created |
| Edge protection | Supabase Edge Functions | Cloudflare implementation retained only during cutover |
| CI | GitHub Actions |

## Repository layout

```text
apps/dashboard/       Next.js dashboard
services/api/         Rust HTTP API
services/worker/      Rust delivery worker reference/fallback
supabase/functions/   Supabase event ingestion and delivery processing
cloudflare/worker/    Legacy implementation retained during cutover
supabase/migrations/  Database schema and policies
docs/                 Architecture decisions and operations
```

## Supabase setup

Rabbit Forge uses its own dedicated Supabase project; do not reuse another application's project. Set `NEXT_PUBLIC_SUPABASE_URL` and `NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY` in `apps/dashboard/.env.local`. The migrations are already applied to the connected project. They enable RLS for every public application table, keep API keys and the outbox inaccessible to browser roles, and grant endpoint reads without exposing encrypted signing-secret columns.

The repository is connected to the dedicated Rabbit Forge Supabase project at `https://gcpcbapftwhzzrmwzfes.supabase.co`. Applied migrations: `20261224164553_initial_webhook_platform`, `20261224164612_allow_dead_letter_replay_history`, `20261225094755_supabase_delivery_processor`, `20261225094958_supabase_event_ingestion`, and `20261225095143_fix_api_key_prefix_validation`, `20261225095243_lock_down_pg_net_access`, and `20261225095308_revoke_pg_net_public_access`. Deployed Edge Functions are `ingest-event` and `process-deliveries`. The Rust services require a server-side `DATABASE_URL`, `SUPABASE_URL`, `SUPABASE_PUBLISHABLE_KEY`, and `ENDPOINT_SECRET_ENCRYPTION_KEY`. The Edge Functions use server-side Supabase runtime secrets. Configure `RABBIT_FORGE_WORKER_TOKEN` from Vault and `ENDPOINT_SECRET_ENCRYPTION_KEY` in Supabase Edge Function Secrets before enabling the scheduler. The cron job is currently disabled. The installed `pg_net` 0.20.4 is Supabase-managed; its PUBLIC ACL cannot be removed by the project `postgres` role. Keep the `net` schema out of exposed Data API schemas and treat direct database credentials as privileged. Never place these values in a `NEXT_PUBLIC_` variable. The dashboard uses `NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY`, which is designed for browser use and must always be paired with RLS.

## Local development

Prerequisites: Node.js 20+, pnpm 9+, Rust stable, and a running PostgreSQL instance for database-backed work.

```bash
pnpm install
pnpm --filter @rabbit-forge/dashboard dev
```

The dashboard is available at http://localhost:3000. Visit `/login` to create an account or sign in.

Run the API:

```bash
cargo run -p rabbit-forge-api
```

The API binds to `0.0.0.0:8080` by default (override the port with `PORT`). Check `GET /health`.

## Astryx

The dashboard uses Meta's Astryx design system (MIT) for its theme and accessible UI primitives, with project-specific components for event inspection, delivery timelines, retries, and dead-letter workflows.

Astryx is currently in beta. See its [official Next.js setup](https://github.com/meta/astryx/tree/main/packages/core#quick-start) before changing its integration.

## Delivery semantics

The intended contract is **at-least-once**. A destination can receive the same event more than once, so consumers should deduplicate using the stable delivery ID. Ordering is best-effort in the initial release.

## Roadmap

- [x] Repository foundation and service boundaries
- [x] Dashboard shell and Astryx theme integration
- [x] Rust API health endpoint
- [x] Supabase schema, RLS, and workspace authorization
- [x] Durable event ingestion and idempotency RPC
- [x] Transactional outbox and worker leases
- [x] Delivery attempts, exponential backoff, and dead-letter RPC
- [x] HMAC signing and encrypted endpoint secrets
- [ ] Production-grade DNS pinning/egress controls (required before production)
- [ ] TypeScript SDK, end-to-end tests, and hosted demo

## Security

The Edge delivery worker rejects non-HTTPS URLs, private/reserved DNS results and redirects. However, standard Edge Function `fetch()` does not pin the validated DNS answer to the socket connection, leaving a DNS-rebinding/TOCTOU gap. The delivery scheduler is paused and the worker is not approved for arbitrary production destinations until this is fixed and verified. Delivery is at-least-once; duplicates are possible after ambiguous network failures.


Do not commit credentials, service-role keys, signing secrets, or customer payloads. Security issues should be reported privately; see [SECURITY.md](SECURITY.md).

## License

Apache-2.0. See [LICENSE](LICENSE) when added.
