//! Keep SSH HTML and its assets on the exact paths approved by the preview.

use ctl_proto::files::{EntryType, Request, Response};
use hyper::body::Bytes;
use tokio::sync::Semaphore;

use crate::error::{CommandErrorDto, CommandResult};
use crate::files::reader::{FileReader, buffered_bytes};

// Only HTML snapshots are retained. Avoid multiplying a large allocation by
// the number of open tabs. Assets flow straight to the browser.
const MEMORY_MIB: usize = 256;
static PAGE_MEMORY: Semaphore = Semaphore::const_new(MEMORY_MIB * 1024 * 1024);

pub(super) async fn open_resolved<F: Future<Output = CommandResult<Response>>>(
  path: &str,
  request: &impl Fn(Request) -> F,
) -> CommandResult<FileReader> {
  FileReader::open_with(path.to_owned(), None, request, |resolved, entry| {
    if entry.is_symlink {
      return Err(CommandErrorDto::new(
        "ssh_html_symlink",
        "The SSH file is a symbolic link. Open its resolved file directly.",
      ));
    }
    if entry.path != path || resolved != path {
      return Err(CommandErrorDto::new(
        "ssh_html_path_changed",
        "The SSH file now resolves to a different path. Reopen the preview.",
      ));
    }
    if entry.entry_type != EntryType::File {
      return Err(CommandErrorDto::new(
        "ssh_html_not_file",
        "The SSH path is not a regular file.",
      ));
    }
    Ok(())
  })
  .await
}

pub(super) async fn read_html<F: Future<Output = CommandResult<Response>>>(
  path: &str,
  request: &impl Fn(Request) -> F,
) -> CommandResult<Bytes> {
  let mut file = open_resolved(path, request).await?;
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
  Ok(buffered_bytes(data, memory))
}
