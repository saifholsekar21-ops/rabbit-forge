use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{env, net::SocketAddr};
use tokio::net::TcpListener;
use tower_http::{limit::RequestBodyLimitLayer, trace::TraceLayer};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use url::Url;
use uuid::Uuid;

#[derive(Clone)]
struct AppState {
    pool: Option<PgPool>,
    supabase_url: Option<String>,
    publishable_key: Option<String>,
    encryption_key: Option<Vec<u8>>,
    http: reqwest::Client,
}

#[derive(Serialize)]
struct HealthResponse {
    service: &'static str,
    status: &'static str,
    database: &'static str,
}

#[derive(Deserialize)]
struct EventInput {
    event_type: String,
    payload: Value,
}

#[derive(Deserialize)]
struct ApiKeyInput {
    name: String,
}

#[derive(Deserialize)]
struct EndpointInput {
    name: String,
    url: String,
    #[serde(default = "default_subscriptions")]
    subscribed_events: Vec<String>,
}

fn default_subscriptions() -> Vec<String> { vec!["*".to_owned()] }

#[derive(Serialize)]
struct AcceptedEvent {
    event_id: Uuid,
    accepted: bool,
    deliveries_queued: usize,
    duplicate: bool,
}

#[derive(Serialize)]
struct CreatedApiKey {
    id: Uuid,
    name: String,
    prefix: String,
    api_key: String,
    warning: &'static str,
}

#[derive(Serialize)]
struct CreatedEndpoint {
    id: Uuid,
    name: String,
    url: String,
    subscribed_events: Vec<String>,
    signing_secret: String,
    warning: &'static str,
}

#[derive(Serialize)]
struct ReplayResponse {
    delivery_id: Uuid,
    status: &'static str,
    message: &'static str,
}

#[derive(Serialize)]
struct ApiError {
    error: &'static str,
    message: &'static str,
}

#[derive(Deserialize)]
struct SupabaseUser {
    id: Uuid,
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        service: "rabbit-forge-api",
        status: "ok",
        database: if state.pool.is_some() { "configured" } else { "not_configured" },
    })
}

async fn authenticated_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Uuid, (StatusCode, Json<ApiError>)> {
    let token = headers.get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "missing_session", "A valid Supabase bearer token is required."))?;

    let base_url = state.supabase_url.as_deref().ok_or_else(|| {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "auth_not_configured", "Supabase Auth is not configured on this service.")
    })?;
    let publishable = state.publishable_key.as_deref().ok_or_else(|| {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "auth_not_configured", "Supabase Auth is not configured on this service.")
    })?;

    let response = state.http.get(format!("{}/auth/v1/user", base_url.trim_end_matches('/')))
        .header("apikey", publishable)
        .bearer_auth(token)
        .send().await
        .map_err(|_| api_error(StatusCode::SERVICE_UNAVAILABLE, "auth_unavailable", "Could not validate the Supabase session."))?;

    if !response.status().is_success() {
        return Err(api_error(StatusCode::UNAUTHORIZED, "invalid_session", "The Supabase session is invalid or expired."));
    }
    let user: SupabaseUser = response.json().await.map_err(|_| {
        api_error(StatusCode::UNAUTHORIZED, "invalid_session", "Supabase returned an invalid user identity.")
    })?;
    Ok(user.id)
}

async fn require_workspace_role(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    roles: &[&str],
) -> Result<(), (StatusCode, Json<ApiError>)> {
    let allowed: bool = sqlx::query_scalar(
        "select exists(select 1 from public.workspace_members where workspace_id = $1 and user_id = $2 and role::text = any($3))",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(roles)
    .fetch_one(pool)
    .await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not verify workspace permissions."))?;

    if !allowed {
        return Err(api_error(StatusCode::FORBIDDEN, "workspace_forbidden", "You do not have permission to manage this workspace."));
    }
    Ok(())
}

async fn create_api_key(
    State(state): State<AppState>,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<ApiKeyInput>,
) -> Result<Json<CreatedApiKey>, (StatusCode, Json<ApiError>)> {
    let pool = state.pool.as_ref().ok_or_else(|| api_error(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable", "Database is not configured."))?;
    let user_id = authenticated_user(&state, &headers).await?;
    require_workspace_role(pool, workspace_id, user_id, &["owner", "admin"]).await?;

    let name = input.name.trim();
    if !(2..=80).contains(&name.len()) {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid_name", "API key name must contain 2–80 characters."));
    }

    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let raw_key = format!("rf_live_{}", URL_SAFE_NO_PAD.encode(bytes));
    let prefix = raw_key.chars().take(16).collect::<String>();
    let key_hash = Sha256::digest(raw_key.as_bytes()).to_vec();

    let id: Uuid = sqlx::query_scalar(
        "insert into public.api_keys (workspace_id, name, prefix, key_hash, created_by) values ($1, $2, $3, $4, $5) returning id",
    )
    .bind(workspace_id).bind(name).bind(&prefix).bind(key_hash).bind(user_id)
    .fetch_one(pool).await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not create the API key."))?;

    Ok(Json(CreatedApiKey {
        id, name: name.to_owned(), prefix, api_key: raw_key,
        warning: "Copy this key now. It cannot be retrieved again.",
    }))
}

async fn create_endpoint(
    State(state): State<AppState>,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(input): Json<EndpointInput>,
) -> Result<Json<CreatedEndpoint>, (StatusCode, Json<ApiError>)> {
    let pool = state.pool.as_ref().ok_or_else(|| api_error(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable", "Database is not configured."))?;
    let user_id = authenticated_user(&state, &headers).await?;
    require_workspace_role(pool, workspace_id, user_id, &["owner", "admin", "developer"]).await?;

    let name = input.name.trim();
    let parsed = Url::parse(&input.url).map_err(|_| api_error(StatusCode::BAD_REQUEST, "invalid_url", "Endpoint URL must be a valid HTTPS URL."))?;
    if !(2..=100).contains(&name.len()) || parsed.scheme() != "https" || parsed.host_str().is_none()
        || !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid_endpoint", "Provide a 2–100 character name and an HTTPS URL without embedded credentials or fragments."));
    }
    if input.subscribed_events.is_empty() || input.subscribed_events.len() > 100
        || input.subscribed_events.iter().any(|event| event.trim().is_empty() || event.len() > 200) {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid_subscriptions", "Provide 1–100 event subscriptions, each 1–200 characters."));
    }

    let key = state.encryption_key.as_deref().ok_or_else(|| api_error(StatusCode::SERVICE_UNAVAILABLE, "encryption_not_configured", "Endpoint secret encryption is not configured."))?;
    if key.len() != 32 {
        return Err(api_error(StatusCode::SERVICE_UNAVAILABLE, "encryption_not_configured", "Endpoint secret encryption key must be 32 bytes."));
    }

    let mut secret_bytes = [0_u8; 32];
    let mut nonce_bytes = [0_u8; 12];
    OsRng.fill_bytes(&mut secret_bytes);
    OsRng.fill_bytes(&mut nonce_bytes);
    let signing_secret = format!("rfsec_{}", URL_SAFE_NO_PAD.encode(secret_bytes));
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "encryption_error", "Could not initialize endpoint secret encryption."))?;
    let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce_bytes), secret_bytes.as_slice())
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "encryption_error", "Could not encrypt endpoint signing secret."))?;

    let id: Uuid = sqlx::query_scalar(
        "insert into public.endpoints (workspace_id, name, url, subscribed_events, signing_secret_ciphertext, signing_secret_nonce, created_by) values ($1, $2, $3, $4, $5, $6, $7) returning id",
    )
    .bind(workspace_id).bind(name).bind(parsed.as_str()).bind(&input.subscribed_events)
    .bind(ciphertext).bind(nonce_bytes.to_vec()).bind(user_id)
    .fetch_one(pool).await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not create the endpoint."))?;

    Ok(Json(CreatedEndpoint {
        id, name: name.to_owned(), url: parsed.to_string(),
        subscribed_events: input.subscribed_events, signing_secret,
        warning: "Copy this signing secret now. It cannot be retrieved again.",
    }))
}

async fn replay_delivery(
    State(state): State<AppState>,
    Path(delivery_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<ReplayResponse>, (StatusCode, Json<ApiError>)> {
    let pool = state.pool.as_ref().ok_or_else(|| api_error(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable", "Database is not configured."))?;
    let user_id = authenticated_user(&state, &headers).await?;
    let workspace_id: Uuid = sqlx::query_scalar(
        "select d.workspace_id from public.deliveries d join public.dead_letters dl on dl.delivery_id = d.id where d.id = $1 and dl.replayed_at is null",
    )
    .bind(delivery_id).fetch_optional(pool).await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not inspect the dead-letter record."))?
    .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "dead_letter_not_found", "No unreplayed dead-letter record exists for this delivery."))?;

    require_workspace_role(pool, workspace_id, user_id, &["owner", "admin", "developer"]).await?;
    let mut tx = pool.begin().await.map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not begin replay transaction."))?;
    sqlx::query("update public.deliveries set status = 'pending', max_attempts = attempt_count + 8, next_attempt_at = now(), last_error = null, lease_until = null, lease_token = null where id = $1")
        .bind(delivery_id).execute(&mut *tx).await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not reset delivery for replay."))?;
    sqlx::query("update public.outbox set status = 'pending', available_at = now(), lease_until = null, lease_token = null, worker_id = null where delivery_id = $1")
        .bind(delivery_id).execute(&mut *tx).await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not requeue delivery."))?;
    sqlx::query("update public.dead_letters set replayed_at = now(), replayed_by = $2 where delivery_id = $1 and replayed_at is null")
        .bind(delivery_id).bind(user_id).execute(&mut *tx).await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not record dead-letter replay."))?;
    tx.commit().await.map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Replay transaction did not commit."))?;

    Ok(Json(ReplayResponse {
        delivery_id, status: "queued",
        message: "Delivery has been queued for another bounded retry cycle.",
    }))
}

async fn ingest_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<AcceptedEvent>), (StatusCode, Json<ApiError>)> {
    let pool = state.pool.as_ref().ok_or_else(|| api_error(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable", "Event ingestion is not configured yet."))?;
    let api_key = headers.get("x-api-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with("rf_live_") && value.len() >= 32)
        .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "invalid_api_key", "A valid x-api-key header is required."))?;
    let idempotency_key = headers.get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 200)
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "invalid_idempotency_key", "Provide an Idempotency-Key header of 1–200 characters."))?;
    let input: EventInput = serde_json::from_slice(&body)
        .map_err(|_| api_error(StatusCode::BAD_REQUEST, "invalid_json", "Request body must be valid JSON."))?;
    if input.event_type.trim().is_empty() || input.event_type.len() > 200 {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid_event_type", "event_type must contain 1–200 characters."));
    }

    let payload_hash = Sha256::digest(&body).to_vec();
    let key_hash = Sha256::digest(api_key.as_bytes()).to_vec();
    let workspace_id: Uuid = sqlx::query_scalar("select workspace_id from public.api_keys where key_hash = $1 and revoked_at is null")
        .bind(&key_hash).fetch_optional(pool).await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not authenticate the API key."))?
        .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "invalid_api_key", "The API key is invalid or revoked."))?;

    let mut tx = pool.begin().await.map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not begin event transaction."))?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "insert into public.events (workspace_id, event_type, idempotency_key, payload, payload_sha256) values ($1, $2, $3, $4, $5) on conflict (workspace_id, idempotency_key) do nothing returning id",
    )
    .bind(workspace_id).bind(input.event_type.trim()).bind(idempotency_key).bind(&input.payload).bind(&payload_hash)
    .fetch_optional(&mut *tx).await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not persist the event."))?;

    let Some(event_id) = inserted else {
        let existing: (Uuid, Vec<u8>) = sqlx::query_as(
            "select id, payload_sha256 from public.events where workspace_id = $1 and idempotency_key = $2",
        )
        .bind(workspace_id).bind(idempotency_key).fetch_one(&mut *tx).await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not inspect the existing idempotency record."))?;
        if existing.1 != payload_hash {
            tx.rollback().await.ok();
            return Err(api_error(StatusCode::CONFLICT, "idempotency_conflict", "This Idempotency-Key was already used with a different request body."));
        }
        tx.commit().await.map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not finish the idempotent request."))?;
        return Ok((StatusCode::OK, Json(AcceptedEvent { event_id: existing.0, accepted: true, deliveries_queued: 0, duplicate: true })));
    };

    let endpoints: Vec<Uuid> = sqlx::query_scalar(
        "select id from public.endpoints where workspace_id = $1 and enabled = true and (subscribed_events @> array[$2]::text[] or '*' = any(subscribed_events))",
    )
    .bind(workspace_id).bind(input.event_type.trim()).fetch_all(&mut *tx).await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not resolve event destinations."))?;

    for endpoint_id in &endpoints {
        let delivery_id: Uuid = sqlx::query_scalar(
            "insert into public.deliveries (workspace_id, event_id, endpoint_id) values ($1, $2, $3) returning id",
        )
        .bind(workspace_id).bind(event_id).bind(endpoint_id).fetch_one(&mut *tx).await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not create a delivery record."))?;
        sqlx::query("insert into public.outbox (delivery_id) values ($1)")
            .bind(delivery_id).execute(&mut *tx).await
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not enqueue the delivery."))?;
    }

    tx.commit().await.map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Event transaction did not commit."))?;
    let _ = sqlx::query("update public.api_keys set last_used_at = now() where key_hash = $1")
        .bind(key_hash).execute(pool).await;

    Ok((StatusCode::ACCEPTED, Json(AcceptedEvent {
        event_id, accepted: true, deliveries_queued: endpoints.len(), duplicate: false,
    })))
}

fn api_error(status: StatusCode, error: &'static str, message: &'static str) -> (StatusCode, Json<ApiError>) {
    (status, Json(ApiError { error, message }))
}

fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/events", post(ingest_event))
        .route("/v1/workspaces/{workspace_id}/api-keys", post(create_api_key))
        .route("/v1/workspaces/{workspace_id}/endpoints", post(create_endpoint))
        .route("/v1/deliveries/{delivery_id}/replay", post(replay_delivery))
        .layer(RequestBodyLimitLayer::new(1_048_576))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "rabbit_forge_api=info,tower_http=info".into()))
        .with(tracing_subscriber::fmt::layer()).init();

    let pool = match env::var("DATABASE_URL") {
        Ok(url) => Some(PgPoolOptions::new().max_connections(10).connect(&url).await?),
        Err(_) => { tracing::warn!("DATABASE_URL is not set; API writes are unavailable"); None }
    };
    let supabase_url = env::var("SUPABASE_URL").ok();
    let publishable_key = env::var("SUPABASE_PUBLISHABLE_KEY").ok();
    let encryption_key = env::var("ENDPOINT_SECRET_ENCRYPTION_KEY").ok().and_then(|value| STANDARD.decode(value).ok());
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(6)).build()?;
    let port = env::var("PORT").unwrap_or_else(|_| "8080".to_owned()).parse::<u16>()?;
    let address = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = TcpListener::bind(address).await?;
    tracing::info!(%address, "Rabbit Forge API listening");
    axum::serve(listener, app(AppState { pool, supabase_url, publishable_key, encryption_key, http })).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    fn test_state() -> AppState {
        AppState { pool: None, supabase_url: None, publishable_key: None, encryption_key: None, http: reqwest::Client::new() }
    }

    #[tokio::test]
    async fn health_endpoint_reports_service_status_without_database() {
        let response = app(test_state()).oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ingestion_fails_closed_when_database_is_missing() {
        let response = app(test_state()).oneshot(
            Request::builder().method("POST").uri("/v1/events")
                .header("x-api-key", "rf_live_abcdefghijklmnopqrstuvwxyz")
                .header("idempotency-key", "test-1").header("content-type", "application/json")
                .body(Body::from(r#"{"event_type":"test.created","payload":{}}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
