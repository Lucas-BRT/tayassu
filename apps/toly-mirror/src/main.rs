//! Self-hosted release mirror and `install.sh` server for `toly`.

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tower_http::{limit::RequestBodyLimitLayer, trace::TraceLayer};
use tracing::info;

const INSTALL_SH: &str = include_str!("../../../install.sh");
/// Maximum binary archive upload size (64 MiB).
const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
const ALLOWED_CHANNELS: [&str; 2] = ["stable", "preview"];

#[derive(Clone)]
struct AppState {
    data_dir: PathBuf,
    publish_token: Option<String>,
    public_url: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct UploadResponse {
    channel: String,
    asset: String,
    bytes: usize,
    sha256: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "toly_mirror=info,tower_http=info".into()),
        )
        .init();

    let data_dir =
        PathBuf::from(env::var("TOLY_MIRROR_DATA").unwrap_or_else(|_| "/data/releases".to_owned()));
    fs::create_dir_all(&data_dir)?;

    let publish_token = env::var("TOLY_MIRROR_TOKEN")
        .ok()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty());
    let public_url = env::var("TOLY_MIRROR_PUBLIC_URL")
        .unwrap_or_else(|_| "https://toly.lucasbrt.dev".to_owned());
    let bind = env::var("TOLY_MIRROR_BIND").unwrap_or_else(|_| "0.0.0.0:3000".to_owned());
    let addr: SocketAddr = bind.parse()?;

    let app = build_router(AppState {
        data_dir,
        publish_token,
        public_url,
    });

    info!("toly-mirror listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/install.sh", get(get_install_sh))
        .route("/releases/{channel}/latest.json", get(get_manifest))
        .route("/releases/{channel}/{asset}", get(get_asset))
        .route("/v1/publish/{channel}/manifest", put(put_manifest))
        .route(
            "/v1/publish/{channel}/{asset}",
            put(put_asset).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
        .layer(RequestBodyLimitLayer::new(MAX_UPLOAD_BYTES))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn get_install_sh(State(state): State<AppState>) -> impl IntoResponse {
    let header_line = format!(
        "TOLY_MIRROR_URL=\"${{TOLY_MIRROR_URL:-{}}}\"\n",
        state.public_url.trim_end_matches('/')
    );
    let body = if let Some(rest) = INSTALL_SH.strip_prefix("#!/bin/sh\n") {
        format!("#!/bin/sh\n{header_line}{rest}")
    } else {
        format!("{header_line}{INSTALL_SH}")
    };
    (
        [(header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8")],
        body,
    )
}

fn validate_channel(channel: &str) -> Result<&str, (StatusCode, &'static str)> {
    if ALLOWED_CHANNELS.contains(&channel) {
        Ok(channel)
    } else {
        Err((StatusCode::BAD_REQUEST, "invalid channel"))
    }
}

fn validate_asset(asset: &str) -> Result<&str, (StatusCode, &'static str)> {
    let valid = !asset.is_empty()
        && asset.len() <= 128
        && !asset.contains("..")
        && asset
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if valid {
        Ok(asset)
    } else {
        Err((StatusCode::BAD_REQUEST, "invalid asset name"))
    }
}

fn check_auth(
    headers: &HeaderMap,
    expected: Option<&str>,
) -> Result<(), (StatusCode, &'static str)> {
    let Some(token) = expected else {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "publishing disabled"));
    };
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if provided == Some(token) {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "unauthorized"))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), (StatusCode, String)> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    fs::rename(&tmp, path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(())
}

async fn get_manifest(
    State(state): State<AppState>,
    AxumPath(channel): AxumPath<String>,
) -> Result<impl IntoResponse, (StatusCode, &'static str)> {
    let channel = validate_channel(&channel)?;
    let path = state.data_dir.join(channel).join("latest.json");
    let bytes = fs::read(path).map_err(|_| (StatusCode::NOT_FOUND, "manifest not found"))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes))
}

async fn get_asset(
    State(state): State<AppState>,
    AxumPath((channel, asset)): AxumPath<(String, String)>,
) -> Result<impl IntoResponse, (StatusCode, &'static str)> {
    let channel = validate_channel(&channel)?;
    let asset = validate_asset(&asset)?;
    let path = state.data_dir.join(channel).join(asset);
    let bytes = fs::read(path).map_err(|_| (StatusCode::NOT_FOUND, "asset not found"))?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes))
}

async fn put_manifest(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(channel): AxumPath<String>,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, String)> {
    check_auth(&headers, state.publish_token.as_deref()).map_err(|(s, m)| (s, m.to_owned()))?;
    let channel = validate_channel(&channel).map_err(|(s, m)| (s, m.to_owned()))?;
    let _: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let path = state.data_dir.join(channel).join("latest.json");
    write_atomic(&path, &body)?;
    Ok(StatusCode::OK)
}

async fn put_asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((channel, asset)): AxumPath<(String, String)>,
    body: Bytes,
) -> Result<Json<UploadResponse>, (StatusCode, String)> {
    check_auth(&headers, state.publish_token.as_deref()).map_err(|(s, m)| (s, m.to_owned()))?;
    let channel = validate_channel(&channel).map_err(|(s, m)| (s, m.to_owned()))?;
    let asset = validate_asset(&asset).map_err(|(s, m)| (s, m.to_owned()))?;
    let path = state.data_dir.join(channel).join(asset);
    write_atomic(&path, &body)?;
    let sha256 = hex::encode(Sha256::digest(&body));
    Ok(Json(UploadResponse {
        channel: channel.to_owned(),
        asset: asset.to_owned(),
        bytes: body.len(),
        sha256,
    }))
}
