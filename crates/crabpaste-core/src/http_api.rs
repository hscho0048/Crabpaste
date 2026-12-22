use crate::agent::AppRuntime;
use crate::secure::MAX_FRAME_BYTES;
use crate::types::{
    GeneratePairCodeRequest, OperationStatus, OutboundPairRequest, PairCodeResponse, PairFinish,
    PairFinishReply, PairResponse, PairStart, PairStartReply, PeerSummary, RemovePeerRequest,
};
use axum::extract::{ws::WebSocketUpgrade, ConnectInfo, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
}

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<ErrorBody>)>;

#[derive(Debug, Deserialize)]
struct WsQuery {
    device_id: String,
}

pub fn router(runtime: AppRuntime) -> Router {
    let local_routes = Router::new()
        .route("/api/info", get(info))
        .route("/api/discovered", get(discovered))
        .route("/api/peers", get(peers))
        .route("/api/pair/code", post(pair_code))
        .route("/api/pair/outbound", post(pair_outbound))
        .route("/api/peers/remove", post(remove_peer))
        .layer(middleware::from_fn(require_loopback));

    Router::new()
        .route("/health", get(health))
        .route("/api/pair/start", post(pair_start))
        .route("/api/pair/finish", post(pair_finish))
        .route("/ws", any(ws_handler))
        .merge(local_routes)
        .with_state(runtime)
}

async fn require_loopback(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    if !addr.ip().to_canonical().is_loopback() {
        return api_error(
            StatusCode::FORBIDDEN,
            "local management API is only accessible from loopback".to_string(),
        )
        .into_response();
    }
    next.run(request).await
}

async fn health() -> Json<OperationStatus> {
    Json(OperationStatus {
        ok: true,
        message: "crabpaste agent is healthy".to_string(),
    })
}

async fn info(State(runtime): State<AppRuntime>) -> ApiResult<crate::types::LocalAgentInfo> {
    Ok(Json(runtime.local_info().await))
}

async fn discovered(
    State(runtime): State<AppRuntime>,
) -> ApiResult<Vec<crate::types::DiscoveredPeer>> {
    Ok(Json(runtime.discovered_list().await))
}

async fn peers(State(runtime): State<AppRuntime>) -> ApiResult<Vec<PeerSummary>> {
    Ok(Json(runtime.trusted_peers().await))
}

async fn pair_code(
    State(runtime): State<AppRuntime>,
    Json(request): Json<GeneratePairCodeRequest>,
) -> ApiResult<PairCodeResponse> {
    Ok(Json(runtime.generate_pair_code(request).await))
}

async fn pair_outbound(
    State(runtime): State<AppRuntime>,
    Json(request): Json<OutboundPairRequest>,
) -> ApiResult<PairResponse> {
    runtime
        .pair_outbound(request)
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn pair_start(
    State(runtime): State<AppRuntime>,
    Json(request): Json<PairStart>,
) -> ApiResult<PairStartReply> {
    runtime
        .accept_pair_start(request)
        .await
        .map(Json)
        .map_err(|err| api_error(StatusCode::UNAUTHORIZED, err.to_string()))
}

async fn pair_finish(
    State(runtime): State<AppRuntime>,
    Json(request): Json<PairFinish>,
) -> ApiResult<PairFinishReply> {
    runtime
        .accept_pair_finish(request)
        .await
        .map(Json)
        .map_err(|err| api_error(StatusCode::UNAUTHORIZED, err.to_string()))
}

async fn remove_peer(
    State(runtime): State<AppRuntime>,
    Json(request): Json<RemovePeerRequest>,
) -> ApiResult<OperationStatus> {
    runtime
        .remove_peer(&request.device_id)
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    State(runtime): State<AppRuntime>,
) -> Response {
    let Some(key) = runtime.peer_key(&query.device_id).await else {
        return api_error(StatusCode::UNAUTHORIZED, "not paired".to_string()).into_response();
    };

    let peer_id = query.device_id.clone();
    // The handshake on the socket proves who it is; until then and after,
    // nothing larger than one encrypted frame is accepted.
    let ws = ws
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES);
    ws.on_upgrade(move |socket| async move {
        if let Err(err) =
            crate::peer::handle_inbound_socket(runtime.clone(), peer_id.clone(), key, socket).await
        {
            tracing::warn!(peer = %peer_id, "websocket closed with error: {err}");
        }
    })
    .into_response()
}

fn api_error(status: StatusCode, message: String) -> (StatusCode, Json<ErrorBody>) {
    (status, Json(ErrorBody { error: message }))
}

fn internal_error(err: impl ToString) -> (StatusCode, Json<ErrorBody>) {
    api_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
}
