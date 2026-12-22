//! A user-initiated, read-only browser preview. Each launch gets its own
//! loopback listener and unguessable path. No SSH credentials enter the URL.

mod paths;
mod remote;

use std::convert::Infallible;
use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use ctl_proto::files::{Request, Response};
use futures_util::stream::try_unfold;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt as _, Full, StreamBody};
use hyper::body::{Bytes, Frame};
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tauri::{State, Url, WebviewWindow};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::timeout;

use self::paths::PagePath;
use self::remote::{RemoteFile, read_html};
use crate::dto::ConnectionTargetDto;
use crate::error::{CommandErrorDto, CommandResult};
use crate::files::FileRequests;

const LIFETIME: Duration = Duration::from_secs(600);
const HEADER_TIME: Duration = Duration::from_secs(45);
const MAX_CONNECTIONS: usize = 4;
const MAX_REQUESTS: usize = 128;
const TEXT_PREVIEW_LIMIT: usize = 1024 * 1024;
static SESSIONS: Semaphore = Semaphore::const_new(8);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenSshHtml {
  document_id: String,
  request_id: String,
  target: ConnectionTargetDto,
  path: String,
  source: String,
  truncated: bool,
}

fn ssh_page(target: &ConnectionTargetDto, path: &str) -> CommandResult<PagePath> {
  if target.is_local() {
    return Err(CommandErrorDto::new(
      "invalid_ssh_html",
      "Select an SSH host to open this page.",
    ));
  }
  PagePath::new(path)
}

#[tauri::command]
pub async fn open_ssh_html(
  window: WebviewWindow,
  state: State<'_, FileRequests>,
  request: OpenSshHtml,
) -> CommandResult<()> {
  let page = ssh_page(&request.target, &request.path)?;
  let permit = SESSIONS.try_acquire().map_err(|_| {
    CommandErrorDto::new(
      "ssh_html_busy",
      "Too many active browser previews. Try again in a few minutes.",
    )
  })?;
  let fetch = move |op| crate::files::execute(request.target.clone(), op);
  // Validate the entire entry before launching. Browser reloads reuse the
  // same bytes, even if the remote file is subsequently replaced.
  let (listener, preview) = state
    .run(
      window.label(),
      &request.document_id,
      &request.request_id,
      async {
        let html = timeout(LIFETIME, read_html(page.path(), &fetch))
          .await
          .map_err(|_| {
            CommandErrorDto::new(
              "file_request_timeout",
              "Reading the SSH HTML file took more than 10 minutes.",
            )
          })??;
        check_source(&html, &request.source, request.truncated)?;
        Preview::bind(page, html).await
      },
    )
    .await?;
  let url = preview.url.clone();
  let server = tokio::spawn(async move {
    let _permit = permit;
    let _ = timeout(
      LIFETIME,
      preview.serve(listener, move |path| read_asset(path, fetch.clone())),
    )
    .await;
  });
  if let Err(error) = super::open(url.as_str()).await {
    server.abort();
    return Err(error);
  }
  Ok(())
}

fn check_source(html: &[u8], source: &str, truncated: bool) -> CommandResult<()> {
  if let Some(index) = html.iter().position(|byte| *byte == 0) {
    return Err(CommandErrorDto::new(
      "ssh_html_binary",
      format!("The SSH HTML file contains a NUL byte at offset {index}."),
    ));
  }
  let text = std::str::from_utf8(html).map_err(|error| {
    CommandErrorDto::new(
      "ssh_html_encoding",
      format!(
        "The SSH HTML file contains invalid UTF-8 at byte {}.",
        error.valid_up_to()
      ),
    )
  })?;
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

type Body = UnsyncBoxBody<Bytes, io::Error>;

fn full(bytes: Bytes) -> Body {
  Full::new(bytes)
    .map_err(|never| match never {})
    .boxed_unsync()
}

struct Asset {
  size: u64,
  body: Body,
}

async fn read_asset<F>(
  path: String,
  request: impl Fn(Request) -> F + Send + Sync + 'static,
) -> CommandResult<Asset>
where
  F: Future<Output = CommandResult<Response>> + Send,
{
  let file = RemoteFile::open(path, &request).await?;
  let size = file.size;
  // Poll the next SSH range only when the browser is ready for more bytes.
  // A disconnect drops the in-flight read. Keep transport errors private.
  let stream = try_unfold((file, request), |(mut file, request)| async move {
    let next = file
      .next(&request)
      .await
      .map_err(|_| io::Error::other("SSH asset read failed"))?;
    Ok::<_, io::Error>(next.map(|chunk| (Frame::data(chunk), (file, request))))
  });
  Ok(Asset {
    size,
    body: StreamBody::new(stream).boxed_unsync(),
  })
}

struct Preview {
  page: PagePath,
  html: Bytes,
  host: String,
  prefix: String,
  url: Url,
  policy: HeaderValue,
}

type Reply = hyper::Response<Body>;

impl Preview {
  async fn bind(page: PagePath, html: Bytes) -> CommandResult<(TcpListener, Self)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
      .await
      .map_err(|error| {
        CommandErrorDto::new(
          "ssh_html_bind",
          format!("Could not start the local preview server. {error}"),
        )
      })?;
    let host = listener
      .local_addr()
      .map_err(CommandErrorDto::backend)?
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
    F: Future<Output = CommandResult<Asset>> + Send,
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
          .timer(hyper_util::rt::TokioTimer::new())
          .header_read_timeout(HEADER_TIME)
          .serve_connection(TokioIo::new(stream), service);
        let _ = connection.await;
      });
    }
    while connections.join_next().await.is_some() {}
  }

  async fn reply<B, F: Future<Output = CommandResult<Asset>>>(
    &self,
    request: hyper::Request<B>,
    read: &impl Fn(String) -> F,
  ) -> Reply {
    let denied = || {
      let mut reply = Reply::new(full(Bytes::new()));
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
    let (asset, mime) = if is_page {
      (
        Asset {
          size: self.html.len() as u64,
          body: full(self.html.clone()),
        },
        "text/html; charset=utf-8",
      )
    } else {
      let Some((path, mime)) = self.page.asset(relative) else {
        return denied();
      };
      let Ok(asset) = read(path).await else {
        return denied();
      };
      (asset, mime)
    };
    let length = asset.size;
    let mut reply = Reply::new(if request.method() == Method::HEAD {
      full(Bytes::new())
    } else {
      asset.body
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
