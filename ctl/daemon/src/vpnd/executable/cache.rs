//! Publish a worker from the installed daemon under a content-addressed
//! private path. Different running ctld versions never update each other's
//! binaries. Verify cached bytes before every launch that will receive secrets.

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use ctl_core::private_fs;
use sha2::{Digest as _, Sha256};

use super::super::private_directory;

fn matches(path: &Path, image: &[u8]) -> io::Result<bool> {
  let metadata = match fs::symlink_metadata(path) {
    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
    result => result?,
  };
  if !private_fs::is_private_file(&metadata) || !private_fs::is_executable(&metadata) {
    return Err(io::Error::other("Unsafe cached VPN worker"));
  }
  if metadata.len() != image.len() as u64 {
    return Ok(false);
  }
  let mut file = private_fs::options().read(true).open(path)?;
  let mut buffer = vec![0; 64 * 1024];
  for expected in image.chunks(buffer.len()) {
    let actual = &mut buffer[..expected.len()];
    file.read_exact(actual)?;
    if actual != expected {
      return Ok(false);
    }
  }
  Ok(true)
}

pub(super) fn worker(root: &Path, name: &str, image: &[u8]) -> io::Result<PathBuf> {
  let cache = private_directory(root, "vpnd")?;
  let directory = private_directory(&cache, &hex::encode(Sha256::digest(image)))?;
  let path = directory.join(name);
  if matches(&path, image)? {
    return Ok(path);
  }
  let staging = directory.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
  let mut out = private_fs::options()
    .write(true)
    .create_new(true)
    .open(&staging)?;
  let result = (|| {
    out.write_all(image)?;
    private_fs::set_executable(&out)?;
    out.sync_all()?;
    drop(out);
    fs::rename(&staging, &path)?;
    private_fs::sync_directory(&directory)
  })();
  if let Err(error) = result {
    let _ = fs::remove_file(&staging);
    // On Windows another owner may have already published and launched it.
    if !matches(&path, image)? {
      return Err(error);
    }
  }
  Ok(path)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn workers_are_versioned_and_changed_bytes_are_never_trusted() {
    let root = std::env::temp_dir().join(format!("vpnd-cache-{}", uuid::Uuid::new_v4()));
    let first = worker(&root, "vpnd", b"fixture-A").unwrap();
    let second = worker(&root, "vpnd", b"fixture-B").unwrap();
    assert_ne!(first, second);
    fs::write(&first, b"tampering").unwrap();
    assert_eq!(worker(&root, "vpnd", b"fixture-A").unwrap(), first);
    assert_eq!(fs::read(&first).unwrap(), b"fixture-A");
    assert_eq!(fs::read(&second).unwrap(), b"fixture-B");
    #[cfg(unix)]
    {
      fs::remove_file(&first).unwrap();
      std::os::unix::fs::symlink(&second, &first).unwrap();
      assert!(worker(&root, "vpnd", b"fixture-A").is_err());
    }
    fs::remove_dir_all(root).unwrap();
  }
}
