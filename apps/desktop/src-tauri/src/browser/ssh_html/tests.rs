use std::future::ready;
use std::net::SocketAddr;

use ctl_proto::files::FileEntry;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::*;

const PAGE: &str = "/site/report #1.html";
const HTML: &str = r#"<link rel="stylesheet" href="./style.css">
  <script type="module" src="js/entry.mjs?v=1"></script>"#;

#[tokio::test]
async fn rejects_local_and_non_html_before_requesting_a_file() {
  for (target, path) in [
    (ConnectionTargetDto::Local, PAGE),
    (ConnectionTargetDto::ssh("fixture"), "/site/other.js"),
  ] {
    assert_eq!(
      open_ssh_html(target, path.into(), HTML.into(), false)
        .await
        .unwrap_err()
        .code,
      "invalid_ssh_html"
    );
  }
}

#[test]
fn compares_the_visible_source_even_across_utf8_boundaries() {
  assert!(check_source(b"\xef\xbb\xbfhello", "hello", false).is_ok());
  assert!(check_source(b"hello!", "hello", false).is_err());
  assert!(check_source(b"hello", "hello", true).is_err());
  assert!(check_source(b"\0", "\0", false).is_err());
  let prefix = "a".repeat(1024 * 1024 - 1);
  let page = format!("{prefix}雪");
  assert!(check_source(page.as_bytes(), &prefix, true).is_ok());
  assert!(check_source(page.as_bytes(), "changed", true).is_err());
}

fn metadata() -> FileEntry {
  FileEntry {
    name: "report #1.html".into(),
    path: PAGE.into(),
    entry_type: EntryType::File,
    size: HTML.len() as u64,
    is_symlink: false,
  }
}

#[tokio::test]
async fn checks_canonical_location_and_size_before_and_after_the_read() {
  for entry in [
    FileEntry {
      is_symlink: true,
      ..metadata()
    },
    FileEntry {
      entry_type: EntryType::Other,
      ..metadata()
    },
    FileEntry {
      path: "/other/page.html".into(),
      ..metadata()
    },
    FileEntry {
      size: u64::from(MAX_READ_BYTES) + 1,
      ..metadata()
    },
  ] {
    let result = read_file(PAGE, |request| {
      assert!(matches!(request, Request::Metadata { .. }));
      ready(Ok(Response::Metadata {
        path: PAGE.into(),
        entry: Some(entry.clone()),
      }))
    })
    .await;
    assert!(result.is_err());
  }
  for (path, bytes, eof, valid) in [
    (PAGE, HTML, true, true),
    ("/other/page.html", HTML, true, false),
    (PAGE, "incomplete", true, false),
    (PAGE, HTML, false, false),
  ] {
    let result = read_file(PAGE, |request| {
      assert_eq!(request.location(), (PAGE, None));
      ready(Ok(match request {
        Request::Metadata { .. } => Response::Metadata {
          path: PAGE.into(),
          entry: Some(metadata()),
        },
        Request::ReadFile {
          offset: 0, length, ..
        } if u64::from(length) == metadata().size => Response::File {
          path: path.into(),
          offset: 0,
          total_size: metadata().size,
          eof,
          data_base64: STANDARD.encode(bytes),
        },
        _ => panic!("unexpected request"),
      }))
    })
    .await;
    assert_eq!(result.is_ok(), valid);
  }
}

async fn get(addr: SocketAddr, path: &str, headers: &str) -> String {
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
  let (listener, preview) = Preview::bind(PagePath::new(PAGE).unwrap(), HTML.into())
    .await
    .unwrap();
  let addr = listener.local_addr().unwrap();
  assert!(addr.ip().is_loopback());
  let url = preview.url.clone();
  assert_eq!(url.path(), format!("{}report%20%231.html", preview.prefix));
  let task = tokio::spawn(preview.serve(listener, |path| async move {
    match path.as_str() {
      "/site/js/entry.mjs" => Ok(Bytes::from_static(b"start();")),
      "/site/style.css" => Ok(Bytes::from_static(b"body{}")),
      _ => Err(CommandErrorDto::new(
        "ssh_error",
        "private remote transport error",
      )),
    }
  }));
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
  let missing = get(addr, url.join("missing.js").unwrap().path(), "").await;
  assert!(missing.starts_with("HTTP/1.1 404") && !missing.contains("private"));
  task.abort();
  assert!(task.await.unwrap_err().is_cancelled());
  assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn invalid_requests_never_trigger_ssh_reads() {
  let (_listener, preview) = Preview::bind(PagePath::new(PAGE).unwrap(), HTML.into())
    .await
    .unwrap();
  let asset = format!("{}app.js", preview.prefix);
  let request = || hyper::Request::get(&asset).header(header::HOST, &preview.host);
  for builder in [
    hyper::Request::get(&asset).header(header::HOST, "other.invalid"),
    hyper::Request::get("/wrong/app.js").header(header::HOST, &preview.host),
    hyper::Request::post(&asset).header(header::HOST, &preview.host),
    request().header(header::ORIGIN, "https://other.invalid"),
    request().header("Service-Worker", "script"),
    request().header(header::CONTENT_LENGTH, "1"),
    request().header(header::HOST, "other.invalid"),
    request().uri(format!("{}%2e%2e/app.js", preview.prefix)),
    request().uri(format!("{}private.json", preview.prefix)),
  ] {
    let response = preview
      .reply(builder.body(()).unwrap(), &|_| async {
        panic!("unexpected SSH read")
      })
      .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
  }
}
