//! The file service accepts one bounded operation per SSH stream. Recheck
//! the canonical path, size and range on every response, including the last.

use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ctl_proto::files::{EntryType, MAX_READ_BYTES, Request, Response};
use hyper::body::Bytes;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::timeout;

use crate::error::{CommandErrorDto, CommandResult};

const REQUEST_TIME: Duration = Duration::from_secs(45);
// Only HTML snapshots are retained. Avoid multiplying a large allocation by
// the number of open tabs. Assets flow straight to the browser.
const MEMORY_MIB: usize = 256;
static PAGE_MEMORY: Semaphore = Semaphore::const_new(MEMORY_MIB * 1024 * 1024);
// Count both outstanding SSH operations and chunks still queued for HTTP.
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

pub(super) struct RemoteFile {
  path: String,
  offset: u64,
  pub(super) size: u64,
}

async fn call(
  request: impl Future<Output = CommandResult<Response>>,
  operation: &str,
) -> CommandResult<Response> {
  let response = timeout(REQUEST_TIME, request).await.map_err(|_| {
    CommandErrorDto::new("file_request_timeout", format!("Timed out {operation}."))
  })??;
  match response {
    Response::Error { code, message } => Err(CommandErrorDto::new(code, message)),
    other => Ok(other),
  }
}

fn invalid_response(message: impl Into<String>) -> CommandErrorDto {
  CommandErrorDto::new("ssh_html_invalid_response", message)
}

fn changed_path() -> CommandErrorDto {
  CommandErrorDto::new(
    "ssh_html_path_changed",
    "The SSH file now resolves to a different path. Reopen the preview.",
  )
}

impl RemoteFile {
  pub(super) async fn open<F: Future<Output = CommandResult<Response>>>(
    path: String,
    request: &impl Fn(Request) -> F,
  ) -> CommandResult<Self> {
    let Response::Metadata {
      path: resolved,
      entry,
    } = call(
      request(Request::Metadata {
        path: path.clone(),
        cwd: None,
      }),
      "checking the SSH file",
    )
    .await?
    else {
      return Err(invalid_response(
        "The SSH file service did not return file metadata.",
      ));
    };
    let entry = entry.ok_or_else(|| {
      CommandErrorDto::new("not_found", "The file no longer exists on the SSH host.")
    })?;
    if entry.is_symlink {
      return Err(CommandErrorDto::new(
        "ssh_html_symlink",
        "The SSH file is a symbolic link. Open its resolved file directly.",
      ));
    }
    if entry.path != path || resolved != path {
      return Err(changed_path());
    }
    if entry.entry_type != EntryType::File {
      return Err(CommandErrorDto::new(
        "ssh_html_not_file",
        "The SSH path is not a regular file.",
      ));
    }
    Ok(Self {
      path,
      size: entry.size,
      offset: 0,
    })
  }

  pub(super) async fn next<F: Future<Output = CommandResult<Response>>>(
    &mut self,
    request: &impl Fn(Request) -> F,
  ) -> CommandResult<Option<Bytes>> {
    if self.offset == self.size {
      return Ok(None);
    }
    let slot = timeout(REQUEST_TIME, CHUNKS.acquire())
      .await
      .map_err(|_| {
        CommandErrorDto::new(
          "ssh_html_busy",
          "Timed out waiting for an available SSH preview read.",
        )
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
      &format!("reading the SSH file at byte {}", self.offset),
    )
    .await?
    else {
      return Err(invalid_response(
        "The SSH file service did not return file data.",
      ));
    };
    if path != self.path {
      return Err(changed_path());
    }
    if total_size != self.size {
      return Err(CommandErrorDto::new(
        "ssh_html_changed",
        format!(
          "The SSH file changed size from {} to {total_size} bytes while opening. Reopen the preview.",
          self.size,
        ),
      ));
    }
    if offset != self.offset {
      return Err(invalid_response(format!(
        "The SSH file service returned byte {offset} instead of byte {}.",
        self.offset
      )));
    }
    let end = offset + u64::from(length);
    if eof != (end == self.size) {
      return Err(invalid_response(format!(
        "Unexpected end-of-file marker for SSH bytes {offset} through {}.",
        end - 1
      )));
    }
    if data_base64.len() > (length as usize).div_ceil(3) * 4 {
      return Err(invalid_response(format!(
        "The SSH file service returned too much data at byte {offset}."
      )));
    }
    let bytes = STANDARD.decode(data_base64).map_err(|_| {
      invalid_response(format!(
        "Invalid base64 in the SSH response at byte {offset}."
      ))
    })?;
    if bytes.len() != length as usize {
      return Err(invalid_response(format!(
        "Expected {length} SSH file bytes at offset {offset}, received {}.",
        bytes.len()
      )));
    }
    self.offset = end;
    Ok(Some(Bytes::from_owner(Buffer {
      data: bytes,
      _memory: slot,
    })))
  }
}

pub(super) async fn read_html<F: Future<Output = CommandResult<Response>>>(
  path: &str,
  request: &impl Fn(Request) -> F,
) -> CommandResult<Bytes> {
  let mut file = RemoteFile::open(path.to_owned(), request).await?;
  let size = file.size;
  let budget = || {
    CommandErrorDto::new(
      "ssh_html_memory",
      format!(
        "This page needs {size} bytes. SSH HTML previews share {MEMORY_MIB} MiB of memory, with {} bytes currently available.",
        PAGE_MEMORY.available_permits()
      ),
    )
  };
  let count = u32::try_from(size).map_err(|_| budget())?;
  if count as usize > MEMORY_MIB * 1024 * 1024 {
    return Err(budget());
  }
  let memory = PAGE_MEMORY.try_acquire_many(count).map_err(|_| budget())?;
  let mut data = Vec::new();
  data.try_reserve_exact(count as usize).map_err(|_| {
    CommandErrorDto::new(
      "ssh_html_memory",
      format!("Could not allocate {size} bytes for the SSH HTML preview."),
    )
  })?;
  while let Some(chunk) = file.next(request).await? {
    data.extend_from_slice(&chunk);
  }
  Ok(Bytes::from_owner(Buffer {
    data,
    _memory: memory,
  }))
}
