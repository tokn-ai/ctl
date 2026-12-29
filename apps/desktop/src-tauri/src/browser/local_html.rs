//! Local HTML stays outside the webview. Resolve the link as a file and hand
//! the browser its canonical URL so relative scripts and styles keep working.

use std::path::Path;

use ctl_proto::files::{EntryType, MAX_PATH_BYTES, Request, Response};
use tauri::Url;

use super::browser_error;
use crate::dto::ConnectionTargetDto;
use crate::error::{CommandErrorDto, CommandResult};

#[tauri::command]
pub async fn open_local_html(
  target: ConnectionTargetDto,
  path: String,
  cwd: Option<String>,
) -> CommandResult<()> {
  open_with(&target, path, cwd, launch).await
}

async fn open_with(
  target: &ConnectionTargetDto,
  path: String,
  cwd: Option<String>,
  launcher: impl FnOnce(&Url) -> CommandResult<()> + Send + 'static,
) -> CommandResult<()> {
  if !matches!(target, ConnectionTargetDto::Local)
    || !html_path(&path)
    || cwd.as_deref().is_some_and(|dir| !local_path(dir))
  {
    return Err(invalid_html());
  }

  let Response::Metadata {
    entry: Some(entry), ..
  } = ctl_files::execute(Request::Metadata { path, cwd })
    .await
    .map_err(|error| match error.kind() {
      std::io::ErrorKind::InvalidInput => invalid_html(),
      _ => CommandErrorDto::backend(error),
    })?
  else {
    return Err(invalid_html());
  };
  // A symlink named index.html must not turn this into an arbitrary file opener.
  if entry.entry_type != EntryType::File || !html_path(&entry.path) {
    return Err(invalid_html());
  }
  let url = Url::from_file_path(entry.path).map_err(|()| invalid_html())?;
  if url.has_host() {
    return Err(invalid_html());
  }
  tokio::task::spawn_blocking(move || launcher(&url))
    .await
    .map_err(|_| browser_error())?
}

fn html_path(value: &str) -> bool {
  local_path(value)
    && Path::new(value)
      .extension()
      .and_then(|ext| ext.to_str())
      .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

fn local_path(value: &str) -> bool {
  if value.len() > MAX_PATH_BYTES || value.chars().any(char::is_control) {
    return false;
  }
  // The file resolver expands ~/ by joining the remainder to the home path.
  if (value.starts_with("~/") || cfg!(windows) && value.starts_with(r"~\"))
    && value[2..].starts_with(['/', '\\'])
  {
    return false;
  }
  #[cfg(unix)]
  {
    !value.starts_with("//")
      && !value.starts_with(r"\\")
      && !value.split('/').next().unwrap_or_default().contains(':')
  }
  #[cfg(windows)]
  {
    use std::path::{Component, Prefix};

    // Reject network shares, device namespaces and alternate data streams.
    // Windows canonicalization returns verbatim disk paths for ordinary files.
    let path = Path::new(value);
    if let Some(Component::Prefix(prefix)) = path.components().next() {
      if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) || !path.is_absolute()
      {
        return false;
      }
    } else if path.has_root() {
      return false;
    }
    !path.components().any(
      |part| matches!(part, Component::Normal(name) if name.as_encoded_bytes().contains(&b':')),
    )
  }
}

// Resolve the default web browser explicitly. A generic file opener could
// execute another application associated with the file or its content type.
#[cfg(any(target_os = "macos", windows))]
fn launch(url: &Url) -> CommandResult<()> {
  webbrowser::open(url.as_str()).map_err(|_| browser_error())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch(url: &Url) -> CommandResult<()> {
  use gio::prelude::AppInfoExt;

  gio::AppInfo::default_for_uri_scheme("https")
    .ok_or_else(browser_error)?
    .launch_uris(&[url.as_str()], None::<&gio::AppLaunchContext>)
    .map_err(|_| browser_error())
}

fn invalid_html() -> CommandErrorDto {
  CommandErrorDto::new(
    "invalid_local_html",
    "Only existing local .html or .htm files can be opened in your browser.",
  )
}

#[cfg(test)]
mod tests {
  use std::fs;

  use super::*;

  #[tokio::test]
  async fn resolves_relative_paths_and_escapes_the_filename_once() {
    let dir = tempfile::tempdir().unwrap();
    let name = "page #%20 雪.HtMl";
    let file = dir.path().join(name);
    fs::write(&file, "<script src='app.js'></script>").unwrap();
    let expected = Url::from_file_path(file.canonicalize().unwrap()).unwrap();
    open_with(
      &ConnectionTargetDto::Local,
      format!("./{name}"),
      Some(dir.path().to_str().unwrap().to_owned()),
      move |url| {
        assert_eq!(url, &expected);
        assert!(url.as_str().ends_with("/page%20%23%2520%20%E9%9B%AA.HtMl"));
        assert_eq!(url.scheme(), "file");
        assert!(url.host().is_none());
        assert!(url.fragment().is_none());
        Ok(())
      },
    )
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn absolute_htm_files_propagate_browser_failures() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.HTM");
    fs::write(&file, "").unwrap();
    let error = open_with(
      &ConnectionTargetDto::Local,
      file.to_str().unwrap().to_owned(),
      None,
      |_| Err(browser_error()),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "browser_open_failed");
  }

  async fn assert_rejected(target: &ConnectionTargetDto, path: &str, cwd: Option<&str>) {
    let error = open_with(target, path.into(), cwd.map(str::to_owned), |_| {
      panic!("invalid HTML link must not reach the launcher")
    })
    .await
    .unwrap_err();
    assert_eq!(error.code, "invalid_local_html", "{path:?}");
  }

  #[tokio::test]
  async fn rejects_non_html_non_files_and_remote_targets() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str();
    let local = ConnectionTargetDto::Local;
    fs::create_dir(dir.path().join("directory.html")).unwrap();
    fs::write(dir.path().join("index.html"), "").unwrap();
    fs::write(dir.path().join("index.html.txt"), "").unwrap();
    assert_rejected(&ConnectionTargetDto::ssh("fixture"), "index.html", cwd).await;
    assert_rejected(&local, "index.html", None).await;
    assert_rejected(&local, "index.html", Some("//server/share")).await;
    for name in ["missing.html", "directory.html", "index.html.txt"] {
      assert_rejected(&local, name, cwd).await;
    }
  }

  #[test]
  fn rejects_schemes_network_paths_and_control_characters_before_resolution() {
    for path in [
      "file:///index.html",
      "https://example.com/index.html",
      "javascript:page.html",
      "//server/share/page.html",
      "~///server/share/page.html",
      r"\\server\share\page.html",
      "line\nbreak.html",
    ] {
      assert!(!html_path(path), "{path:?}");
    }
  }

  #[cfg(windows)]
  #[test]
  fn only_accepts_local_windows_disk_paths() {
    assert!(html_path(r"C:\reports\page.html"));
    assert!(html_path(r"\\?\C:\reports\page.html"));
    for path in [
      r"\\?\UNC\server\share\page.html",
      r"\\.\device\page.html",
      r"C:page.html",
      r"C:\file.txt:stream.html",
      r"~\\\server\share\page.html",
    ] {
      assert!(!html_path(path), "{path:?}");
    }
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn symlinks_must_resolve_to_html() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str();
    let local = ConnectionTargetDto::Local;
    fs::write(dir.path().join("script.js"), "").unwrap();
    symlink("script.js", dir.path().join("alias.html")).unwrap();
    assert_rejected(&local, "alias.html", cwd).await;

    let file = dir.path().join("index.htm");
    fs::write(&file, "").unwrap();
    symlink("index.htm", dir.path().join("report.html")).unwrap();
    open_with(
      &local,
      "report.html".into(),
      cwd.map(str::to_owned),
      move |url| {
        assert_eq!(url.to_file_path().unwrap(), file.canonicalize().unwrap());
        Ok(())
      },
    )
    .await
    .unwrap();
  }
}
