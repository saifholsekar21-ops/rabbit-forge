use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{env, net::SocketAddr};
use tokio::net::TcpListener;
use tower_http::{limit::RequestBodyLimitLayer, trace::TraceLayer};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use uuid::Uuid;

#[derive(Clone)]
struct AppState {
    pool: Option<PgPool>,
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

#[derive(Serialize)]
struct AcceptedEvent {
    event_id: Uuid,
    accepted: bool,
    deliveries_queued: usize,
    duplicate: bool,
}

#[derive(Serialize)]
struct ApiError {
    error: &'static str,
    message: &'static str,
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        service: "rabbit-forge-api",
        status: "ok",
        database: if state.pool.is_some() { "configured" } else { "not_configured" },
    })
}

async fn ingest_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<AcceptedEvent>), (StatusCode, Json<ApiError>)> {
    let pool = state.pool.ok_or_else(|| {
        api_error(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable", "Event ingestion is not configured yet.")
    })?;

    let api_key = headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with("rf_live_") && value.len() >= 32)
        .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "invalid_api_key", "A valid x-api-key header is required."))?;

    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 200)
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "invalid_idempotency_key", "Provide an Idempotency-Key header of 1–200 characters."))?;

    let input: EventInput = serde_json::from_slice(&body).map_err(|_| {
        api_error(StatusCode::BAD_REQUEST, "invalid_json", "Request body must be valid JSON.")
    })?;
    if input.event_type.trim().is_empty() || input.event_type.len() > 200 {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid_event_type", "event_type must contain 1–200 characters."));
    }

    let payload_hash = Sha256::digest(&body).to_vec();
    let key_hash = Sha256::digest(api_key.as_bytes()).to_vec();

    let workspace_id: Uuid = sqlx::query_scalar(
        "select workspace_id from public.api_keys where key_hash = $1 and revoked_at is null",
    )
    .bind(&key_hash)
    .fetch_optional(&pool)
    .await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not authenticate the API key."))?
    .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "invalid_api_key", "The API key is invalid or revoked."))?;

    let mut tx = pool.begin().await.map_err(|_| {
        api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not begin event transaction.")
    })?;

    let inserted: Option<Uuid> = sqlx::query_scalar(
        "insert into public.events (workspace_id, event_type, idempotency_key, payload, payload_sha256) values ($1, $2, $3, $4, $5) on conflict (workspace_id, idempotency_key) do nothing returning id",
    )
    .bind(workspace_id)
    .bind(input.event_type.trim())
    .bind(idempotency_key)
    .bind(&input.payload)
    .bind(&payload_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not persist the event."))?;

    let Some(event_id) = inserted else {
        let existing: (Uuid, Vec<u8>) = sqlx::query_as(
            "select id, payload_sha256 from public.events where workspace_id = $1 and idempotency_key = $2",
        )
        .bind(workspace_id)
        .bind(idempotency_key)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not inspect the existing idempotency record."))?;

        if existing.1 != payload_hash {
            tx.rollback().await.ok();
            return Err(api_error(StatusCode::CONFLICT, "idempotency_conflict", "This Idempotency-Key was already used with a different request body."));
        }

        tx.commit().await.map_err(|_| {
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not finish the idempotent request.")
        })?;
        return Ok((StatusCode::OK, Json(AcceptedEvent {
            event_id: existing.0,
            accepted: true,
            deliveries_queued: 0,
            duplicate: true,
        })));
    };

    let endpoints: Vec<Uuid> = sqlx::query_scalar(
        "select id from public.endpoints where workspace_id = $1 and enabled = true and (subscribed_events @> array[$2]::text[] or '*' = any(subscribed_events))",
    )
    .bind(workspace_id)
    .bind(input.event_type.trim())
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not resolve event destinations."))?;

    for endpoint_id in &endpoints {
        let delivery_id: Uuid = sqlx::query_scalar(
            "insert into public.deliveries (workspace_id, event_id, endpoint_id) values ($1, $2, $3) returning id",
        )
        .bind(workspace_id)
        .bind(event_id)
        .bind(endpoint_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not create a delivery record."))?;

        sqlx::query("insert into public.outbox (delivery_id) values ($1)")
            .bind(delivery_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Could not enqueue the delivery."))?;
    }

    // The acknowledgement is sent only after event + deliveries + outbox commit.
    tx.commit().await.map_err(|_| {
        api_error(StatusCode::INTERNAL_SERVER_ERROR, "database_error", "Event transaction did not commit.")
    })?;

    let _ = sqlx::query("update public.api_keys set last_used_at = now() where key_hash = $1")
        .bind(key_hash)
        .execute(&pool)
        .await;

    Ok((StatusCode::ACCEPTED, Json(AcceptedEvent {
        event_id,
        accepted: true,
        deliveries_queued: endpoints.len(),
        duplicate: false,
    })))
}

fn api_error(status: StatusCode, error: &'static str, message: &'static str) -> (StatusCode, Json<ApiError>) {
    (status, Json(ApiError { error, message }))
}

fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/events", post(ingest_event))
        .layer(RequestBodyLimitLayer::new(1_048_576))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "rabbit_forge_api=info,tower_http=info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let pool = match env::var("DATABASE_URL") {
        Ok(url) => Some(PgPoolOptions::new().max_connections(10).connect(&url).await?),
        Err(_) => {
            tracing::warn!("DATABASE_URL is not set; only health checks will be available");
            None
        }
    };
    let port = env::var("PORT").unwrap_or_else(|_| "8080".to_owned()).parse::<u16>()?;
    let address = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = TcpListener::bind(address).await?;

    tracing::info!(%address, "Rabbit Forge API listening");
    axum::serve(listener, app(AppState { pool })).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn health_endpoint_reports_service_status_without_database() {
        let response = app(AppState { pool: None })
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ingestion_fails_closed_when_database_is_missing() {
        let response = app(AppState { pool: None })
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/events")
                    .header("x-api-key", "rf_live_abcdefghijklmnopqrstuvwxyz")
                    .header("idempotency-key", "test-1")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"event_type":"test.created","payload":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
