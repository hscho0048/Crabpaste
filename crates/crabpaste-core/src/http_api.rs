use crate::agent::AppRuntime;
use crate::types::{
    ControlStatus, DebugInjectKeyRequest, GeneratePairCodeRequest, InputEvent, OperationStatus,
    OutboundPairRequest, PairCodeResponse, PairRequest, PairResponse, PeerPreferenceUpdate,
    RemovePeerRequest, SetControlTargetRequest, UpdateScreenLayoutsRequest,
};
use axum::extract::{ws::WebSocketUpgrade, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
}

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<ErrorBody>)>;

#[derive(Debug, Deserialize)]
struct WsQuery {
    device_id: String,
    token: String,
}

pub fn router(runtime: AppRuntime) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/info", get(info))
        .route("/api/discovered", get(discovered))
        .route("/api/peers", get(peers))
        .route("/api/peers/preferences", post(update_peer_preferences))
        .route("/api/control/status", get(control_status))
        .route("/api/control/local", post(control_local))
        .route("/api/control/target", post(control_target))
        .route("/api/debug/input", get(input_debug))
        .route("/api/debug/input/key", post(debug_inject_key))
        .route("/api/layouts", post(update_screen_layouts))
        .route("/api/pair/code", post(pair_code))
        .route("/api/pair/outbound", post(pair_outbound))
        .route("/api/pair/request", post(pair_request))
        .route("/api/peers/remove", post(remove_peer))
        .route("/ws", any(ws_handler))
        .with_state(runtime)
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

async fn peers(State(runtime): State<AppRuntime>) -> ApiResult<Vec<crate::types::TrustedPeer>> {
    Ok(Json(runtime.trusted_peers().await))
}

async fn control_status(State(runtime): State<AppRuntime>) -> ApiResult<ControlStatus> {
    Ok(Json(runtime.control_status().await))
}

async fn control_local(State(runtime): State<AppRuntime>) -> ApiResult<OperationStatus> {
    runtime
        .return_control_to_local()
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn control_target(
    State(runtime): State<AppRuntime>,
    Json(request): Json<SetControlTargetRequest>,
) -> ApiResult<OperationStatus> {
    runtime
        .set_control_target(&request.device_id)
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn input_debug(
    State(runtime): State<AppRuntime>,
) -> ApiResult<crate::types::InputDebugSnapshot> {
    Ok(Json(runtime.input_debug_snapshot().await))
}

async fn debug_inject_key(
    Json(request): Json<DebugInjectKeyRequest>,
) -> ApiResult<OperationStatus> {
    if let Some(delay_ms) = request.delay_ms {
        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
    }

    let down = InputEvent::KeyDown {
        key: request.key.clone(),
        scan_code: request.scan_code,
        extended: request.extended,
    };
    let up = InputEvent::KeyUp {
        key: request.key.clone(),
        scan_code: request.scan_code,
        extended: request.extended,
    };

    crate::input::inject_event(&down).map_err(internal_error)?;
    crate::input::inject_event(&up).map_err(internal_error)?;

    Ok(Json(OperationStatus {
        ok: true,
        message: format!("injected test key {}", request.key),
    }))
}

async fn update_screen_layouts(
    State(runtime): State<AppRuntime>,
    Json(request): Json<UpdateScreenLayoutsRequest>,
) -> ApiResult<OperationStatus> {
    runtime
        .update_screen_layouts(request.layouts)
        .await
        .map(Json)
        .map_err(internal_error)
}

async fn update_peer_preferences(
    State(runtime): State<AppRuntime>,
    Json(request): Json<PeerPreferenceUpdate>,
) -> ApiResult<OperationStatus> {
    runtime
        .update_peer_preferences(request)
        .await
        .map(Json)
        .map_err(internal_error)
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

async fn pair_request(
    State(runtime): State<AppRuntime>,
    Json(request): Json<PairRequest>,
) -> ApiResult<PairResponse> {
    runtime
        .accept_pair_request(request)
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
    if let Err(err) = runtime
        .authorize_inbound(&query.device_id, &query.token)
        .await
    {
        return api_error(StatusCode::UNAUTHORIZED, err.to_string()).into_response();
    }

    let peer_id = query.device_id.clone();
    ws.on_upgrade(move |socket| async move {
        if let Err(err) =
            crate::peer::handle_inbound_socket(runtime.clone(), peer_id.clone(), socket).await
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
