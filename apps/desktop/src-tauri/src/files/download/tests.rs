use std::fs;

use ctl_proto::files::MAX_READ_BYTES;
use tempfile::tempdir;

use super::*;

async fn local(operation: Request) -> CommandResult<Response> {
  crate::files::execute(ConnectionTargetDto::Local, operation).await
}

async fn source(path: &Path, bytes: &[u8]) -> FileReader {
  fs::write(path, bytes).unwrap();
  FileReader::open(path.to_str().unwrap().into(), None, &local)
    .await
    .unwrap()
}

async fn two_range_source(root: &Path) -> FileReader {
  source(&root.join("data"), &vec![0; MAX_READ_BYTES as usize + 1]).await
}

fn second_read(operation: &Request) -> bool {
  matches!(operation, Request::ReadFile { offset, .. } if *offset == u64::from(MAX_READ_BYTES))
}

fn folder_request(path: &Path) -> DownloadRequest {
  DownloadRequest {
    document_id: "document".into(),
    request_id: "request".into(),
    target: ConnectionTargetDto::Local,
    path: path.to_str().unwrap().into(),
    cwd: None,
    filename: None,
    destination: Destination::ChooseFolder,
  }
}

#[tokio::test]
async fn dismissing_the_picker_skips_even_metadata_and_progress() {
  let root = tempdir().unwrap();
  let request = folder_request(&root.path().join("missing"));
  let saved = download(&request, async { Ok(None) }, |_| panic!("download started"))
    .await
    .unwrap();
  assert!(saved.is_none());
  assert!(fs::read_dir(root.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn uses_the_picked_folder_and_preserves_existing_files() {
  let root = tempdir().unwrap();
  let path = root.path().join("original");
  fs::write(&path, b"original").unwrap();
  let selected = tempdir().unwrap();
  let previous = selected.path().join("link.png");
  fs::write(&previous, b"previous").unwrap();
  let mut request = folder_request(&path);
  request.filename = Some("link.png".into());
  let saved = download(
    &request,
    async { Ok(Some(selected.path().to_owned())) },
    |_| {},
  )
  .await
  .unwrap();
  let expected = selected.path().join("link (1).png");
  assert_eq!(saved.as_deref(), expected.to_str());
  assert_eq!(fs::read(previous).unwrap(), b"previous");
  assert_eq!(fs::read(expected).unwrap(), b"original");
}

#[tokio::test]
async fn does_not_recreate_a_missing_selected_folder() {
  let root = tempdir().unwrap();
  let path = root.path().join("original");
  fs::write(&path, b"original").unwrap();
  let missing = root.path().join("unmounted");
  let error = download(
    &folder_request(&path),
    async { Ok(Some(missing.clone())) },
    |_| {},
  )
  .await
  .unwrap_err();
  assert_eq!(error.code, "download_failed");
  assert!(!missing.exists());
}

#[test]
fn the_webview_cannot_supply_a_destination_path() {
  let mut request = serde_json::json!({
    "document_id": "document", "request_id": "request",
    "target": { "kind": "local" }, "path": "source"
  });
  let default: DownloadRequest = serde_json::from_value(request.clone()).unwrap();
  assert!(matches!(default.destination, Destination::Downloads));
  request["destination"] = "choose_folder".into();
  let chosen: DownloadRequest = serde_json::from_value(request.clone()).unwrap();
  assert!(matches!(chosen.destination, Destination::ChooseFolder));
  request["destination"] = "another/directory".into();
  assert!(serde_json::from_value::<DownloadRequest>(request).is_err());
}

#[tokio::test]
async fn saves_binary_data_and_reports_progress_across_ranges() {
  let root = tempdir().unwrap();
  let directory = root.path().join("Downloads");
  fs::create_dir(&directory).unwrap();
  let mut bytes = vec![0xff; MAX_READ_BYTES as usize];
  bytes.extend_from_slice(&[0, 0x80, 0, 42]);
  let reader = source(&root.path().join("archive.bin"), &bytes).await;
  let mut progress = Vec::new();
  let saved = save(reader, &local, &directory, "archive.bin", |p| {
    progress.push((p.bytes_written, p.total_bytes));
  })
  .await
  .unwrap();
  let total = bytes.len() as u64;
  assert_eq!(
    progress,
    [
      (0, total),
      (u64::from(MAX_READ_BYTES), total),
      (total, total)
    ]
  );
  assert_eq!(saved, directory.join("archive.bin"));
  assert_eq!(fs::read(saved).unwrap(), bytes);
}

#[test]
fn keeps_untrusted_names_inside_downloads_and_visible() {
  for (raw, expected) in [
    ("..", "download"),
    (".env", "_.env"),
    ("../a\\b", "_.._a_b"),
    ("NUL.txt", "_NUL.txt"),
    ("COM1. ", "_COM1"),
    ("file:stream", "file_stream"),
    ("test\u{202e}gpj.bin", "test_gpj.bin"),
    ("photo\n.jpg", "photo_.jpg"),
    ("图像.jpg", "图像.jpg"),
  ] {
    assert_eq!(download_name(raw), expected);
  }
}

#[test]
fn numbers_long_utf8_names_without_splitting_a_character_or_losing_the_extension() {
  let dir = tempdir().unwrap();
  let name = format!("{}.png", "猫".repeat(90));
  for suffix in [".png", " (1).png"] {
    let path = persist(
      NamedTempFile::new_in(dir.path()).unwrap(),
      dir.path(),
      &name,
    )
    .unwrap();
    let saved = path.file_name().unwrap().to_str().unwrap();
    assert!(saved.len() <= 255);
    assert!(saved.ends_with(suffix));
  }
}

#[tokio::test]
async fn saves_an_empty_file_without_requesting_data() {
  let root = tempdir().unwrap();
  let reader = source(&root.path().join("empty"), &[]).await;
  let saved = save(
    reader,
    &|_| async { panic!("unexpected read") },
    root.path(),
    "copy",
    |p| assert_eq!((p.bytes_written, p.total_bytes), (0, 0)),
  )
  .await
  .unwrap();
  assert_eq!(fs::metadata(saved).unwrap().len(), 0);
}

#[tokio::test]
async fn preserves_the_source_and_existing_copies_in_downloads() {
  let directory = tempdir().unwrap();
  let original = directory.path().join("data.tar.gz");
  let existing = directory.path().join("data.tar (1).gz");
  let reader = source(&original, b"original").await;
  fs::write(&existing, b"previous").unwrap();

  let saved = save(reader, &local, directory.path(), "data.tar.gz", |_| {})
    .await
    .unwrap();
  assert_eq!(saved, directory.path().join("data.tar (2).gz"));
  assert_eq!(fs::read(saved).unwrap(), b"original");
  assert_eq!(fs::read(original).unwrap(), b"original");
  assert_eq!(fs::read(existing).unwrap(), b"previous");
}

#[tokio::test]
async fn propagates_ssh_errors_and_removes_the_partial_download() {
  let root = tempdir().unwrap();
  let directory = root.path().join("Downloads");
  fs::create_dir(&directory).unwrap();
  let reader = two_range_source(root.path()).await;
  let request = |operation| async move {
    if second_read(&operation) {
      return Ok(Response::Error {
        code: "permission_denied".into(),
        message: "SSH file access revoked".into(),
      });
    }
    local(operation).await
  };

  let mut written = Vec::new();
  let error = save(reader, &request, &directory, "data", |p| {
    written.push(p.bytes_written);
  })
  .await
  .unwrap_err();
  assert_eq!(written, [0, u64::from(MAX_READ_BYTES)]);
  assert_eq!(
    error,
    CommandErrorDto::new("permission_denied", "SSH file access revoked")
  );
  assert!(fs::read_dir(directory).unwrap().next().is_none());
}

#[tokio::test]
async fn cancelling_the_second_read_removes_the_partial_download() {
  let root = tempdir().unwrap();
  let directory = root.path().join("Downloads");
  fs::create_dir(&directory).unwrap();
  let reader = two_range_source(root.path()).await;
  let state = &FileRequests::default();
  state.page_started("preview");
  let document = &state.document("preview").unwrap();
  let id = &uuid::Uuid::new_v4().to_string();
  let request = |operation| async move {
    if second_read(&operation) {
      state.cancel("preview", document, id);
      return std::future::pending().await;
    }
    local(operation).await
  };

  let error = state
    .run(
      "preview",
      document,
      id,
      save(reader, &request, &directory, "data", |_| {}),
    )
    .await
    .unwrap_err();
  assert_eq!(error.code, "file_request_cancelled");
  assert!(fs::read_dir(directory).unwrap().next().is_none());
}
