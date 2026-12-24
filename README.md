# Rabbit Forge

**Every event delivered. Every failure recoverable.**

Rabbit Forge is an open-source webhook delivery platform. It is being built to accept events durably, deliver them asynchronously, expose every delivery attempt, and make failures recoverable.

> **Development status:** early implementation. This repository currently contains the application foundation and API health endpoint. The initial schema, RLS policies, SSR authentication flow, transactional event ingestion, endpoint/API-key creation, leased delivery worker, bounded retries, HMAC signatures, and dead-letter replay paths are in the repository. They are not production-ready until a dedicated Supabase project is provisioned, the migration is applied, integration tests are run against PostgreSQL, and deployment/security verification is complete.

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
| API and workers | Rust, Axum, Tokio |
| Persistence | Supabase PostgreSQL |
| Dashboard hosting | Vercel |
| API and worker hosting | Render |
| Edge protection | Cloudflare |
| CI | GitHub Actions |

## Repository layout

```text
apps/dashboard/       Next.js dashboard
services/api/         Rust HTTP API
services/worker/      Delivery worker (next implementation milestone)
supabase/migrations/  Database schema and policies
docs/                 Architecture decisions and operations
```

## Supabase setup

Create a dedicated Supabase project for Rabbit Forge; do not reuse another application's project. Set `NEXT_PUBLIC_SUPABASE_URL` and `NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY` in `apps/dashboard/.env.local`. Apply the SQL in `supabase/migrations/` to that dedicated project after reviewing it. The migration enables RLS for every public table, keeps API keys and the outbox inaccessible to browser roles, and grants endpoint reads without exposing encrypted signing-secret columns.

The current repository has not been connected to a Rabbit Forge Supabase project. The Rust services require a server-side `DATABASE_URL`, `SUPABASE_URL`, `SUPABASE_PUBLISHABLE_KEY`, and `ENDPOINT_SECRET_ENCRYPTION_KEY`. Configure the same database URL and encryption key for the API and worker in Render. Never place these values in a `NEXT_PUBLIC_` variable. The dashboard uses `NEXT_PUBLIC_SUPABASE_PUBLISHABLE_KEY`, which is designed for browser use and must always be paired with RLS.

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
- [ ] Supabase schema, RLS, and workspace authorization
- [ ] Durable event ingestion and idempotency
- [ ] Transactional outbox and worker leases
- [ ] Delivery attempts, exponential backoff, and dead-letter queue
- [ ] HMAC signing, secret rotation, and SSRF defenses
- [ ] TypeScript SDK, end-to-end tests, and hosted demo

## Security

Do not commit credentials, service-role keys, signing secrets, or customer payloads. Security issues should be reported privately; see [SECURITY.md](SECURITY.md).

## License

Apache-2.0. See [LICENSE](LICENSE) when added.
