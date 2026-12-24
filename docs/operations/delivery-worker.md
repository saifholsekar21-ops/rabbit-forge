# Delivery worker operations

The worker is a continuously running Rust process. It claims one due outbox row in a short transaction using `FOR UPDATE SKIP LOCKED`, writes a 45-second lease, and commits before making an outbound HTTP request.

## Delivery behavior

- Only HTTPS destinations are accepted by the API.
- Before dispatch, the worker resolves the hostname, rejects private/reserved IP addresses, and pins the resolved address for the request.
- Redirects are disabled to prevent redirect-based SSRF bypasses.
- Requests time out after 10 seconds.
- Any 2xx response is successful. Other HTTP responses and network failures are retried.
- Retry delay is exponential and capped at one hour.
- Each attempt is persisted before the outbox row is finalized.
- Exhausted deliveries are moved to the dead-letter queue.
- A manual replay starts a new bounded cycle without deleting prior attempt history.

The delivery contract is at-least-once. A worker can crash after a destination accepts a request but before Rabbit Forge commits the success record. The lease then expires and the event may be delivered again. Consumers should deduplicate by `x-rabbit-forge-delivery-id`.

## Signature

The worker signs the exact request body bytes with HMAC-SHA256. The signed message is:

```text
<unix_timestamp>.<request_body>
```

Header:

```text
x-rabbit-forge-signature: t=<unix_timestamp>,v1=<hex_digest>
```

Also sent:

- `x-rabbit-forge-event`
- `x-rabbit-forge-event-id`
- `x-rabbit-forge-delivery-id`

Receivers should verify the HMAC using a constant-time comparison and reject timestamps outside a short tolerance window. The dashboard must display each endpoint's signing secret only at creation time.

## Required Render services

Create separate continuously running services from the same repository:

- API: build `cargo build --release -p rabbit-forge-api`; start `./target/release/rabbit-forge-api`.
- Worker: build `cargo build --release -p rabbit-forge-worker`; start `./target/release/rabbit-forge-worker`.

Both require `DATABASE_URL`. The API also requires `SUPABASE_URL`, `SUPABASE_PUBLISHABLE_KEY`, and `ENDPOINT_SECRET_ENCRYPTION_KEY`. The worker requires the same `ENDPOINT_SECRET_ENCRYPTION_KEY`. Generate a fresh random 32-byte encryption key, base64-encode it, and set it as a secret environment variable in both services. Never commit it.

A sleeping/free web service is not suitable for a continuously running delivery worker. Verify worker uptime and database connection limits before production use.
