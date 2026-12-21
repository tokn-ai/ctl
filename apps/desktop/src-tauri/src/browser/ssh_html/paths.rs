//! Interpret paths according to the remote host, independent of the desktop OS.

use ctl_proto::files::MAX_PATH_BYTES;
use percent_encoding::percent_decode_str;

pub(super) struct PagePath {
  path: String,
  filename_start: usize,
  separator: char,
  allow_assets: bool,
}

impl PagePath {
  pub(super) fn new(path: &str) -> Option<Self> {
    if path.len() > MAX_PATH_BYTES {
      return None;
    }
    let (separator, tail) = if let Some(tail) = path.strip_prefix('/') {
      ('/', tail)
    } else {
      // Windows canonicalization can return a verbatim disk path. Exclude
      // network shares, drive-relative paths and other device namespaces.
      let disk = path.strip_prefix(r"\\?\").unwrap_or(path);
      let [drive, b':', slash @ (b'\\' | b'/'), ..] = disk.as_bytes() else {
        return None;
      };
      if !drive.is_ascii_alphabetic() || (disk != path && *slash != b'\\') {
        return None;
      }
      (char::from(*slash), &disk[3..])
    };
    if !tail.split(separator).all(valid_component) {
      return None;
    }
    let mut parts = tail.rsplit(separator);
    let filename = parts.next()?;
    let (_, extension) = filename.rsplit_once('.')?;
    if filename.starts_with('.')
      || !(extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm"))
    {
      return None;
    }
    // A root-level page must not grant access to an entire remote disk.
    let allow_assets = tail.contains(separator) && !parts.any(|part| part.starts_with('.'));
    Some(Self {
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
      if part.starts_with('.') || part.contains('%') || !valid_component(&part) {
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

fn valid_component(name: &str) -> bool {
  if name.is_empty()
    || name.ends_with(['.', ' '])
    || name
      .chars()
      .any(|ch| ch.is_control() || "/\\:<>\"|?*".contains(ch))
  {
    return false;
  }
  // Windows also treats these names with an extension as devices.
  let stem = name
    .split('.')
    .next()
    .unwrap_or_default()
    .trim_end_matches(' ')
    .to_ascii_uppercase();
  !matches!(
    stem.as_str(),
    "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
  ) && !matches!(
    stem
      .strip_prefix("COM")
      .or_else(|| stem.strip_prefix("LPT")),
    Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
  )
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
  fn rejects_noncanonical_or_non_html_pages() {
    for path in [
      "file:///site/index.html",
      "index.html",
      "../index.html",
      "//host/index.html",
      "/site//index.html",
      "/site/./index.html",
      "/site/../index.html",
      "/site/\nindex.html",
      "/site/index.html.js",
      "/site/.private.html",
      r"\\host\site\index.html",
      r"\\?\UNC\host\site\index.html",
      r"\\.\C:\site\index.html",
      r"C:index.html",
      r"C:\site\NUL.html",
      r"C:\site\file:other.html",
      r"C:\site/index.html",
    ] {
      assert!(PagePath::new(path).is_none(), "{path:?}");
    }
    assert!(PagePath::new(&format!("/{}.html", "x".repeat(MAX_PATH_BYTES))).is_none());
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
