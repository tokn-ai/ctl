use std::future::ready;
use std::net::SocketAddr;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ctl_proto::files::{EntryType, FileEntry, MAX_READ_BYTES};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use std::sync::Arc;

use super::*;

impl PreviewServer {
  pub(super) async fn register<F>(
    &self,
    page: PagePath,
    html: Bytes,
    read: impl Fn(String) -> F + Send + Sync + 'static,
  ) -> CommandResult<server::Launch>
  where
    F: Future<Output = CommandResult<Asset>> + Send + 'static,
  {
    self.publish(self.reserve()?, page, html, read).await
  }
}

const PAGE: &str = "/site/report #1.html";
const HTML: &str = r#"<link rel="stylesheet" href="./style.css">
  <script type="module" src="js/entry.mjs?v=1"></script>"#;

#[test]
fn rejects_local_and_non_html_before_requesting_a_file() {
  for (target, path) in [
    (ConnectionTargetDto::Local, PAGE),
    (ConnectionTargetDto::ssh("fixture"), "/site/other.js"),
  ] {
    assert_eq!(
      ssh_page(&target, path).unwrap_err().code,
      "invalid_ssh_html"
    );
  }
}

#[test]
fn compares_the_visible_source_even_across_utf8_boundaries() {
  assert!(check_source(b"\xef\xbb\xbfhello", "hello", false).is_ok());
  assert!(check_source(b"hello!", "hello", false).is_err());
  assert!(check_source(b"hello", "hello", true).is_err());
  assert_eq!(
    check_source(b"\0", "\0", false).unwrap_err().code,
    "ssh_html_binary"
  );
  assert!(
    check_source(b"x\xff", "x", false)
      .unwrap_err()
      .message
      .contains("UTF-8 at byte 1")
  );
  let prefix = "a".repeat(1024 * 1024 - 1);
  let page = format!("{prefix}雪");
  assert!(check_source(page.as_bytes(), &prefix, true).is_ok());
  assert!(check_source(page.as_bytes(), "changed", true).is_err());
}

fn metadata(path: &str, size: u64) -> FileEntry {
  FileEntry {
    name: path.rsplit('/').next().unwrap().into(),
    path: path.into(),
    entry_type: EntryType::File,
    size,
    is_symlink: false,
  }
}

fn fixture(request: Request, bytes: &[u8]) -> Response {
  assert_eq!(request.location().1, None);
  let size = bytes.len() as u64;
  match request {
    Request::Metadata { path, .. } => Response::Metadata {
      entry: Some(metadata(&path, size)),
      path,
    },
    Request::ReadFile {
      path,
      offset,
      length,
      ..
    } => {
      assert!(length > 0 && length <= MAX_READ_BYTES);
      assert_eq!(
        u64::from(length),
        (size - offset).min(u64::from(MAX_READ_BYTES))
      );
      let start = usize::try_from(offset).unwrap();
      let end = start + length as usize;
      Response::File {
        path,
        offset,
        total_size: size,
        eof: end == bytes.len(),
        data_base64: STANDARD.encode(&bytes[start..end]),
      }
    }
    _ => panic!("unexpected request"),
  }
}

#[tokio::test]
async fn explains_metadata_failures_before_requesting_data() {
  let entry = metadata(PAGE, 10);
  for (entry, code) in [
    (None, "not_found"),
    (
      Some(FileEntry {
        is_symlink: true,
        ..entry.clone()
      }),
      "ssh_html_symlink",
    ),
    (
      Some(FileEntry {
        entry_type: EntryType::Other,
        ..entry.clone()
      }),
      "ssh_html_not_file",
    ),
    (
      Some(metadata("/other/page.html", 10)),
      "ssh_html_path_changed",
    ),
    (Some(metadata(PAGE, u64::MAX)), "ssh_html_memory"),
  ] {
    let result = read_html(PAGE, &|request| {
      assert!(matches!(request, Request::Metadata { .. }));
      ready(Ok(Response::Metadata {
        path: PAGE.into(),
        entry: entry.clone(),
      }))
    })
    .await;
    assert_eq!(result.unwrap_err().code, code);
  }
}

#[tokio::test]
async fn propagates_ssh_failures_even_after_a_complete_first_chunk() {
  let expected = CommandErrorDto::new(
    "permission_denied",
    "Permission denied by the SSH file service.",
  );
  let bytes = vec![b'a'; MAX_READ_BYTES as usize + 1];
  let result = read_html(PAGE, &|request| {
    if matches!(request, Request::ReadFile { offset, .. } if offset == u64::from(MAX_READ_BYTES)) {
      return ready(Ok(Response::Error {
        code: expected.code.clone(),
        message: expected.message.clone(),
      }));
    }
    ready(Ok(fixture(request, &bytes)))
  })
  .await;
  assert_eq!(result.unwrap_err(), expected);
  let result = read_html(PAGE, &|_| {
    ready(Err(CommandErrorDto::new(
      "ssh_connection",
      "Connection lost.",
    )))
  })
  .await;
  assert_eq!(result.unwrap_err().message, "Connection lost.");
}

#[tokio::test]
async fn rejects_unexpected_path_range_size_or_data_on_every_read() {
  let bytes = b"test";
  for (failure, description) in [
    ("path", "different path"),
    ("size", "changed size"),
    ("offset", "instead of byte"),
    ("eof", "end-of-file"),
    ("short", "received 3"),
    ("base64", "Invalid base64"),
  ] {
    let result = read_html(PAGE, &|request| {
      let mut response = fixture(request, bytes);
      if let Response::File {
        path,
        offset,
        total_size,
        eof,
        data_base64,
      } = &mut response
      {
        match failure {
          "path" => *path = "/other/page.html".into(),
          "size" => *total_size += 1,
          "offset" => *offset += 1,
          "eof" => *eof = false,
          "short" => *data_base64 = STANDARD.encode(&bytes[..3]),
          "base64" => *data_base64 = "!!!".into(),
          _ => unreachable!(),
        }
      }
      ready(Ok(response))
    })
    .await;
    assert!(
      result.unwrap_err().message.contains(description),
      "{failure}"
    );
  }
}

#[tokio::test]
async fn reads_html_across_multiple_chunks_and_keeps_utf8_boundaries_intact() {
  let chunk = MAX_READ_BYTES as usize;
  let page = format!("{}雪{}", "a".repeat(chunk - 1), "b".repeat(chunk));
  let html = read_html(PAGE, &|op| ready(Ok(fixture(op, page.as_bytes()))))
    .await
    .unwrap();
  assert_eq!(&html[..], page.as_bytes());
  assert!(check_source(&html, &page[..TEXT_PREVIEW_LIMIT], true).is_ok());
  assert!(
    read_html(PAGE, &|op| ready(Ok(fixture(op, b""))))
      .await
      .unwrap()
      .is_empty()
  );
}

#[tokio::test]
async fn streams_assets_on_demand_and_aborts_on_a_redirected_later_chunk() {
  use std::sync::atomic::{AtomicUsize, Ordering};

  let reads = Arc::new(AtomicUsize::new(0));
  let seen = reads.clone();
  let bytes = vec![b'a'; 2 * MAX_READ_BYTES as usize];
  let mut asset = read_asset("/site/media.mp4".into(), move |op| {
    let mut response = fixture(op, &bytes);
    if let Response::File { path, offset, .. } = &mut response {
      seen.fetch_add(1, Ordering::Relaxed);
      if *offset > 0 {
        *path = "/other/media.mp4".into();
      }
    }
    ready(Ok(response))
  })
  .await
  .unwrap();
  assert_eq!(reads.load(Ordering::Relaxed), 0);
  assert_eq!(asset.size, 2 * u64::from(MAX_READ_BYTES));
  let frame = asset
    .body
    .frame()
    .await
    .unwrap()
    .unwrap()
    .into_data()
    .unwrap();
  assert_eq!(frame.len(), MAX_READ_BYTES as usize);
  assert_eq!(reads.load(Ordering::Relaxed), 1);
  assert!(asset.body.frame().await.unwrap().is_err());
  assert_eq!(reads.load(Ordering::Relaxed), 2);
}

pub(super) async fn get(addr: SocketAddr, path: &str, headers: &str) -> String {
  let mut socket = TcpStream::connect(addr).await.unwrap();
  socket
    .write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n").as_bytes())
    .await
    .unwrap();
  let mut reply = String::new();
  socket.read_to_string(&mut reply).await.unwrap();
  reply
}

#[tokio::test]
async fn serves_the_selected_page_and_relative_assets_over_loopback() {
  let server = PreviewServer::default();
  let launch = server
    .register(PagePath::new(PAGE).unwrap(), HTML.into(), |path| {
      read_asset(path, |op| {
        ready(match op.location().0 {
          "/site/js/entry.mjs" => Ok(fixture(op, b"start();")),
          "/site/style.css" => Ok(fixture(op, b"body{}")),
          "/site/large.js" => Ok(fixture(op, &vec![b'x'; MAX_READ_BYTES as usize + 7])),
          _ => Err(CommandErrorDto::new(
            "ssh_error",
            "private remote transport error",
          )),
        })
      })
    })
    .await
    .unwrap();
  let url = launch.url.clone();
  let addr = url.socket_addrs(|| None).unwrap()[0];
  assert!(addr.ip().is_loopback());
  assert!(url.path().ends_with("/report%20%231.html"));
  launch.keep();
  let page = get(addr, url.path(), "").await;
  assert!(page.starts_with("HTTP/1.1 200") && page.ends_with(HTML));
  assert!(page.contains("content-type: text/html; charset=utf-8"));
  assert!(page.contains("sandbox allow-scripts; default-src 'none'"));
  assert!(!page.contains("allow-same-origin"));
  assert!(page.contains("referrer-policy: no-referrer"));
  assert!(!page.contains("access-control-allow-origin"));
  let script = get(
    addr,
    &format!("{}?v=1", url.join("js/entry.mjs").unwrap().path()),
    "Origin: null\r\n",
  )
  .await;
  assert!(script.contains("content-type: text/javascript") && script.ends_with("start();"));
  assert!(script.contains("access-control-allow-origin: *"));
  let css = get(addr, url.join("style.css").unwrap().path(), "").await;
  assert!(css.contains("content-type: text/css") && css.ends_with("body{}"));
  let large = get(addr, url.join("large.js").unwrap().path(), "").await;
  let (headers, body) = large.split_once("\r\n\r\n").unwrap();
  assert!(headers.contains(&format!("content-length: {}", MAX_READ_BYTES + 7)));
  assert_eq!(body.len(), MAX_READ_BYTES as usize + 7);
  assert!(body.bytes().all(|byte| byte == b'x'));
  let missing = get(addr, url.join("missing.js").unwrap().path(), "").await;
  assert!(missing.starts_with("HTTP/1.1 404") && !missing.contains("private"));
}

#[tokio::test]
async fn invalid_requests_never_trigger_ssh_reads() {
  let host = "localhost:1234";
  let preview = Preview::new(host, PagePath::new(PAGE).unwrap(), HTML.into()).unwrap();
  let asset = format!("{}app.js", preview.prefix);
  let request = || hyper::Request::get(&asset).header(header::HOST, host);
  for builder in [
    hyper::Request::get(&asset).header(header::HOST, "other.invalid"),
    hyper::Request::get("/wrong/app.js").header(header::HOST, host),
    hyper::Request::post(&asset).header(header::HOST, host),
    request().header(header::ORIGIN, "https://other.invalid"),
    request()
      .header(header::ORIGIN, "null")
      .header(header::ORIGIN, "null"),
    request().header("Service-Worker", "script"),
    request().header(header::CONTENT_LENGTH, "1"),
    request().header(header::HOST, "other.invalid"),
    request().uri(format!("{}%2e%2e/app.js", preview.prefix)),
    request().uri(format!("{}private.json", preview.prefix)),
  ] {
    let request = builder.body(()).unwrap();
    if !valid_request(host, &request) {
      continue;
    }
    let response = preview
      .reply(request, &|_| async { panic!("unexpected SSH read") })
      .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
  }
}
