//! Local reference signaling adapter. An application can instead call Gateway::answer directly.
use axum::{
  Json, Router,
  extract::{DefaultBodyLimit, State},
  http::{StatusCode, header},
  response::{Html, IntoResponse, Response},
  routing::{get, post},
};
use clap::Parser;
use ctream_browser::{Access, Gateway, MediaFamily, Offer, OfferError, PairingKey, Share};
use ctream_client::transport::Local;
use ctream_proto::Target;
use std::{
  io,
  net::SocketAddr,
  path::{Path, PathBuf},
  sync::Arc,
};
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(
  version,
  about = "Share selected ctream displays and windows over WebRTC"
)]
struct Options {
  /// File containing a 32-byte random pre-shared token in hexadecimal.
  #[arg(long)]
  token_file: PathBuf,
  /// Read-only source, as TARGET or TARGET/WINDOW. Repeat to share several sources.
  #[arg(long, value_name = "SOURCE")]
  view: Vec<String>,
  /// Source permitting both viewing and daemon-arbitrated input.
  #[arg(long, value_name = "SOURCE")]
  control: Vec<String>,
  /// HTTP signaling address. Bind a reachable LAN or VPN interface for remote browsers.
  #[arg(long, default_value = "127.0.0.1:8787")]
  listen: SocketAddr,
  /// Address family for direct WebRTC media, independent of HTTP signaling.
  #[arg(long, value_enum, default_value_t = MediaFamily::default())]
  media_family: MediaFamily,
  /// Local ctream-agent executable. Defaults to normal ctream local discovery.
  #[arg(long)]
  agent: Option<PathBuf>,
  /// Serve the reference viewer using this locally built browser JavaScript bundle.
  #[arg(long)]
  viewer_js: Option<PathBuf>,
}

async fn answer(State(gateway): State<Arc<Gateway>>, Json(offer): Json<Offer>) -> Response {
  match gateway.answer(offer).await {
    Ok(answer) => ([(header::CACHE_CONTROL, "no-store")], Json(answer)).into_response(),
    Err(error) => {
      let status = match error {
        OfferError::ExpiredOrInvalid => StatusCode::UNAUTHORIZED,
        OfferError::Forbidden => StatusCode::FORBIDDEN,
        OfferError::Replayed => StatusCode::CONFLICT,
        OfferError::AtCapacity => StatusCode::TOO_MANY_REQUESTS,
        OfferError::InvalidSdp => StatusCode::BAD_REQUEST,
        OfferError::ShuttingDown => StatusCode::SERVICE_UNAVAILABLE,
      };
      (status, error.to_string()).into_response()
    }
  }
}

async fn file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
  let file = tokio::fs::File::open(path).await?;
  if !file.metadata().await?.is_file() {
    return Err(io::Error::other("expected a regular file"));
  }
  let mut bytes = Vec::new();
  file.take(limit + 1).read_to_end(&mut bytes).await?;
  if bytes.len() as u64 > limit {
    return Err(io::Error::other("file too large"));
  }
  Ok(bytes)
}

fn share(source: &str, access: Access) -> io::Result<Share> {
  let (target, window) = source
    .split_once('/')
    .map_or((source, None), |(target, id)| {
      (target, Some(id.to_string()))
    });
  Ok(Share {
    target: Target::parse(target).map_err(io::Error::other)?,
    window,
    access,
  })
}

async fn stopping() {
  #[cfg(unix)]
  {
    use tokio::signal::unix::{SignalKind, signal};
    if let Ok(mut term) = signal(SignalKind::terminate()) {
      tokio::select! { _ = term.recv() => (), _ = tokio::signal::ctrl_c() => () }
      return;
    }
  }
  let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> io::Result<()> {
  let options = Options::parse();
  let secret = Zeroizing::new(file(&options.token_file, 256).await?);
  let key = PairingKey::from_hex(std::str::from_utf8(&secret).map_err(io::Error::other)?)
    .map_err(io::Error::other)?;
  drop(secret);
  let shares = options
    .view
    .iter()
    .map(|s| share(s, Access::View))
    .chain(options.control.iter().map(|s| share(s, Access::Control)))
    .collect::<io::Result<_>>()?;
  let gateway = Arc::new(
    Gateway::new(
      options.agent.unwrap_or_else(|| Local::default().agent),
      key,
      shares,
      options.media_family,
    )
    .await?,
  );
  let mut app = Router::new().route("/offer", post(answer));
  if let Some(path) = options.viewer_js {
    let viewer = bytes::Bytes::from(file(&path, 8 * 1024 * 1024).await?);
    app = app
      .route("/", get(|| async { Html(include_str!("../viewer.html")) }))
      .route(
        "/viewer.js",
        get(move || {
          let viewer = viewer.clone();
          async move {
            (
              [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
              viewer,
            )
          }
        }),
      );
  }
  let app = app
    .layer(DefaultBodyLimit::max(256 * 1024))
    .with_state(gateway.clone());
  let listener = tokio::net::TcpListener::bind(options.listen).await?;
  eprintln!(
    "ctream-browser signaling on {}, WebRTC on UDP port {}",
    listener.local_addr()?,
    gateway.media_port()
  );
  let stop = gateway.clone();
  let result = axum::serve(listener, app)
    .with_graceful_shutdown(async move {
      stopping().await;
      stop.shutdown().await
    })
    .await;
  gateway.shutdown().await;
  result
}
