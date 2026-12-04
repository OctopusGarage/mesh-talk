//! Loopback browser API. The operator publishes this listener using trusted HTTPS.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, Method, StatusCode, header},
    routing::post,
};
use mesh_talk_core::{
    identity::{account::DeviceCertificate, device::PublicIdentity},
    node::Node,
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
    State(node): State<Arc<Node>>,
    Json(request): Json<Enrollment>,
) -> Result<Json<DeviceCertificate>, StatusCode> {
    let mut signature = [0u8; 64];
    hex::decode_to_slice(request.signature, &mut signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    node.approve_browser_device(request.device, signature)
        .await
        .map(Json)
        .map_err(|_| StatusCode::FORBIDDEN)
}

pub(super) fn router(node: Arc<Node>, origin: HeaderValue) -> Router {
    Router::new()
        .route("/v1/enroll", post(enroll))
        .layer(DefaultBodyLimit::max(2048))
        .layer(
            CorsLayer::new()
                .allow_origin(origin)
                .allow_methods([Method::POST])
                .allow_headers([header::CONTENT_TYPE]),
        )
        .with_state(node)
}
