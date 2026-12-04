//! Loopback browser API. The operator publishes this listener using trusted HTTPS.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, Method, StatusCode, header},
    routing::post,
};
use mesh_talk_core::{
    identity::{account::DeviceCertificate, device::PublicIdentity},
    node::{BrowserAccess, Node},
};
use serde::Deserialize;
use std::sync::Arc;
use tower_http::cors::CorsLayer;

pub(super) fn https_origin(value: &str) -> Result<url::Url, String> {
    let url = url::Url::parse(value).map_err(|_| "expected a gateway HTTPS origin")?;
    if url.scheme() != "https" || url.as_str() != format!("{}/", url.origin().ascii_serialization())
    {
        return Err("expected a bare HTTPS origin".into());
    }
    Ok(url)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    device: PublicIdentity,
    signature: String,
}

async fn enroll(
    State(access): State<Arc<BrowserAccess>>,
    Json(request): Json<Enrollment>,
) -> Result<Json<DeviceCertificate>, StatusCode> {
    let mut signature = [0u8; 64];
    hex::decode_to_slice(request.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    access
        .node()
        .approve_browser_device(request.device, signature)
        .await
        .map(Json)
        .map_err(|_| StatusCode::FORBIDDEN)
}

async fn challenge(
    State(access): State<Arc<BrowserAccess>>,
    Json(client): Json<[u8; 32]>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let (nonce, signature) = access
        .challenge(&client)
        .ok_or(StatusCode::TOO_MANY_REQUESTS)?;
    Ok(Json(
        serde_json::json!({ "nonce": nonce, "signature": hex::encode(signature) }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipientLookup {
    device: PublicIdentity,
    nonce: [u8; 32],
    target: String,
    signature: String,
}
async fn recipient(
    State(access): State<Arc<BrowserAccess>>,
    Json(lookup): Json<RecipientLookup>,
) -> Result<Json<mesh_talk_core::discovery::Announce>, StatusCode> {
    let mut target = [0; 16];
    let mut signature = [0; 64];
    hex::decode_to_slice(lookup.target, &mut target).map_err(|_| StatusCode::BAD_REQUEST)?;
    hex::decode_to_slice(lookup.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    access
        .recipient(&lookup.device, lookup.nonce, target, signature)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

pub(super) fn router(node: Arc<Node>, origin: HeaderValue) -> Router {
    Router::new()
        .route("/v1/enroll", post(enroll))
        .route("/v1/challenge", post(challenge))
        .route("/v1/recipient", post(recipient))
        .layer(DefaultBodyLimit::max(2048))
        .layer(
            CorsLayer::new()
                .allow_origin(origin)
                .allow_methods([Method::POST])
                .allow_headers([header::CONTENT_TYPE]),
        )
        .with_state(Arc::new(BrowserAccess::new(node)))
}
