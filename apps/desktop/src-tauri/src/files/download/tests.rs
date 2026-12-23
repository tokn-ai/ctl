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

#[tokio::test]
async fn saves_binary_data_across_ranges_into_a_new_directory() {
  let root = tempdir().unwrap();
  let directory = root.path().join("Downloads");
  let mut bytes = vec![0xff; MAX_READ_BYTES as usize];
  bytes.extend_from_slice(&[0, 0x80, 0, 42]);
  let reader = source(&root.path().join("archive.bin"), &bytes).await;
  let saved = save(reader, &local, &directory, "archive.bin")
    .await
    .unwrap();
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

  let saved = save(reader, &local, directory.path(), "data.tar.gz")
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

  let error = save(reader, &request, &directory, "data")
    .await
    .unwrap_err();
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
      save(reader, &request, &directory, "data"),
    )
    .await
    .unwrap_err();
  assert_eq!(error.code, "file_request_cancelled");
  assert!(fs::read_dir(directory).unwrap().next().is_none());
}
