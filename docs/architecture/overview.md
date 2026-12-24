# Architecture overview

## Intended request path

1. A client sends an event to the Rust API with a workspace API key and idempotency key.
2. The API authenticates the key, validates the payload, and writes the event and outbox record in one PostgreSQL transaction.
3. Only after commit does the API acknowledge acceptance.
4. A worker claims due outbox rows with a short lease, commits the claim, and performs the outbound HTTP request outside the transaction.
5. Each attempt is persisted. Retryable failures receive a bounded exponential-backoff schedule; exhausted deliveries enter the dead-letter queue.

## Delivery contract

The target is at-least-once delivery. A worker may crash after the destination accepts a request but before Rabbit Forge records the response. The request can then be attempted again. Each delivery therefore needs a stable ID that consumers can use for deduplication.

Ordering is best-effort initially. The system will not claim exactly-once delivery.

## Initial infrastructure

- Vercel: Next.js dashboard.
- Render: Rust API and continuously running worker.
- Supabase: PostgreSQL and Auth.
- Cloudflare: DNS, WAF, and edge rate limits.

PostgreSQL is the initial durable queue. Queue partitioning or an external broker should be introduced only when measured throughput, contention, or operational needs justify it.

## Security boundaries

- Service-role credentials remain server-side.
- Workspace authorization is enforced in the API and database.
- API keys are stored as hashes.
- Endpoint URLs must be checked against private, loopback, link-local, and metadata address ranges. DNS resolution and redirects must be handled safely at connection time.
- Webhook signing secrets are encrypted at rest and never returned after creation.
