use std::collections::HashMap;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_http::timeout::TimeoutLayer;

use inferra_core::{DocumentMutationInput, TypedQueryInput};
use inferra_engine::{Engine, ExtractAndIngestInput, ExtractApplyResult, SCOPE_NOTICE};
use inferra_storage::native_typed::{
    AnnotationInput, AnnotationReceipt, SchemaInput, SchemaReceipt, TypedSearchInput,
    TypedSearchResponse,
};
use inferra_storage::native_vectors::{
    DenseSearchRequest, DenseSearchResponse, EmbeddingInput, EmbeddingJob, EmbeddingReceipt,
    JobContent, JobContentRequest, ModelReceipt, ModelSpec, PendingRequest,
};
use inferra_storage::{StorageError, WatermarkStatus};

use crate::error::ApiError;

pub const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024; // 1 MiB

#[derive(Clone)]
pub struct AppState {
    pub engine: Engine,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub schema_version: i64,
    pub current_watermark: i64,
    pub committed_watermark: i64,
    pub processed_watermark: i64,
    pub watermark_lag: i64,
    pub registry_mode: &'static str,
    pub scope_notice: &'static str,
}

#[derive(Debug, Deserialize)]
pub struct SearchRequest {
    pub text: String,
    pub top_k: usize,
    #[serde(default)]
    pub watermark: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ChangesResponse {
    pub after: i64,
    pub limit: usize,
    pub current_watermark: i64,
    pub changes: Vec<inferra_storage::ChangeGroup>,
}

pub async fn serve(listener: tokio::net::TcpListener, engine: Engine) -> std::io::Result<()> {
    let app = build_router_for_listener(engine, listener.local_addr()?.ip().is_loopback());
    axum::serve(listener, app).await
}

pub fn build_router(engine: Engine) -> Router {
    build_router_for_listener(engine, true)
}

/// The experimental native endpoints include raw source content and must only
/// be installed on a private loopback listener. Legacy routes are unchanged.
pub fn build_router_for_listener(engine: Engine, native_local: bool) -> Router {
    let state = AppState { engine };
    let router = Router::new()
        .route("/health", get(health))
        .route("/watermark", get(get_watermark))
        .route("/documents", post(post_document))
        .route("/documents/extract", post(post_document_extract))
        .route("/queries", post(post_query))
        .route("/queries/:id", get(get_query))
        .route("/search", post(post_search))
        .route("/changes", get(get_changes));
    let router = if native_local {
        router
            .route("/vectors/models", post(post_vector_model))
            .route("/vectors/pending", post(post_vector_pending))
            .route("/vectors/job-content", post(post_vector_content))
            .route("/vectors/embedding", post(post_vector_embedding))
            .route("/vectors/search", post(post_vector_search))
            .route("/typed/schemas", post(post_typed_schema))
            .route("/typed/annotations", post(post_typed_annotation))
            .route("/typed/search", post(post_typed_search))
    } else {
        router
    };
    router
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Result<Json<HealthResponse>, ApiError> {
    let wm = state.engine.watermark_status()?;
    Ok(Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        schema_version: state.engine.storage().schema_version(),
        current_watermark: wm.current_watermark,
        committed_watermark: wm.committed_watermark,
        processed_watermark: wm.processed_watermark,
        watermark_lag: wm.lag,
        registry_mode: state.engine.config().registry_mode.as_str(),
        scope_notice: SCOPE_NOTICE,
    }))
}

async fn get_watermark(State(state): State<AppState>) -> Result<Json<WatermarkStatus>, ApiError> {
    let wm = state.engine.watermark_status()?;
    Ok(Json(wm))
}

async fn post_document(
    State(state): State<AppState>,
    payload: Result<Json<DocumentMutationInput>, JsonRejection>,
) -> Result<(StatusCode, Json<inferra_storage::MutationReceipt>), ApiError> {
    let Json(input) = payload.map_err(ApiError::from_json_rejection)?;
    let engine = state.engine.clone();
    let res = tokio::task::spawn_blocking(move || engine.apply_mutation(input))
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "TASK_JOIN_ERROR",
                e.to_string(),
                json!({}),
            )
        })??;
    let status = if res.receipt.deduplicated {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(res.receipt)))
}

async fn post_document_extract(
    State(state): State<AppState>,
    payload: Result<Json<ExtractAndIngestInput>, JsonRejection>,
) -> Result<(StatusCode, Json<ExtractApplyResult>), ApiError> {
    let Json(input) = payload.map_err(ApiError::from_json_rejection)?;
    let engine = state.engine.clone();
    let res = tokio::task::spawn_blocking(move || engine.extract_and_apply_mutation(input))
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "TASK_JOIN_ERROR",
                e.to_string(),
                json!({}),
            )
        })??;
    let status = if res.mutation.receipt.deduplicated {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(res)))
}

async fn post_query(
    State(state): State<AppState>,
    payload: Result<Json<TypedQueryInput>, JsonRejection>,
) -> Result<(StatusCode, Json<inferra_core::QueryAnswer>), ApiError> {
    let Json(input) = payload.map_err(ApiError::from_json_rejection)?;
    let engine = state.engine.clone();
    let (answer, created) = tokio::task::spawn_blocking(move || engine.register_query(input))
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "TASK_JOIN_ERROR",
                e.to_string(),
                json!({}),
            )
        })??;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(answer)))
}

async fn get_query(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<inferra_core::QueryAnswer>, ApiError> {
    let watermark = match params.get("watermark") {
        None => None,
        Some(raw) => {
            let parsed = raw.parse::<i64>().map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_QUERY_PARAM",
                    format!("watermark must be an integer, got '{raw}'"),
                    json!({ "param": "watermark" }),
                )
            })?;
            Some(parsed)
        }
    };
    let engine = state.engine.clone();
    let answer = tokio::task::spawn_blocking(move || engine.get_query_answer(&id, watermark))
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "TASK_JOIN_ERROR",
                e.to_string(),
                json!({}),
            )
        })??;
    Ok(Json(answer))
}

async fn post_search(
    State(state): State<AppState>,
    payload: Result<Json<SearchRequest>, JsonRejection>,
) -> Result<Json<inferra_engine::SearchResponse>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    let engine = state.engine.clone();
    let res =
        tokio::task::spawn_blocking(move || engine.search(&req.text, req.top_k, req.watermark))
            .await
            .map_err(|e| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "TASK_JOIN_ERROR",
                    e.to_string(),
                    json!({}),
                )
            })??;
    Ok(Json(res))
}

async fn storage_operation<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StorageError> + Send + 'static,
) -> Result<Json<T>, ApiError> {
    let result = tokio::task::spawn_blocking(work).await.map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "TASK_JOIN_ERROR",
            e.to_string(),
            json!({}),
        )
    })??;
    Ok(Json(result))
}

async fn post_vector_model(
    State(state): State<AppState>,
    payload: Result<Json<ModelSpec>, JsonRejection>,
) -> Result<Json<ModelReceipt>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().register_embedding_model(req)).await
}

async fn post_vector_pending(
    State(state): State<AppState>,
    payload: Result<Json<PendingRequest>, JsonRejection>,
) -> Result<Json<Vec<EmbeddingJob>>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().pending_embeddings(req)).await
}

async fn post_vector_content(
    State(state): State<AppState>,
    payload: Result<Json<JobContentRequest>, JsonRejection>,
) -> Result<Json<JobContent>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().embedding_job_content(req)).await
}

async fn post_vector_embedding(
    State(state): State<AppState>,
    payload: Result<Json<EmbeddingInput>, JsonRejection>,
) -> Result<Json<EmbeddingReceipt>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().put_embedding(req)).await
}

async fn post_vector_search(
    State(state): State<AppState>,
    payload: Result<Json<DenseSearchRequest>, JsonRejection>,
) -> Result<Json<DenseSearchResponse>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().dense_search(req)).await
}

async fn post_typed_schema(
    State(state): State<AppState>,
    payload: Result<Json<SchemaInput>, JsonRejection>,
) -> Result<Json<SchemaReceipt>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().register_native_schema(req)).await
}

async fn post_typed_annotation(
    State(state): State<AppState>,
    payload: Result<Json<AnnotationInput>, JsonRejection>,
) -> Result<Json<AnnotationReceipt>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().annotate_native(req)).await
}

async fn post_typed_search(
    State(state): State<AppState>,
    payload: Result<Json<TypedSearchInput>, JsonRejection>,
) -> Result<Json<TypedSearchResponse>, ApiError> {
    let Json(req) = payload.map_err(ApiError::from_json_rejection)?;
    storage_operation(move || state.engine.storage().query_native(req)).await
}

async fn get_changes(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<ChangesResponse>, ApiError> {
    let after = match params.get("after") {
        None => 0_i64,
        Some(raw) => raw.parse::<i64>().map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY_PARAM",
                format!("after must be an integer, got '{raw}'"),
                json!({ "param": "after" }),
            )
        })?,
    };
    let limit = match params.get("limit") {
        None => 50_usize,
        Some(raw) => raw.parse::<usize>().map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY_PARAM",
                format!("limit must be a positive integer, got '{raw}'"),
                json!({ "param": "limit" }),
            )
        })?,
    };

    let engine = state.engine.clone();
    let (current_watermark, changes) =
        tokio::task::spawn_blocking(move || -> Result<_, inferra_storage::StorageError> {
            let wm = engine.current_watermark()?;
            let ch = engine.changes_after(after, limit)?;
            Ok((wm, ch))
        })
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "TASK_JOIN_ERROR",
                e.to_string(),
                json!({}),
            )
        })??;

    Ok(Json(ChangesResponse {
        after,
        limit,
        current_watermark,
        changes,
    }))
}
