use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use base64::{engine::general_purpose::STANDARD, Engine};
use hmac::{Hmac, Mac};
use reqwest::{redirect::Policy, Client};
use serde_json::Value;
use sha2::Sha256;
use sqlx::{postgres::PgPoolOptions, FromRow, PgPool};
use std::{env, net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr}, time::Duration};
use tokio::{net::lookup_host, time::sleep};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use url::Url;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

#[derive(FromRow)]
struct Job {
    outbox_id: i64,
    delivery_id: Uuid,
    workspace_id: Uuid,
    event_id: Uuid,
    event_type: String,
    payload: Value,
    endpoint_url: String,
    secret_ciphertext: Vec<u8>,
    secret_nonce: Vec<u8>,
    attempt_count: i32,
    max_attempts: i32,
}

struct Claim {
    job: Job,
    lease_token: Uuid,
}

enum DeliveryResult {
    Delivered { status_code: i32, duration_ms: i32 },
    Failed { status_code: Option<i32>, duration_ms: i32, message: String },
}

fn decrypt_secret(ciphertext: &[u8], nonce: &[u8], key: &[u8]) -> Result<Vec<u8>, String> {
    if key.len() != 32 || nonce.len() != 12 {
        return Err("invalid endpoint secret encryption configuration".to_owned());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "invalid encryption key".to_owned())?;
    cipher.decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| "endpoint signing secret could not be decrypted".to_owned())
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_ipv4(ip),
        IpAddr::V6(ip) => {
            let octets = ip.octets();
            // Only global-unicast 2000::/3 is allowed. This excludes loopback,
            // link-local, unique-local, multicast, IPv4-mapped and unspecified ranges.
            (octets[0] & 0xe0) == 0x20 && !ip.is_loopback() && !ip.is_multicast()
                && !(octets[0] == 0x20 && octets[1] == 0x01 && octets[2] == 0x0d && octets[3] == 0xb8)
        }
    }
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_broadcast()
        || ip.is_multicast() || ip.is_unspecified()
        || a == 0 || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

async fn safe_client(raw_url: &str) -> Result<Client, String> {
    let url = Url::parse(raw_url).map_err(|_| "endpoint URL is invalid".to_owned())?;
    if url.scheme() != "https" || url.username() != "" || url.password().is_some() || url.host_str().is_none() {
        return Err("webhook destinations must use HTTPS and cannot contain embedded credentials".to_owned());
    }
    let host = url.host_str().ok_or_else(|| "endpoint host is missing".to_owned())?;
    let port = url.port_or_known_default().unwrap_or(443);

    let addresses: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        lookup_host((host, port)).await.map_err(|_| "endpoint DNS lookup failed".to_owned())?.collect()
    };
    if addresses.is_empty() || addresses.iter().any(|address| !public_ip(address.ip())) {
        return Err("endpoint resolves to a non-public IP address; request blocked".to_owned());
    }

    let mut builder = Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(Policy::none());
    if host.parse::<IpAddr>().is_err() {
        builder = builder.resolve(host, addresses[0]);
    }
    builder.build().map_err(|_| "could not initialize outbound HTTP client".to_owned())
}

async fn deliver(job: &Job, encryption_key: &[u8]) -> DeliveryResult {
    let started = std::time::Instant::now();
    let secret = match decrypt_secret(&job.secret_ciphertext, &job.secret_nonce, encryption_key) {
        Ok(secret) => secret,
        Err(message) => return DeliveryResult::Failed { status_code: None, duration_ms: 0, message },
    };
    let client = match safe_client(&job.endpoint_url).await {
        Ok(client) => client,
        Err(message) => return DeliveryResult::Failed { status_code: None, duration_ms: 0, message },
    };
    let body = match serde_json::to_vec(&job.payload) {
        Ok(body) => body,
        Err(_) => return DeliveryResult::Failed { status_code: None, duration_ms: 0, message: "event payload could not be serialized".to_owned() },
    };
    let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let signed = [timestamp.to_string().as_bytes(), b".", body.as_slice()].concat();
    let mut mac = match HmacSha256::new_from_slice(&secret) {
        Ok(mac) => mac,
        Err(_) => return DeliveryResult::Failed { status_code: None, duration_ms: 0, message: "signing secret is invalid".to_owned() },
    };
    mac.update(&signed);
    let signature = format!("t={timestamp},v1={}", hex::encode(mac.finalize().into_bytes()));

    let response = client.post(&job.endpoint_url)
        .header("content-type", "application/json")
        .header("x-rabbit-forge-event", &job.event_type)
        .header("x-rabbit-forge-event-id", job.event_id.to_string())
        .header("x-rabbit-forge-delivery-id", job.delivery_id.to_string())
        .header("x-rabbit-forge-signature", signature)
        .body(body)
        .send()
        .await;

    let duration_ms = started.elapsed().as_millis().min(i32::MAX as u128) as i32;
    match response {
        Ok(response) => {
            let status = response.status().as_u16() as i32;
            if (200..300).contains(&status) {
                DeliveryResult::Delivered { status_code: status, duration_ms }
            } else {
                DeliveryResult::Failed { status_code: Some(status), duration_ms, message: format!("destination returned HTTP {status}") }
            }
        }
        Err(error) => DeliveryResult::Failed {
            status_code: None,
            duration_ms,
            message: if error.is_timeout() { "destination request timed out".to_owned() } else { "destination request failed".to_owned() },
        },
    }
}

async fn claim_one(pool: &PgPool, worker_id: &str) -> Result<Option<Claim>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let job = sqlx::query_as::<_, Job>(
        "select o.id as outbox_id, d.id as delivery_id, d.workspace_id, d.event_id, e.event_type, e.payload, ep.url as endpoint_url, ep.signing_secret_ciphertext as secret_ciphertext, ep.signing_secret_nonce as secret_nonce, d.attempt_count, d.max_attempts from public.outbox o join public.deliveries d on d.id = o.delivery_id join public.events e on e.id = d.event_id join public.endpoints ep on ep.id = d.endpoint_id where ((o.status = 'pending' and o.available_at <= now()) or (o.status = 'processing' and o.lease_until < now())) and d.status not in ('delivered','dead_lettered') order by o.available_at, o.id for update of o skip locked limit 1"
    ).fetch_optional(&mut *tx).await?;

    let Some(job) = job else {
        tx.commit().await?;
        return Ok(None);
    };

    let lease_token = Uuid::new_v4();
    sqlx::query("update public.outbox set status = 'processing', lease_until = now() + interval '45 seconds', lease_token = $2, worker_id = $3 where id = $1")
        .bind(job.outbox_id).bind(lease_token).bind(worker_id).execute(&mut *tx).await?;
    sqlx::query("update public.deliveries set status = 'processing', lease_until = now() + interval '45 seconds', lease_token = $2 where id = $1")
        .bind(job.delivery_id).bind(lease_token).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(Claim { job, lease_token }))
}

async fn record_result(pool: &PgPool, claim: Claim, result: DeliveryResult) -> Result<(), sqlx::Error> {
    let job = claim.job;
    let attempt_number = job.attempt_count + 1;
    let mut tx = pool.begin().await?;

    match result {
        DeliveryResult::Delivered { status_code, duration_ms } => {
            sqlx::query("insert into public.delivery_attempts (delivery_id, attempt_number, status, status_code, duration_ms) values ($1, $2, 'delivered', $3, $4)")
                .bind(job.delivery_id).bind(attempt_number).bind(status_code).bind(duration_ms).execute(&mut *tx).await?;
            sqlx::query("update public.deliveries set status = 'delivered', attempt_count = $2, last_status_code = $3, last_error = null, delivered_at = now(), lease_until = null, lease_token = null where id = $1 and lease_token = $4")
                .bind(job.delivery_id).bind(attempt_number).bind(status_code).bind(claim.lease_token).execute(&mut *tx).await?;
            sqlx::query("update public.outbox set status = 'completed', lease_until = null, lease_token = null where delivery_id = $1 and lease_token = $2")
                .bind(job.delivery_id).bind(claim.lease_token).execute(&mut *tx).await?;
        }
        DeliveryResult::Failed { status_code, duration_ms, message } => {
            let exhausted = attempt_number >= job.max_attempts;
            let status = if exhausted { "failed" } else { "retrying" };
            sqlx::query("insert into public.delivery_attempts (delivery_id, attempt_number, status, status_code, duration_ms, error) values ($1, $2, $3, $4, $5, $6)")
                .bind(job.delivery_id).bind(attempt_number).bind(status).bind(status_code).bind(duration_ms).bind(&message).execute(&mut *tx).await?;

            if exhausted {
                sqlx::query("update public.deliveries set status = 'dead_lettered', attempt_count = $2, last_status_code = $3, last_error = $4, lease_until = null, lease_token = null where id = $1 and lease_token = $5")
                    .bind(job.delivery_id).bind(attempt_number).bind(status_code).bind(&message).bind(claim.lease_token).execute(&mut *tx).await?;
                sqlx::query("insert into public.dead_letters (workspace_id, delivery_id, reason) values ($1, $2, $3) on conflict (delivery_id) do nothing")
                    .bind(job.workspace_id).bind(job.delivery_id).bind(&message).execute(&mut *tx).await?;
                sqlx::query("update public.outbox set status = 'dead_lettered', lease_until = null, lease_token = null where delivery_id = $1 and lease_token = $2")
                    .bind(job.delivery_id).bind(claim.lease_token).execute(&mut *tx).await?;
            } else {
                let delay_seconds = (2_i64.pow(attempt_number.min(10) as u32) * 2).min(3600);
                sqlx::query("update public.deliveries set status = 'retrying', attempt_count = $2, next_attempt_at = now() + make_interval(secs => $3), last_status_code = $4, last_error = $5, lease_until = null, lease_token = null where id = $1 and lease_token = $6")
                    .bind(job.delivery_id).bind(attempt_number).bind(delay_seconds as f64).bind(status_code).bind(&message).bind(claim.lease_token).execute(&mut *tx).await?;
                sqlx::query("update public.outbox set status = 'pending', available_at = now() + make_interval(secs => $3), lease_until = null, lease_token = null, worker_id = null where delivery_id = $1 and lease_token = $2")
                    .bind(job.delivery_id).bind(claim.lease_token).bind(delay_seconds as f64).execute(&mut *tx).await?;
            }
        }
    }

    tx.commit().await
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "rabbit_forge_worker=info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let database_url = env::var("DATABASE_URL")?;
    let encryption_key = STANDARD.decode(env::var("ENDPOINT_SECRET_ENCRYPTION_KEY")?)?;
    if encryption_key.len() != 32 {
        return Err("ENDPOINT_SECRET_ENCRYPTION_KEY must decode to exactly 32 bytes".into());
    }
    let pool = PgPoolOptions::new().max_connections(5).connect(&database_url).await?;
    let worker_id = env::var("WORKER_ID").unwrap_or_else(|_| format!("worker-{}", Uuid::new_v4()));

    tracing::info!(%worker_id, "Rabbit Forge delivery worker started");
    loop {
        match claim_one(&pool, &worker_id).await {
            Ok(Some(claim)) => {
                let result = deliver(&claim.job, &encryption_key).await;
                if let Err(error) = record_result(&pool, claim, result).await {
                    tracing::error!(%error, "could not persist delivery result; lease recovery will retry");
                }
            }
            Ok(None) => sleep(Duration::from_millis(750)).await,
            Err(error) => {
                tracing::error!(%error, "worker claim failed");
                sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_private_and_metadata_ipv4_addresses() {
        assert!(!public_ip("127.0.0.1".parse().unwrap()));
        assert!(!public_ip("10.0.0.1".parse().unwrap()));
        assert!(!public_ip("169.254.169.254".parse().unwrap()));
        assert!(!public_ip("192.168.1.10".parse().unwrap()));
    }

    #[test]
    fn allows_public_ipv4_address() {
        assert!(public_ip("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn only_accepts_https_endpoint_urls() {
        assert!(safe_url_scheme("https://example.com/hook"));
        assert!(!safe_url_scheme("http://example.com/hook"));
        assert!(!safe_url_scheme("https://user:pass@example.com/hook"));
    }

    fn safe_url_scheme(raw: &str) -> bool {
        Url::parse(raw).map(|url| url.scheme() == "https" && url.username().is_empty() && url.password().is_none()).unwrap_or(false)
    }
}
