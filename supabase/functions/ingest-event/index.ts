// Public event-ingestion endpoint. Authentication is by Rabbit Forge API key,
// never by a browser-supplied Supabase service key.
const encoder = new TextEncoder();

function reply(body: unknown, status: number): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
  });
}

async function callRpc<T>(baseUrl: string, serviceKey: string, args: Record<string, unknown>): Promise<T> {
  const response = await fetch(baseUrl + "/rest/v1/rpc/ingest_event", {
    method: "POST",
    headers: {
      "apikey": serviceKey,
      "authorization": "Bearer " + serviceKey,
      "content-type": "application/json",
    },
    body: JSON.stringify(args),
  });
  if (!response.ok) {
    // Do not echo database response bodies to public callers.
    throw new Error("ingest database RPC failed with HTTP " + response.status);
  }
  return await response.json() as T;
}

function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

Deno.serve(async (request: Request) => {
  if (request.method !== "POST") return reply({ error: "method_not_allowed" }, 405);

  const apiKey = request.headers.get("x-api-key") ?? "";
  if (!apiKey.startsWith("rf_live_") || encoder.encode(apiKey).length < 32) {
    return reply({ error: "invalid_api_key", message: "A valid x-api-key header is required." }, 401);
  }

  const idempotencyKey = request.headers.get("idempotency-key") ?? "";
  const idempotencyBytes = encoder.encode(idempotencyKey);
  if (idempotencyBytes.length < 1 || idempotencyBytes.length > 200) {
    return reply({ error: "invalid_idempotency_key", message: "Provide an Idempotency-Key header of 1–200 characters." }, 400);
  }

  const declaredLength = Number(request.headers.get("content-length") ?? "0");
  if (declaredLength > 1_048_576) {
    return reply({ error: "payload_too_large", message: "Request body cannot exceed 1 MiB." }, 413);
  }

  let rawBody: Uint8Array;
  try {
    rawBody = new Uint8Array(await request.arrayBuffer());
  } catch {
    return reply({ error: "invalid_body", message: "Could not read request body." }, 400);
  }
  if (rawBody.length === 0 || rawBody.length > 1_048_576) {
    return reply({ error: rawBody.length > 1_048_576 ? "payload_too_large" : "invalid_body" }, rawBody.length > 1_048_576 ? 413 : 400);
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder().decode(rawBody));
  } catch {
    return reply({ error: "invalid_json", message: "Request body must be valid JSON." }, 400);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return reply({ error: "invalid_json", message: "Request body must be a JSON object." }, 400);
  }
  const input = parsed as Record<string, unknown>;

  const eventType = typeof input.event_type === "string" ? input.event_type.trim() : "";
  if (!eventType || encoder.encode(eventType).length > 200) {
    return reply({ error: "invalid_event_type", message: "event_type must contain 1–200 characters." }, 400);
  }
  if (!Object.prototype.hasOwnProperty.call(input, "payload")) {
    return reply({ error: "invalid_payload", message: "A payload property is required." }, 400);
  }

  const baseUrl = Deno.env.get("SUPABASE_URL") ?? "";
  const serviceKey = Deno.env.get("SUPABASE_SERVICE_ROLE_KEY") ?? "";
  if (!baseUrl || !serviceKey) return reply({ error: "ingest_not_configured" }, 503);

  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", rawBody));
  try {
    const result = await callRpc<Record<string, unknown>>(baseUrl, serviceKey, {
      p_api_key: apiKey,
      p_idempotency_key: idempotencyKey,
      p_event_type: eventType,
      p_payload: input.payload,
      p_payload_sha256_hex: toHex(digest),
    });
    const status = Number(result.http_status ?? 500);
    const { http_status: _httpStatus, ...body } = result;
    return reply(body, status >= 200 && status <= 599 ? status : 500);
  } catch {
    return reply({ error: "ingest_unavailable", message: "Event ingestion is temporarily unavailable." }, 503);
  }
});
