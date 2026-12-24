import { Client } from "pg";

interface Env {
  HYPERDRIVE: { connectionString: string };
  DELIVERY_QUEUE: Queue<DeliveryMessage>;
  SUPABASE_URL: string;
  SUPABASE_PUBLISHABLE_KEY: string;
  ENDPOINT_SECRET_ENCRYPTION_KEY: string;
}

interface DeliveryMessage {
  deliveryId: string;
}

interface EventInput {
  event_type: string;
  payload: unknown;
}

interface QueueMessage<T> {
  body: T;
  attempts: number;
  ack(): void;
  retry(options?: { delaySeconds?: number }): void;
}

interface QueueBatch<T> {
  messages: QueueMessage<T>[];
}

const json = (data: unknown, status = 200) =>
  Response.json(data, { status, headers: { "cache-control": "no-store" } });

const sha256 = async (value: string | Uint8Array): Promise<Uint8Array> => {
  const bytes = typeof value === "string" ? new TextEncoder().encode(value) : value;
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
};

const hex = (bytes: Uint8Array) =>
  [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");

function validEvent(value: unknown): value is EventInput {
  if (!value || typeof value !== "object") return false;
  const input = value as Record<string, unknown>;
  return typeof input.event_type === "string"
    && input.event_type.trim().length > 0
    && input.event_type.length <= 200
    && Object.hasOwn(input, "payload");
}

async function withDb<T>(env: Env, run: (db: Client) => Promise<T>): Promise<T> {
  const db = new Client({ connectionString: env.HYPERDRIVE.connectionString });
  await db.connect();
  try {
    return await run(db);
  } finally {
    await db.end();
  }
}

async function ingest(request: Request, env: Env): Promise<Response> {
  const apiKey = request.headers.get("x-api-key");
  const idempotencyKey = request.headers.get("idempotency-key");
  if (!apiKey || !apiKey.startsWith("rf_live_")) {
    return json({ error: "invalid_api_key" }, 401);
  }
  if (!idempotencyKey || idempotencyKey.length > 200) {
    return json({ error: "invalid_idempotency_key" }, 400);
  }

  const raw = new Uint8Array(await request.arrayBuffer());
  if (raw.byteLength > 1_048_576) return json({ error: "payload_too_large" }, 413);
  let input: unknown;
  try {
    input = JSON.parse(new TextDecoder().decode(raw));
  } catch {
    return json({ error: "invalid_json" }, 400);
  }
  if (!validEvent(input)) return json({ error: "invalid_event" }, 400);

  const keyHash = await sha256(apiKey);
  const payloadHash = await sha256(raw);
  return withDb(env, async (db) => {
    await db.query("BEGIN");
    try {
      const key = await db.query<{ workspace_id: string }>(
        "select workspace_id from public.api_keys where key_hash = $1 and revoked_at is null",
        [Buffer.from(keyHash)],
      );
      if (!key.rowCount) {
        await db.query("ROLLBACK");
        return json({ error: "invalid_api_key" }, 401);
      }
      const workspaceId = key.rows[0].workspace_id;
      const inserted = await db.query<{ id: string }>(
        "insert into public.events (workspace_id,event_type,idempotency_key,payload,payload_sha256) values ($1,$2,$3,$4,$5) on conflict (workspace_id,idempotency_key) do nothing returning id",
        [workspaceId, input.event_type.trim(), idempotencyKey, input.payload, Buffer.from(payloadHash)],
      );
      if (!inserted.rowCount) {
        const existing = await db.query<{ id: string; payload_sha256: Buffer }>(
          "select id,payload_sha256 from public.events where workspace_id=$1 and idempotency_key=$2",
          [workspaceId, idempotencyKey],
        );
        await db.query("ROLLBACK");
        if (!existing.rowCount || !existing.rows[0].payload_sha256.equals(Buffer.from(payloadHash))) {
          return json({ error: "idempotency_conflict" }, 409);
        }
        return json({ event_id: existing.rows[0].id, accepted: true, duplicate: true, deliveries_queued: 0 });
      }

      const eventId = inserted.rows[0].id;
      const endpoints = await db.query<{ id: string }>(
        "select id from public.endpoints where workspace_id=$1 and enabled=true and (subscribed_events @> array[$2]::text[] or '*'=any(subscribed_events))",
        [workspaceId, input.event_type.trim()],
      );
      let queued = 0;
      for (const endpoint of endpoints.rows) {
        const delivery = await db.query<{ id: string }>(
          "insert into public.deliveries (workspace_id,event_id,endpoint_id) values ($1,$2,$3) returning id",
          [workspaceId, eventId, endpoint.id],
        );
        await db.query("insert into public.outbox (delivery_id) values ($1)", [delivery.rows[0].id]);
        queued++;
      }
      await db.query("update public.api_keys set last_used_at=now() where key_hash=$1", [Buffer.from(keyHash)]);
      await db.query("COMMIT");
      return json({ event_id: eventId, accepted: true, duplicate: false, deliveries_queued: queued }, 202);
    } catch (error) {
      await db.query("ROLLBACK").catch(() => undefined);
      console.error("event_ingestion_failed", error instanceof Error ? error.message : "unknown");
      return json({ error: "event_ingestion_failed" }, 500);
    }
  });
}

async function deliver(message: QueueMessage<DeliveryMessage>, env: Env): Promise<void> {
  const result = await withDb(env, async (db) => {
    const query = await db.query<{
      id: string; event_id: string; event_type: string; payload: unknown;
      endpoint_url: string; ciphertext: Buffer; nonce: Buffer; attempt_count: number; max_attempts: number;
    }>(
      "select d.id,d.event_id,e.event_type,e.payload,ep.url as endpoint_url,ep.signing_secret_ciphertext as ciphertext,ep.signing_secret_nonce as nonce,d.attempt_count,d.max_attempts from public.deliveries d join public.events e on e.id=d.event_id join public.endpoints ep on ep.id=d.endpoint_id where d.id=$1 and d.status not in ('delivered','dead_lettered')",
      [message.body.deliveryId],
    );
    if (!query.rowCount) return { done: true };
    const job = query.rows[0];
    const attemptNumber = job.attempt_count + 1;
    const url = new URL(job.endpoint_url);
    if (url.protocol !== "https:" || url.username || url.password) {
      await recordFailure(db, job.id, attemptNumber, null, "destination_url_rejected", attemptNumber >= job.max_attempts);
      return { done: false };
    }

    const key = Uint8Array.from(atob(env.ENDPOINT_SECRET_ENCRYPTION_KEY), (c) => c.charCodeAt(0));
    if (key.length !== 32 || job.nonce.length !== 12) throw new Error("invalid_secret_encryption_configuration");
    const cryptoKey = await crypto.subtle.importKey("raw", key, "AES-GCM", false, ["decrypt"]);
    const secret = new Uint8Array(await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: job.nonce }, cryptoKey, job.ciphertext,
    ));
    const body = new TextEncoder().encode(JSON.stringify(job.payload));
    const timestamp = Math.floor(Date.now() / 1000).toString();
    const signed = new Uint8Array([...new TextEncoder().encode(timestamp + "."), ...body]);
    const signingKey = await crypto.subtle.importKey(
      "raw", secret, { name: "HMAC", hash: "SHA-256" }, false, ["sign"],
    );
    const signature = hex(new Uint8Array(await crypto.subtle.sign("HMAC", signingKey, signed)));

    const response = await fetch(url, {
      method: "POST",
      redirect: "manual",
      signal: AbortSignal.timeout(10_000),
      headers: {
        "content-type": "application/json",
        "x-rabbit-forge-event": job.event_type,
        "x-rabbit-forge-event-id": job.event_id,
        "x-rabbit-forge-delivery-id": job.id,
        "x-rabbit-forge-signature": `t=${timestamp},v1=${signature}`,
      },
      body,
    });

    if (response.status >= 200 && response.status < 300) {
      await db.query("BEGIN");
      await db.query(
        "insert into public.delivery_attempts (delivery_id,attempt_number,status,status_code) values ($1,$2,'delivered',$3)",
        [job.id, attemptNumber, response.status],
      );
      await db.query(
        "update public.deliveries set status='delivered',attempt_count=$2,last_status_code=$3,delivered_at=now() where id=$1",
        [job.id, attemptNumber, response.status],
      );
      await db.query("COMMIT");
      return { done: true };
    }
    await recordFailure(db, job.id, attemptNumber, response.status, `http_${response.status}`, attemptNumber >= job.max_attempts);
    return { done: false };
  });

  if (result.done) message.ack();
  else if (message.attempts + 1 >= 8) message.ack();
  else message.retry({ delaySeconds: Math.min(2 ** (message.attempts + 1) * 2, 3600) });
}

async function recordFailure(
  db: Client, deliveryId: string, attempt: number, statusCode: number | null,
  reason: string, exhausted: boolean,
): Promise<void> {
  await db.query("BEGIN");
  await db.query(
    "insert into public.delivery_attempts (delivery_id,attempt_number,status,status_code,error) values ($1,$2,$3,$4,$5) on conflict (delivery_id,attempt_number) do nothing",
    [deliveryId, attempt, exhausted ? "failed" : "retrying", statusCode, reason],
  );
  if (exhausted) {
    const row = await db.query<{ workspace_id: string }>(
      "update public.deliveries set status='dead_lettered',attempt_count=$2,last_status_code=$3,last_error=$4 where id=$1 returning workspace_id",
      [deliveryId, attempt, statusCode, reason],
    );
    if (row.rowCount) {
      await db.query(
        "insert into public.dead_letters (workspace_id,delivery_id,reason) values ($1,$2,$3) on conflict do nothing",
        [row.rows[0].workspace_id, deliveryId, reason],
      );
    }
  } else {
    await db.query(
      "update public.deliveries set status='retrying',attempt_count=$2,last_status_code=$3,last_error=$4 where id=$1",
      [deliveryId, attempt, statusCode, reason],
    );
  }
  await db.query("COMMIT");
}

async function dispatchOutbox(env: Env): Promise<void> {
  const claimed = await withDb(env, async (db) => {
    await db.query("BEGIN");
    const rows = await db.query<{ id: number; delivery_id: string }>(
      `with candidates as (
         select id from public.outbox
         where (status='pending' and available_at <= now())
            or (status='processing' and lease_until < now())
         order by id
         for update skip locked
         limit 100
       )
       update public.outbox o
       set status='processing', lease_until=now()+interval '2 minutes', lease_token=gen_random_uuid()
       from candidates c where o.id=c.id
       returning o.id,o.delivery_id`,
    );
    await db.query("COMMIT");
    return rows.rows;
  });

  for (let offset = 0; offset < claimed.length; offset += 100) {
    const batch = claimed.slice(offset, offset + 100);
    try {
      await env.DELIVERY_QUEUE.sendBatch(batch.map((row) => ({ body: { deliveryId: row.delivery_id } })));
      await withDb(env, async (db) => {
        await db.query(
          "update public.outbox set status='completed',lease_until=null,lease_token=null where id = any($1::bigint[])",
          [batch.map((row) => row.id)],
        );
      });
    } catch (error) {
      await withDb(env, async (db) => {
        await db.query(
          "update public.outbox set status='pending',available_at=now()+interval '30 seconds',lease_until=null,lease_token=null where id = any($1::bigint[])",
          [batch.map((row) => row.id)],
        );
      });
      console.error("outbox_dispatch_failed", error instanceof Error ? error.message : "unknown");
    }
  }
}

export default {
  async scheduled(_controller: ScheduledController, env: Env, ctx: ExecutionContext): Promise<void> {
    ctx.waitUntil(dispatchOutbox(env));
  },

  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (request.method === "GET" && url.pathname === "/health") {
      return json({ service: "rabbit-forge-cloudflare", status: "ok" });
    }
    if (request.method === "POST" && url.pathname === "/v1/events") {
      return ingest(request, env);
    }
    return json({ error: "not_found" }, 404);
  },

  async queue(batch: QueueBatch<DeliveryMessage>, env: Env): Promise<void> {
    for (const message of batch.messages) {
      try {
        await deliver(message, env);
      } catch (error) {
        console.error("delivery_processing_failed", error instanceof Error ? error.message : "unknown");
        message.retry({ delaySeconds: Math.min(2 ** (message.attempts + 1) * 2, 3600) });
      }
    }
  },
};
