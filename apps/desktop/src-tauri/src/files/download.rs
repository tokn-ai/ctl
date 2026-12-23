//! Save complete files without exposing a destination path to webview callers.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use ctl_proto::files::{Request, Response};
use serde::Deserialize;
use tauri::{State, WebviewWindow};
use tempfile::NamedTempFile;

use super::{FileRequests, reader::FileReader};
use crate::dto::ConnectionTargetDto;
use crate::error::{CommandErrorDto, CommandResult};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadRequest {
  document_id: String,
  request_id: String,
  target: ConnectionTargetDto,
  path: String,
  cwd: Option<String>,
  // A resolved link may have a different name from the file it points to.
  filename: Option<String>,
}

#[tauri::command]
pub async fn download_file(
  window: WebviewWindow,
  state: State<'_, FileRequests>,
  request: DownloadRequest,
) -> CommandResult<String> {
  state
    .run(
      window.label(),
      &request.document_id,
      &request.request_id,
      async {
        let fetch = |op| super::execute(request.target.clone(), op);
        let source = FileReader::open(request.path, request.cwd, &fetch).await?;
        let directory = dirs::download_dir()
          .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
          .filter(|dir| dir.is_absolute())
          .ok_or_else(|| {
            CommandErrorDto::new(
              "download_directory",
              "Could not locate the Downloads folder.",
            )
          })?;
        let name = request.filename.unwrap_or_else(|| source.name.clone());
        let path = save(source, &fetch, &directory, &name).await?;
        Ok(path.to_string_lossy().into_owned())
      },
    )
    .await
}

// Both the webview and an SSH host can supply a name. Keep it a single,
// visible filename even across platforms, excluding Windows device names,
// alternate data streams and bidirectional text overrides.
fn download_name(name: &str) -> String {
  let invalid = |c: char| {
    c.is_control()
      || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'
        | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
  };
  let mut name = name.replace(invalid, "_");
  name.truncate(name.trim_end_matches(['.', ' ']).len());
  if name.is_empty() {
    return "download".to_owned();
  }
  if name.starts_with('.') || super::reserved_device_name(&name) {
    name.insert(0, '_');
  }
  name
}

fn save_error(error: io::Error) -> CommandErrorDto {
  CommandErrorDto::new(
    "download_failed",
    format!("Could not save the download: {error}"),
  )
}

async fn save<F: Future<Output = CommandResult<Response>>>(
  mut source: FileReader,
  request: &impl Fn(Request) -> F,
  directory: &Path,
  name: &str,
) -> CommandResult<PathBuf> {
  let folder = directory.to_owned();
  // The temporary file stays on the destination filesystem. Cancellation or
  // a failed range drops it without exposing a partial file under its final name.
  let mut temp = tokio::task::spawn_blocking(move || {
    std::fs::create_dir_all(&folder)?;
    NamedTempFile::new_in(folder)
  })
  .await
  .map_err(CommandErrorDto::backend)?
  .map_err(save_error)?;
  while let Some(chunk) = source.next(request).await? {
    temp = tokio::task::spawn_blocking(move || {
      temp.write_all(&chunk)?;
      Ok::<_, io::Error>(temp)
    })
    .await
    .map_err(CommandErrorDto::backend)?
    .map_err(save_error)?;
  }
  persist(temp, directory, name).map_err(save_error)
}

fn persist(mut file: NamedTempFile, directory: &Path, name: &str) -> io::Result<PathBuf> {
  let name = download_name(name);
  let stem = Path::new(&name)
    .file_stem()
    .and_then(|s| s.to_str())
    .filter(|s| name.len() - s.len() <= 64)
    .unwrap_or(&name);
  let extension = &name[stem.len()..];
  for index in 0..=9999 {
    let suffix = if index == 0 {
      String::new()
    } else {
      format!(" ({index})")
    };
    // Leave room for the copy number on filesystems with 255-byte names.
    let end = stem.floor_char_boundary(255 - suffix.len() - extension.len());
    let path = directory.join(format!("{}{suffix}{extension}", &stem[..end]));
    // Check and claim in one operation, including when the source itself is
    // already in Downloads or another window is saving the same filename.
    match file.persist_noclobber(&path) {
      Ok(_) => return Ok(path),
      Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => file = error.file,
      Err(error) => return Err(error.error),
    }
  }
  Err(io::Error::new(
    io::ErrorKind::AlreadyExists,
    "Too many downloads with this filename.",
  ))
}

#[cfg(test)]
mod tests;
