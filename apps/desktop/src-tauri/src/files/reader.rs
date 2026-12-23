//! Read a file incrementally, pinning the resolved path and size across ranges.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ctl_proto::files::{EntryType, FileEntry, MAX_READ_BYTES, Request, Response};
use hyper::body::Bytes;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::timeout;

use super::REQUEST_TIMEOUT;
use crate::error::{CommandErrorDto, CommandResult};

// Limit both in-flight reads and chunks still queued by a slow consumer.
static CHUNKS: Semaphore = Semaphore::const_new(8);

struct Buffer {
  data: Vec<u8>,
  _memory: SemaphorePermit<'static>,
}

impl AsRef<[u8]> for Buffer {
  fn as_ref(&self) -> &[u8] {
    &self.data
  }
}

pub(crate) fn buffered_bytes(data: Vec<u8>, permit: SemaphorePermit<'static>) -> Bytes {
  Bytes::from_owner(Buffer {
    data,
    _memory: permit,
  })
}

pub(crate) struct FileReader {
  path: String,
  offset: u64,
  pub(crate) size: u64,
  /// Source metadata only. Never use this directly as a local path.
  pub(crate) name: String,
}

async fn call(
  request: impl Future<Output = CommandResult<Response>>,
  operation: &str,
) -> CommandResult<Response> {
  let response = timeout(REQUEST_TIMEOUT, request).await.map_err(|_| {
    CommandErrorDto::new("file_request_timeout", format!("Timed out {operation}."))
  })??;
  match response {
    Response::Error { code, message } => Err(CommandErrorDto::new(code, message)),
    other => Ok(other),
  }
}

fn invalid_response(message: impl Into<String>) -> CommandErrorDto {
  CommandErrorDto::new("file_invalid_response", message)
}

fn changed_path() -> CommandErrorDto {
  CommandErrorDto::new(
    "file_path_changed",
    "The file now resolves to a different path. Reopen the preview.",
  )
}

impl FileReader {
  pub(crate) async fn open<F: Future<Output = CommandResult<Response>>>(
    path: String,
    cwd: Option<String>,
    request: &impl Fn(Request) -> F,
  ) -> CommandResult<Self> {
    Self::open_with(path, cwd, request, |resolved, entry| {
      if entry.path != resolved {
        return Err(changed_path());
      }
      if entry.entry_type != EntryType::File {
        return Err(CommandErrorDto::new(
          "file_not_regular",
          "Only regular files can be downloaded.",
        ));
      }
      Ok(())
    })
    .await
  }

  /// Browser assets have stricter path and symlink requirements than downloads.
  pub(crate) async fn open_with<F: Future<Output = CommandResult<Response>>>(
    path: String,
    cwd: Option<String>,
    request: &impl Fn(Request) -> F,
    validate: impl FnOnce(&str, &FileEntry) -> CommandResult<()>,
  ) -> CommandResult<Self> {
    let Response::Metadata {
      path: resolved,
      entry,
    } = call(
      request(Request::Metadata { path, cwd }),
      "checking the file",
    )
    .await?
    else {
      return Err(invalid_response(
        "The file service did not return file metadata.",
      ));
    };
    let entry =
      entry.ok_or_else(|| CommandErrorDto::new("not_found", "The file no longer exists."))?;
    validate(&resolved, &entry)?;
    Ok(Self {
      path: resolved,
      name: entry.name,
      size: entry.size,
      offset: 0,
    })
  }

  pub(crate) async fn next<F: Future<Output = CommandResult<Response>>>(
    &mut self,
    request: &impl Fn(Request) -> F,
  ) -> CommandResult<Option<Bytes>> {
    if self.offset == self.size {
      return Ok(None);
    }
    let slot = timeout(REQUEST_TIMEOUT, CHUNKS.acquire())
      .await
      .map_err(|_| {
        CommandErrorDto::new("file_busy", "Timed out waiting for an available file read.")
      })?
      .expect("the static read semaphore is never closed");
    let length = u32::try_from(self.size - self.offset)
      .unwrap_or(MAX_READ_BYTES)
      .min(MAX_READ_BYTES);
    let Response::File {
      path,
      offset,
      total_size,
      eof,
      data_base64,
    } = call(
      request(Request::ReadFile {
        path: self.path.clone(),
        cwd: None,
        offset: self.offset,
        length,
      }),
      &format!("reading the file at byte {}", self.offset),
    )
    .await?
    else {
      return Err(invalid_response(
        "The file service did not return file data.",
      ));
    };
    if path != self.path {
      return Err(changed_path());
    }
    if total_size != self.size {
      return Err(CommandErrorDto::new(
        "file_changed",
        format!(
          "The file changed size from {} to {total_size} bytes while reading. Reopen the preview.",
          self.size,
        ),
      ));
    }
    if offset != self.offset {
      return Err(invalid_response(format!(
        "The file service returned byte {offset} instead of byte {}.",
        self.offset
      )));
    }
    let end = offset + u64::from(length);
    if eof != (end == self.size) {
      return Err(invalid_response(format!(
        "Unexpected end-of-file marker for bytes {offset} through {}.",
        end - 1
      )));
    }
    if data_base64.len() > (length as usize).div_ceil(3) * 4 {
      return Err(invalid_response(format!(
        "The file service returned too much data at byte {offset}."
      )));
    }
    let bytes = STANDARD
      .decode(data_base64)
      .map_err(|_| invalid_response(format!("Invalid base64 in the response at byte {offset}.")))?;
    if bytes.len() != length as usize {
      return Err(invalid_response(format!(
        "Expected {length} file bytes at offset {offset}, received {}.",
        bytes.len()
      )));
    }
    self.offset = end;
    Ok(Some(buffered_bytes(bytes, slot)))
  }
}

#[cfg(test)]
mod tests {
  use std::future::ready;

  use super::*;

  fn entry() -> FileEntry {
    FileEntry {
      name: "linked.bin".into(),
      path: "/resolved/data".into(),
      entry_type: EntryType::File,
      size: 2,
      is_symlink: true,
    }
  }

  #[tokio::test]
  async fn resolves_the_original_link_once_and_reads_binary_bytes_by_canonical_path() {
    let request = |op: Request| {
      ready(Ok(match op {
        Request::Metadata { path, cwd } => {
          assert_eq!(path, "linked.bin");
          assert_eq!(cwd.as_deref(), Some("/pane"));
          Response::Metadata {
            path: entry().path,
            entry: Some(entry()),
          }
        }
        Request::ReadFile {
          path,
          cwd: None,
          offset: 0,
          length: 2,
        } => {
          assert_eq!(path, entry().path);
          Response::File {
            path,
            offset: 0,
            total_size: 2,
            eof: true,
            data_base64: STANDARD.encode([0, 255]),
          }
        }
        _ => panic!("unexpected file request"),
      }))
    };
    let mut reader = FileReader::open("linked.bin".into(), Some("/pane".into()), &request)
      .await
      .unwrap();
    assert_eq!(reader.name, "linked.bin");
    assert_eq!(
      &reader.next(&request).await.unwrap().unwrap()[..],
      &[0, 255]
    );
    assert!(reader.next(&request).await.unwrap().is_none());
  }

  #[tokio::test]
  async fn rejects_inconsistent_metadata_and_non_regular_files_before_reading() {
    for (path, entry_type) in [
      ("/different", EntryType::File),
      ("/resolved/data", EntryType::Directory),
      ("/resolved/data", EntryType::Other),
    ] {
      let result = FileReader::open("linked.bin".into(), Some("/pane".into()), &|op| {
        assert!(matches!(op, Request::Metadata { .. }));
        ready(Ok(Response::Metadata {
          path: path.into(),
          entry: Some(FileEntry {
            entry_type,
            ..entry()
          }),
        }))
      })
      .await;
      assert!(result.is_err());
    }
  }
}
