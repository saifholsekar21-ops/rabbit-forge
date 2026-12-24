# Event ingestion API

## Request

`POST /v1/events`

Headers:

- `x-api-key: rf_live_...`
- `Idempotency-Key: <stable caller-generated key>`
- `Content-Type: application/json`

Body:

```json
{
  "event_type": "invoice.payment_succeeded",
  "payload": {
    "invoice_id": "inv_123",
    "amount": 4900
  }
}
```

The API hashes the API key with SHA-256 and looks it up in `api_keys`. It writes the event, matching delivery rows, and outbox rows in one PostgreSQL transaction. It returns `202 Accepted` only after commit.

A repeated idempotency key with the same body returns the original event ID. Reusing the key with a different body returns `409 Conflict`. The current hash is over the raw request bytes, so callers should reuse the exact serialized request body for retries.

## Management endpoints

These routes require a Supabase access token in `Authorization: Bearer <access_token>` and a workspace role check:

- `POST /v1/workspaces/{workspace_id}/api-keys` — owner/admin; returns the generated API key once.
- `POST /v1/workspaces/{workspace_id}/endpoints` — owner/admin/developer; returns the signing secret once.
- `POST /v1/deliveries/{delivery_id}/replay` — owner/admin/developer; starts another bounded retry cycle for an unreplayed dead letter.

The API validates management sessions with Supabase Auth's user endpoint. It does not trust browser-provided user IDs or user-editable metadata for authorization.

## Response semantics

- `202`: event transaction committed.
- `200`: idempotent duplicate of an already accepted event.
- `409`: idempotency key reused with a different body.
- `401`: missing or invalid API key/session.
- `403`: user lacks the required workspace role.
- `503`: database or Supabase Auth is not configured/available.

Acceptance means persisted by Rabbit Forge, not delivered to the destination.
