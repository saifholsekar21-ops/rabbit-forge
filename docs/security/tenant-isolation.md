# Tenant isolation and security boundaries

## Browser

The dashboard uses Supabase Auth with cookie-backed SSR sessions. The browser receives only the Supabase publishable key. The service role key and Postgres credentials must never be sent to the browser.

## Database

The initial migration enables RLS on every public application table. It explicitly revokes browser privileges before granting the minimum dashboard access. API keys and the outbox have no browser grants. Endpoint signing-secret ciphertext and nonce columns are not selectable by authenticated users.

Workspace membership helpers live in the non-exposed `private` schema. They are `SECURITY DEFINER` only to avoid recursive RLS checks, use an empty search path, check `auth.uid()` internally, and have execute permission revoked from PUBLIC and anon.

Do not use `user_metadata` as an authorization source. Workspace roles live in the database and are checked by the API and RLS policies.

## Rust services

The API validates Supabase bearer tokens with the Auth user endpoint and checks workspace membership before management actions. Public event ingestion uses a one-way SHA-256 hash of the API key.

Endpoint signing secrets are encrypted with AES-256-GCM before storage. The encryption key exists only in server environment variables. It must be the same for the API and worker and must be backed up securely; rotating it requires a deliberate secret re-encryption procedure.

The worker rejects non-HTTPS URLs, embedded URL credentials, private/reserved resolved IPs, and redirects. It pins a resolved address for the outbound request to reduce DNS-rebinding risk.

## Delivery semantics

Rabbit Forge provides at-least-once delivery, not exactly-once delivery. A destination may receive duplicates after a worker crash or ambiguous network failure. Consumers must deduplicate using the stable delivery ID.
