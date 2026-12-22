//! Interpret paths according to the remote host, independent of the desktop OS.

use ctl_proto::files::MAX_PATH_BYTES;
use percent_encoding::percent_decode_str;

use crate::error::{CommandErrorDto, CommandResult};

fn invalid_path(message: impl Into<String>) -> CommandErrorDto {
  CommandErrorDto::new("invalid_ssh_html", message)
}

#[derive(Debug)]
pub(super) struct PagePath {
  path: String,
  filename_start: usize,
  separator: char,
  allow_assets: bool,
}

impl PagePath {
  pub(super) fn new(path: &str) -> CommandResult<Self> {
    if path.len() > MAX_PATH_BYTES {
      return Err(invalid_path(format!(
        "The SSH HTML path exceeds the {MAX_PATH_BYTES}-byte limit."
      )));
    }
    let (separator, tail) =
      if let Some(tail) = path.strip_prefix('/').filter(|s| !s.starts_with('/')) {
        ('/', tail)
      } else {
        // Windows canonicalization can return a verbatim disk path. Exclude
        // network shares, drive-relative paths and other device namespaces.
        let invalid_style =
          || invalid_path("The SSH HTML file needs an absolute POSIX or Windows drive path.");
        let disk = path.strip_prefix(r"\\?\").unwrap_or(path);
        let [drive, b':', slash @ (b'\\' | b'/'), ..] = disk.as_bytes() else {
          return Err(invalid_style());
        };
        if !drive.is_ascii_alphabetic() || (disk != path && *slash != b'\\') {
          return Err(invalid_style());
        }
        (char::from(*slash), &disk[3..])
      };
    tail
      .split(separator)
      .try_for_each(validate_component)
      .map_err(invalid_path)?;
    let (directory, filename) = tail.rsplit_once(separator).unwrap_or(("", tail));
    if filename.starts_with('.') {
      return Err(invalid_path(
        "Browser previews cannot open hidden SSH HTML files.",
      ));
    }
    if !filename.rsplit_once('.').is_some_and(|(_, extension)| {
      extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
    }) {
      return Err(invalid_path("The SSH filename must end in .html or .htm."));
    }
    // A root-level page must not grant access to an entire remote disk.
    let allow_assets =
      !directory.is_empty() && !directory.split(separator).any(|part| part.starts_with('.'));
    Ok(Self {
      path: path.to_owned(),
      filename_start: path.len() - filename.len(),
      separator,
      allow_assets,
    })
  }

  pub(super) fn filename(&self) -> &str {
    &self.path[self.filename_start..]
  }

  pub(super) fn path(&self) -> &str {
    &self.path
  }

  /// The caller must also check the remote canonical path against the result
  /// before returning bytes, since a directory can contain symlinks.
  pub(super) fn asset(&self, encoded_relative: &str) -> Option<(String, &'static str)> {
    if !self.allow_assets
      || encoded_relative.len() > 3 * MAX_PATH_BYTES
      || encoded_relative.contains(['?', '#'])
    {
      return None;
    }
    let mut path = self.path[..self.filename_start].to_owned();
    for (index, encoded) in encoded_relative.split('/').enumerate() {
      let part = percent_decode_str(encoded).decode_utf8().ok()?;
      // A leftover '%' could be malformed or introduce a second encoding.
      if part.starts_with('.') || part.contains('%') || validate_component(&part).is_err() {
        return None;
      }
      if index > 0 {
        path.push(self.separator);
      }
      path.push_str(&part);
      if path.len() > MAX_PATH_BYTES {
        return None;
      }
    }
    let mime = asset_mime(path.rsplit_once('.')?.1)?;
    Some((path, mime))
  }
}

fn validate_component(name: &str) -> Result<(), &'static str> {
  if name.is_empty() {
    return Err("The SSH HTML path contains an empty file or directory name.");
  }
  if matches!(name, "." | "..") {
    return Err("The SSH HTML path contains a '.' or '..' directory.");
  }
  if name.ends_with(['.', ' ']) {
    return Err("A name in the SSH HTML path ends with a period or space.");
  }
  if name.chars().any(char::is_control) {
    return Err("The SSH HTML path contains a control character.");
  }
  if name.contains(['/', '\\']) {
    return Err("The SSH HTML path contains mixed separators.");
  }
  if name.contains([':', '<', '>', '"', '|', '?', '*']) {
    return Err("The SSH HTML path contains a reserved character.");
  }
  // Windows also treats these names with an extension as devices.
  let stem = name
    .split('.')
    .next()
    .unwrap_or_default()
    .trim_end_matches(' ')
    .to_ascii_uppercase();
  if matches!(
    stem.as_str(),
    "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
  ) || matches!(
    stem
      .strip_prefix("COM")
      .or_else(|| stem.strip_prefix("LPT")),
    Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
  ) {
    return Err("The SSH HTML path contains a reserved device name.");
  }
  Ok(())
}

fn asset_mime(extension: &str) -> Option<&'static str> {
  Some(match extension.to_ascii_lowercase().as_str() {
    "js" | "mjs" => "text/javascript",
    "css" => "text/css",
    "png" => "image/png",
    "jpg" | "jpeg" => "image/jpeg",
    "gif" => "image/gif",
    "webp" => "image/webp",
    "avif" => "image/avif",
    "ico" => "image/x-icon",
    "svg" => "image/svg+xml",
    "woff" => "font/woff",
    "woff2" => "font/woff2",
    "ttf" => "font/ttf",
    "otf" => "font/otf",
    "mp3" => "audio/mpeg",
    "wav" => "audio/wav",
    "ogg" => "audio/ogg",
    "mp4" => "video/mp4",
    "webm" => "video/webm",
    _ => return None,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn resolves_only_static_assets_using_the_remote_separator() {
    for (folder, separator) in [
      ("/site/", '/'),
      (r"C:\site\", '\\'),
      ("C:/site/", '/'),
      (r"\\?\C:\site\", '\\'),
    ] {
      let path = format!("{folder}page #1.HtM");
      let page = PagePath::new(&path).unwrap();
      assert_eq!(page.path(), path);
      assert_eq!(page.filename(), "page #1.HtM");
      assert_eq!(
        page.asset("assets/%E9%9B%AA%20test.MJS"),
        Some((
          format!("{folder}assets{separator}雪 test.MJS"),
          "text/javascript"
        ))
      );
      assert_eq!(
        page.asset("main.css"),
        Some((format!("{folder}main.css"), "text/css"))
      );
    }
  }

  #[test]
  fn explains_why_a_page_path_was_rejected() {
    for (path, reason) in [
      ("file:///site/index.html", "absolute"),
      ("index.html", "absolute"),
      ("../index.html", "absolute"),
      ("//host/index.html", "absolute"),
      ("/site//index.html", "empty"),
      ("/site/./index.html", "'.' or '..'"),
      ("/site/../index.html", "'.' or '..'"),
      ("/site/name /index.html", "period or space"),
      ("/site/\nindex.html", "control character"),
      ("/site/index.html.js", ".html or .htm"),
      ("/site/index", ".html or .htm"),
      ("/site/.private.html", "hidden"),
      (r"\\host\site\index.html", "absolute"),
      (r"\\?\UNC\host\site\index.html", "absolute"),
      (r"\\.\C:\site\index.html", "absolute"),
      (r"C:index.html", "absolute"),
      (r"C:\site\NUL.html", "reserved device"),
      (r"C:\site\file:other.html", "reserved character"),
      (r"C:\site/index.html", "mixed separators"),
    ] {
      let error = PagePath::new(path).unwrap_err();
      assert_eq!(error.code, "invalid_ssh_html");
      assert!(error.message.contains(reason), "{path:?}: {error:?}");
    }
    let error = PagePath::new(&format!("/{}.html", "x".repeat(MAX_PATH_BYTES))).unwrap_err();
    assert!(
      error
        .message
        .contains(&format!("{MAX_PATH_BYTES}-byte limit"))
    );
  }

  #[test]
  fn root_and_hidden_directories_allow_only_the_requested_page() {
    for path in [
      "/page.html",
      r"C:\page.html",
      r"\\?\C:\page.html",
      "/.private/www/page.html",
      "/site/.data/page.html",
    ] {
      assert!(
        PagePath::new(path).unwrap().asset("app.js").is_none(),
        "{path}"
      );
    }
  }

  #[test]
  fn rejects_ambiguous_paths_and_non_assets() {
    let page = PagePath::new("/site/index.html").unwrap();
    for asset in [
      "",
      "/app.js",
      "//host/app.js",
      "a//app.js",
      "./app.js",
      "../app.js",
      "a/../app.js",
      "a/%2e./app.js",
      "a%2Fapp.js",
      "a%5capp.js",
      "%252e%252e/app.js",
      "%252fapp.js",
      r"a\app.js",
      "C:/app.js",
      "file%3Astream.js",
      "https://host/app.js",
      "a%00.js",
      "a%0d.js",
      "a%ff.js",
      "a%xx.js",
      "a%.js",
      "a%20/app.js",
      "a./app.js",
      "a.js?b.js",
      "a.js#b.js",
      ".git/app.js",
      "assets/%2eprivate.js",
      "aux.js",
      "con%20.js",
      "COM1.js",
      "lpt².js",
      "conout$.css",
      "secret.json",
      "page.htm",
      "index.html",
      "source.rs",
      "key.pem",
    ] {
      assert!(page.asset(asset).is_none(), "{asset:?}");
    }
    assert!(
      page
        .asset(&format!("{}.css", "a".repeat(MAX_PATH_BYTES)))
        .is_none()
    );
  }
}
