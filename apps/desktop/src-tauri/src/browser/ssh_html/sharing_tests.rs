use std::future::{Ready, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::tests::get;
use super::*;

fn script_reader(
  script: &'static [u8],
  reads: Arc<AtomicUsize>,
) -> impl Fn(String) -> Ready<CommandResult<Asset>> {
  move |path| {
    reads.fetch_add(1, Ordering::Relaxed);
    assert_eq!(path, "/site/app.js");
    ready(Ok(Asset {
      size: script.len() as u64,
      body: full(Bytes::from_static(script)),
    }))
  }
}

fn assert_scoped_policy(response: &str, url: &Url, other: &Url) {
  let policy = response
    .lines()
    .find_map(|line| line.strip_prefix("content-security-policy: "))
    .unwrap();
  let root = url.join(".").unwrap();
  assert!(!policy.contains(other.join(".").unwrap().as_str()));
  assert!(!policy.contains("'self'"));
  for name in [
    "script-src",
    "style-src",
    "img-src",
    "font-src",
    "media-src",
  ] {
    let directive = policy
      .split(';')
      .map(str::trim)
      .find(|part| part.starts_with(name))
      .unwrap();
    assert!(
      directive
        .split_ascii_whitespace()
        .any(|source| source == root.as_str()),
      "{directive}"
    );
  }
}

#[tokio::test]
async fn concurrent_previews_share_one_port_and_isolate_identical_remote_paths() {
  let server = PreviewServer::default();
  let reads = Arc::new(AtomicUsize::new(0));
  let (first, second) = tokio::join!(
    server.register(
      PagePath::new("/site/index.html").unwrap(),
      Bytes::from_static(b"first page"),
      script_reader(b"first();", reads.clone()),
    ),
    server.register(
      PagePath::new("/site/index.html").unwrap(),
      Bytes::from_static(b"second page"),
      script_reader(b"second();", reads.clone()),
    ),
  );
  let (first, second) = (first.unwrap(), second.unwrap());
  let (a, b) = (first.url.clone(), second.url.clone());
  first.keep();
  second.keep();
  let addr = a.socket_addrs(|| None).unwrap()[0];
  assert!(addr.ip().is_loopback());
  assert_eq!(a.origin(), b.origin());
  let (root_a, root_b) = (a.join(".").unwrap(), b.join(".").unwrap());
  assert_ne!(root_a.path(), root_b.path());
  // Send the raw request targets so URL normalization cannot erase traversal.
  for path in [
    "/app.js".to_owned(),
    "/unknown/app.js".to_owned(),
    format!("{}extra/app.js", root_a.path().trim_end_matches('/')),
    format!("{}%2e%2e{}app.js", root_a.path(), root_b.path()),
    format!("{}%2e%2e%2fapp.js", root_b.path()),
  ] {
    let response = get(addr, &path, "").await;
    assert!(response.starts_with("HTTP/1.1 404"), "{path}");
  }
  assert_eq!(reads.load(Ordering::Relaxed), 0);
  for (url, other, html, script) in [
    (&a, &b, "first page", "first();"),
    (&b, &a, "second page", "second();"),
  ] {
    let page = get(addr, url.path(), "").await;
    assert!(page.starts_with("HTTP/1.1 200") && page.ends_with(html));
    assert_scoped_policy(&page, url, other);
    let asset = get(addr, url.join("app.js").unwrap().path(), "").await;
    assert!(asset.starts_with("HTTP/1.1 200") && asset.ends_with(script));
    assert_scoped_policy(&asset, url, other);
  }
  assert_eq!(reads.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn dropping_a_pending_launch_revokes_only_its_own_page_and_assets() {
  let server = PreviewServer::default();
  let reads = Arc::new(AtomicUsize::new(0));
  let launched = server
    .register(
      PagePath::new("/site/index.html").unwrap(),
      Bytes::from_static(b"live"),
      script_reader(b"live();", reads.clone()),
    )
    .await
    .unwrap();
  let live = launched.url.clone();
  launched.keep();
  let pending = server
    .register(
      PagePath::new("/site/index.html").unwrap(),
      Bytes::from_static(b"cancelled"),
      script_reader(b"cancelled();", reads.clone()),
    )
    .await
    .unwrap();
  let revoked = pending.url.clone();
  drop(pending);

  let addr = live.socket_addrs(|| None).unwrap()[0];
  assert_eq!(live.origin(), revoked.origin());
  for url in [revoked.join("app.js").unwrap(), revoked] {
    assert!(get(addr, url.path(), "").await.starts_with("HTTP/1.1 404"));
  }
  assert_eq!(reads.load(Ordering::Relaxed), 0);
  assert!(get(addr, live.path(), "").await.ends_with("live"));
  let asset = get(addr, live.join("app.js").unwrap().path(), "").await;
  assert!(asset.ends_with("live();"));
  assert_eq!(reads.load(Ordering::Relaxed), 1);
}
