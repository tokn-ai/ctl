//! A user-initiated, read-only browser preview. Each launch gets its own
//! loopback listener and unguessable path. No SSH credentials enter the URL.

mod paths;

use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ctl_proto::files::{EntryType, MAX_READ_BYTES, Request, Response};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, StatusCode};
use hyper_util::rt::TokioIo;
use tauri::Url;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::timeout;

use self::paths::PagePath;
use crate::dto::ConnectionTargetDto;
use crate::error::{CommandErrorDto, CommandResult};

const LIFETIME: Duration = Duration::from_secs(600);
const REQUEST_TIME: Duration = Duration::from_secs(45);
const MAX_CONNECTIONS: usize = 4;
const MAX_REQUESTS: usize = 128;
const TEXT_PREVIEW_LIMIT: usize = 1024 * 1024;
static SESSIONS: Semaphore = Semaphore::const_new(8);

#[tauri::command]
pub async fn open_ssh_html(
  target: ConnectionTargetDto,
  path: String,
  source: String,
  truncated: bool,
) -> CommandResult<()> {
  if target.is_local() {
    return Err(invalid_file());
  }
  let page = PagePath::new(&path).ok_or_else(invalid_file)?;
  let permit = SESSIONS.try_acquire().map_err(|_| {
    CommandErrorDto::new(
      "ssh_html_busy",
      "Too many active browser previews. Try again in a few minutes.",
    )
  })?;
  let read = move |path: String| {
    let target = target.clone();
    async move {
      timeout(
        REQUEST_TIME,
        read_file(&path, |op| crate::files::execute(target.clone(), op)),
      )
      .await
      .map_err(|_| CommandErrorDto::new("file_request_timeout", "The file request timed out."))?
    }
  };
  // Fail in the source preview before launching a browser on a missing,
  // redirected, oversized or binary page. Reloads reuse these exact bytes.
  let html = read(page.path().to_owned()).await?;
  check_source(&html, &source, truncated)?;
  let (listener, preview) = Preview::bind(page, html).await?;
  let url = preview.url.clone();
  let server = tokio::spawn(async move {
    let _permit = permit;
    let _ = timeout(LIFETIME, preview.serve(listener, read)).await;
  });
  if let Err(error) = super::open(url.as_str()).await {
    server.abort();
    return Err(error);
  }
  Ok(())
}

fn check_source(html: &[u8], source: &str, truncated: bool) -> CommandResult<()> {
  if html.contains(&0) {
    return Err(invalid_file());
  }
  let text = std::str::from_utf8(html).map_err(|_| invalid_file())?;
  // Match previewModel's TextDecoder, including a BOM and any incomplete
  // trailing code point at the preview boundary.
  let visible = &text[..text.floor_char_boundary(TEXT_PREVIEW_LIMIT)];
  if truncated != (html.len() > TEXT_PREVIEW_LIMIT)
    || visible.strip_prefix('\u{feff}').unwrap_or(visible) != source
  {
    return Err(CommandErrorDto::new(
      "ssh_html_changed",
      "The HTML changed. Reopen the source preview to review it.",
    ));
  }
  Ok(())
}

fn invalid_file() -> CommandErrorDto {
  CommandErrorDto::new(
    "invalid_ssh_html",
    "Open a regular UTF-8 HTML file up to 4 MiB on the SSH host.",
  )
}

async fn read_file<F: Future<Output = CommandResult<Response>>>(
  path: &str,
  request: impl Fn(Request) -> F,
) -> CommandResult<Bytes> {
  let Response::Metadata {
    path: resolved,
    entry: Some(entry),
  } = request(Request::Metadata {
    path: path.into(),
    cwd: None,
  })
  .await?
  else {
    return Err(invalid_file());
  };
  if resolved != path
    || entry.path != path
    || entry.is_symlink
    || entry.entry_type != EntryType::File
    || entry.size > u64::from(MAX_READ_BYTES)
  {
    return Err(invalid_file());
  }
  // The read is a separate SSH operation. Check the canonical path again.
  let Response::File {
    path: resolved,
    offset: 0,
    total_size,
    eof: true,
    data_base64,
  } = request(Request::ReadFile {
    path: path.into(),
    cwd: None,
    offset: 0,
    length: u32::try_from(entry.size)
      .map_err(|_| invalid_file())?
      .max(1),
  })
  .await?
  else {
    return Err(invalid_file());
  };
  if resolved != path
    || total_size != entry.size
    || data_base64.len() as u64 != total_size.div_ceil(3) * 4
  {
    return Err(invalid_file());
  }
  let bytes = STANDARD.decode(data_base64).map_err(|_| invalid_file())?;
  if bytes.len() as u64 != total_size {
    return Err(invalid_file());
  }
  Ok(bytes.into())
}

struct Preview {
  page: PagePath,
  html: Bytes,
  host: String,
  prefix: String,
  url: Url,
  policy: HeaderValue,
}

type Reply = hyper::Response<Full<Bytes>>;

impl Preview {
  async fn bind(page: PagePath, html: Bytes) -> CommandResult<(TcpListener, Self)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
      .await
      .map_err(|_| super::browser_error())?;
    let host = listener
      .local_addr()
      .map_err(|_| super::browser_error())?
      .to_string();
    let prefix = format!("/{}/", uuid::Uuid::new_v4().simple());
    let root = format!("http://{host}{prefix}");
    let mut url = Url::parse(&root).map_err(|_| super::browser_error())?;
    url
      .path_segments_mut()
      .map_err(|()| super::browser_error())?
      .pop_if_empty()
      .push(page.filename());
    // Keep the document in an opaque origin, even on a reused loopback port.
    // Relative scripts and styles work without granting fetch or worker access.
    let policy = HeaderValue::from_str(&format!(
      "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' {root}; \
       style-src 'unsafe-inline' {root}; img-src data: blob: {root}; font-src data: {root}; \
       media-src blob: {root}; worker-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )).map_err(|_| super::browser_error())?;
    Ok((
      listener,
      Self {
        page,
        html,
        host,
        prefix,
        url,
        policy,
      },
    ))
  }

  async fn serve<F>(self, listener: TcpListener, read: impl Fn(String) -> F + Send + Sync + 'static)
  where
    F: Future<Output = CommandResult<Bytes>> + Send,
  {
    let state = Arc::new((self, read));
    let mut connections = JoinSet::new();
    // One request per connection. Dropping this set at expiry also cancels
    // outstanding SSH operations and stalled clients.
    for _ in 0..MAX_REQUESTS {
      if connections.len() >= MAX_CONNECTIONS {
        connections.join_next().await;
      }
      let Ok((stream, _)) = listener.accept().await else {
        break;
      };
      let state = state.clone();
      connections.spawn(async move {
        let service = service_fn(|request| async {
          Ok::<_, Infallible>(state.0.reply(request, &state.1).await)
        });
        let connection = http1::Builder::new()
          .keep_alive(false)
          .serve_connection(TokioIo::new(stream), service);
        let _ = timeout(REQUEST_TIME, connection).await;
      });
    }
    while connections.join_next().await.is_some() {}
  }

  async fn reply<B, F: Future<Output = CommandResult<Bytes>>>(
    &self,
    request: hyper::Request<B>,
    read: &impl Fn(String) -> F,
  ) -> Reply {
    let denied = || {
      let mut reply = Reply::new(Full::default());
      *reply.status_mut() = StatusCode::NOT_FOUND;
      reply
    };
    let headers = request.headers();
    let uri = request.uri();
    if !matches!(*request.method(), Method::GET | Method::HEAD)
      || uri.authority().is_some()
      || headers
        .get(header::HOST)
        .is_none_or(|value| value != &self.host)
      || headers.get_all(header::HOST).iter().count() != 1
      || headers
        .get(header::ORIGIN)
        .is_some_and(|value| value != "null")
      || headers.contains_key("service-worker")
      || headers.contains_key(header::TRANSFER_ENCODING)
      || headers
        .get(header::CONTENT_LENGTH)
        .is_some_and(|value| value != "0")
    {
      return denied();
    }
    let Some(relative) = uri.path().strip_prefix(&self.prefix) else {
      return denied();
    };
    let is_page = uri.path() == self.url.path();
    let (bytes, mime) = if is_page {
      (self.html.clone(), "text/html; charset=utf-8")
    } else {
      let Some((path, mime)) = self.page.asset(relative) else {
        return denied();
      };
      let Ok(bytes) = read(path).await else {
        return denied();
      };
      (bytes, mime)
    };
    let length = bytes.len();
    let mut reply = Reply::new(if request.method() == Method::HEAD {
      Full::default()
    } else {
      Full::new(bytes)
    });
    let out = reply.headers_mut();
    out.insert(header::CONTENT_LENGTH, length.into());
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    out.insert(header::CONTENT_SECURITY_POLICY, self.policy.clone());
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out.insert(
      header::REFERRER_POLICY,
      HeaderValue::from_static("no-referrer"),
    );
    out.insert(
      header::X_CONTENT_TYPE_OPTIONS,
      HeaderValue::from_static("nosniff"),
    );
    out.insert(
      "cross-origin-opener-policy",
      HeaderValue::from_static("same-origin"),
    );
    // Module scripts and fonts use CORS from the sandbox's opaque origin.
    if !is_page && headers.contains_key(header::ORIGIN) {
      out.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
      );
    }
    reply
  }
}

#[cfg(test)]
mod tests;
