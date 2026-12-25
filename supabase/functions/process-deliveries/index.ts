// Rabbit Forge Supabase delivery processor.
// Internal scheduler only. Do not expose this function as a public API.
const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
  });

const encoder = new TextEncoder();

function constantTimeEqual(a: string, b: string): boolean {
  const aa = encoder.encode(a);
  const bb = encoder.encode(b);
  let diff = aa.length ^ bb.length;
  const size = Math.max(aa.length, bb.length);
  for (let i = 0; i < size; i++) diff |= (aa[i] ?? 0) ^ (bb[i] ?? 0);
  return diff === 0;
}

function fromBase64(value: string): Uint8Array {
  const binary = atob(value);
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function stableJson(value: unknown): string {
  if (Array.isArray(value)) return "[" + value.map(stableJson).join(",") + "]";
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    return "{" + Object.keys(record).sort().map((key) =>
      JSON.stringify(key) + ":" + stableJson(record[key])
    ).join(",") + "}";
  }
  return JSON.stringify(value);
}

function isPublicIpv4(ip: string): boolean {
  const parts = ip.split(".").map(Number);
  if (parts.length !== 4 || parts.some((part) => !Number.isInteger(part) || part < 0 || part > 255)) return false;
  const [a, b, c] = parts;
  if (a === 0 || a === 10 || a === 127 || a >= 224) return false;
  if (a === 100 && b >= 64 && b <= 127) return false;
  if (a === 169 && b === 254) return false;
  if (a === 172 && b >= 16 && b <= 31) return false;
  if (a === 192 && (b === 168 || (b === 0 && c === 0) || (b === 0 && c === 2) || (b === 88 && c === 99) || (b === 想)) return false;
  if (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) return false;
  if (a === 203 && b === 0 && c === 113) return false;
  if (a === 255) return false;
  return true;
}

function isPublicIpv6(ip: string): boolean {
  const value = ip.toLowerCase().split("%")[0];
  if (value === "::" || value === "::1" || value.startsWith("fc") || value.startsWith("fd") ||
      value.startsWith("fe8") || value.startsWith("fe9") || value.startsWith("fea") ||
      value.startsWith("feb") || value.startsWith("ff") || value.startsWith("2001:db8")) return false;
  if (value.startsWith("::ffff:")) {
    const mapped = value.slice(7);
    return mapped.includes(".") ? isPublicIpv4(mapped) : false;
  }
  return value.startsWith("2") || value.startsWith("3");
}

async function assertPublicDestination(rawUrl: string): Promise<URL> {
  const url = new URL(rawUrl);
  if (url.protocol !== "https:" || url.username || url.password || url.hash) {
    throw new Error("destination must be an HTTPS URL without embedded credentials or fragments");
  }
  const hostname = url.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  if (!hostname || hostname === "localhost" || hostname.endsWith(".localhost") || hostname.endsWith(".local")) {
    throw new Error("destination hostname is not publicly routable");
  }
  if (/^[0-9.]+$/.test(hostname) || hostname.includes(":")) {
    const publicLiteral = hostname.includes(":") ? isPublicIpv6(hostname) : isPublicIpv4(hostname);
    if (!publicLiteral) throw new Error("destination resolves to a private or reserved address");
    throw new Error("IP-literal destinations are not supported; use a verified public DNS hostname");
  }

  let addresses: string[] = [];
  try {
    const [v4, v6] = await Promise.all([
      Deno.resolveDns(hostname, "A").catch(() => [] as string[]),
      Deno.resolveDns(hostname, "AAAA").catch(() => [] as string[]),
    ]);
    addresses = [...v4, ...v6];
  } catch {
    throw new Error("destination DNS lookup failed");
  }
  if (addresses.length === 0) throw new Error("destination hostname has no A or AAAA records");
  for (const address of addresses) {
    const publicAddress = address.includes(":") ? isPublicIpv6(address) : isPublicIpv4(address);
    if (!publicAddress) throw new Error("destination DNS includes a private or reserved address");
  }
  return url;
}

async function decryptSigningSecret(ciphertextB64: string, nonceB64: string, keyB64: string): Promise<Uint8Array> {
  const keyBytes = fromBase64(keyB64);
  if (keyBytes.length !== 32) throw new Error("endpoint encryption key must decode to exactly 32 bytes");
  const key = await crypto.subtle.importKey("raw", keyBytes, { name: "AES-GCM" }, false, ["decrypt"]);
  const clear = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: fromBase64(nonceB64) },
    key,
    fromBase64(ciphertextB64),
  );
  return new Uint8Array(clear);
}

async function signPayload(secret: Uint8Array, timestamp: number, body: string): Promise<string> {
  const key = await crypto.subtle.importKey("raw", secret, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const signed = encoder.encode(String(timestamp) + "." + body);
  const signature = new Uint8Array(await crypto.subtle.sign("HMAC", key, signed));
  return "t=" + timestamp + ",v1=" + toHex(signature);
}

async function rpc<T>(baseUrl: string, serviceKey: string, name: string, args: Record<string, unknown>): Promise<T> {
  const response = await fetch(baseUrl + "/rest/v1/rpc/" + name, {
    method: "POST",
    headers: {
      "apikey": serviceKey,
      "authorization": "Bearer " + serviceKey,
      "content-type": "application/json",
    },
    body: JSON.stringify(args),
  });
  if (!response.ok) {
    const detail = (await response.text()).slice(0, 1000);
    throw new Error("database RPC " + name + " failed (" + response.status + "): " + detail);
  }
  return await response.json() as T;
}

Deno.serve(async (request: Request) => {
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);

  const expectedToken = Deno.env.get("RABBIT_FORGE_WORKER_TOKEN") ?? "";
  const suppliedToken = (request.headers.get("authorization") ?? "").replace(/^Bearer\s+/i, "");
  if (!expectedToken || !constantTimeEqual(suppliedToken, expectedToken)) {
    return json({ error: "unauthorized" }, 401);
  }

  const supabaseUrl = Deno.env.get("SUPABASE_URL") ?? "";
  const serviceKey = Deno.env.get("SUPABASE_SERVICE_ROLE_KEY") ?? "";
  const encryptionKey = Deno.env.get("ENDPOINT_SECRET_ENCRYPTION_KEY") ?? "";
  if (!supabaseUrl || !serviceKey || !encryptionKey) {
    return json({ error: "worker_not_configured" }, 503);
  }

  let batchSize = 5;
  try {
    const body = await request.json();
    if (Number.isInteger(body?.batch_size)) batchSize = Math.max(1, Math.min(5, body.batch_size));
  } catch {
    // The scheduled caller may omit a body; use the bounded default.
  }

  const workerId = "supabase-edge-" + crypto.randomUUID();
  let jobs: Record<string, unknown>[];
  try {
    jobs = await rpc<Record<string, unknown>[]>(supabaseUrl, serviceKey, "worker_claim_deliveries", {
      p_worker_id: workerId,
      p_batch_size: batchSize,
      p_lease_seconds: 45,
    });
  } catch (error) {
    return json({ error: "claim_failed", detail: String(error).slice(0, 500) }, 500);
  }

  let processed = 0;
  let delivered = 0;
  let failedOrRetried = 0;
  for (const job of jobs ?? []) {
    const started = Date.now();
    let statusCode: number | null = null;
    let failure: string | null = null;
    try {
      const url = await assertPublicDestination(String(job.endpoint_url));
      const secret = await decryptSigningSecret(
        String(job.secret_ciphertext_b64),
        String(job.secret_nonce_b64),
        encryptionKey,
      );
      const payload = stableJson(job.payload);
      const timestamp = Math.floor(Date.now() / 1000);
      const signature = await signPayload(secret, timestamp, payload);
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), 8000);
      try {
        const response = await fetch(url, {
          method: "POST",
          redirect: "manual",
          signal: controller.signal,
          headers: {
            "content-type": "application/json",
            "x-rabbit-forge-event": String(job.event_type),
            "x-rabbit-forge-event-id": String(job.event_id),
            "x-rabbit-forge-delivery-id": String(job.delivery_id),
            "x-rabbit-forge-signature": signature,
          },
          body: payload,
        });
        statusCode = response.status;
        await response.body?.cancel();
        if (statusCode < 200 || statusCode >= 300) {
          failure = statusCode >= 300 && statusCode < 400
            ? "destination redirect rejected"
            : "destination returned HTTP " + statusCode;
        }
      } finally {
        clearTimeout(timeout);
      }
    } catch (error) {
      failure = error instanceof Error && error.name === "AbortError"
        ? "destination request timed out"
        : String(error).slice(0, 1000);
    }

    const durationMs = Math.max(0, Date.now() - started);
    try {
      const recorded = await rpc<boolean>(supabaseUrl, serviceKey, "worker_record_delivery_result", {
        p_outbox_id: Number(job.outbox_id),
        p_delivery_id: String(job.delivery_id),
        p_lease_token: String(job.lease_token),
        p_status_code: statusCode,
        p_duration_ms: durationMs,
        p_error: failure,
        p_response_excerpt: null,
      });
      if (recorded) {
        processed++;
        if (failure === null && statusCode !== null && statusCode >= 200 && statusCode < 300) delivered++;
        else failedOrRetried++;
      }
    } catch {
      // The lease will expire and the existing durable outbox will make the job eligible again.
    }
  }

  return json({ ok: true, worker_id: workerId, claimed: jobs?.length ?? 0, processed, delivered, failed_or_retried: failedOrRetried });
});
