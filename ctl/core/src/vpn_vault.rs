//! Per-file VPN encryption and mesh signing keys. Callers hold the corresponding writer or
//! identity lock while creating or forgetting a key. A key reference can be
//! moved with the encrypted document, without changing the keyring account.

use std::fs::{self, Metadata};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

use crate::private_fs;

const SERVICE: &str = "dev.tokn-ai.ctl.vpn";
const KEY_BYTES: usize = 32;

pub type Key = Zeroizing<[u8; KEY_BYTES]>;

fn unavailable() -> io::Error {
  io::Error::other(
    "Cannot access the VPN key. Unlock the system credential store and check the private VPN files.",
  )
}

fn reference(path: &Path) -> PathBuf {
  let mut name = path.as_os_str().to_owned();
  name.push(".key");
  PathBuf::from(name)
}

fn require_private(metadata: &Metadata) -> io::Result<()> {
  #[cfg(unix)]
  {
    use std::os::unix::fs::MetadataExt;
    if metadata.nlink() != 1 {
      return Err(unavailable());
    }
  }
  if !private_fs::is_private_file(metadata) || metadata.len() > 128 {
    return Err(unavailable());
  }
  Ok(())
}

fn read_reference(path: &Path) -> io::Result<Option<Zeroizing<String>>> {
  match fs::symlink_metadata(path) {
    Ok(metadata) => require_private(&metadata)?,
    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
    Err(_) => return Err(unavailable()),
  }
  let file = private_fs::options()
    .read(true)
    .open(path)
    .map_err(|_| unavailable())?;
  require_private(&file.metadata().map_err(|_| unavailable())?)?;
  let mut value = Zeroizing::new(String::new());
  file
    .take(129)
    .read_to_string(&mut value)
    .map_err(|_| unavailable())?;
  Ok(Some(value))
}

fn entry(service: &str, id: &str) -> io::Result<keyring::Entry> {
  if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
    return Err(unavailable());
  }
  keyring::Entry::new(service, id).map_err(|_| unavailable())
}

fn decode(secret: &str) -> io::Result<Key> {
  let mut key = Key::default();
  if STANDARD
    .decode_slice(secret, &mut *key)
    .map_err(|_| unavailable())?
    != KEY_BYTES
  {
    return Err(unavailable());
  }
  Ok(key)
}

fn resolve(service: &str, value: &str) -> io::Result<Key> {
  // Integration tests run the CLI as a separate process. Only test builds
  // understand their pre-provisioned keys. Production never accepts this prefix.
  #[cfg(feature = "test-fixtures")]
  if let Some(secret) = value.strip_prefix("fixture:") {
    return decode(secret);
  }
  #[cfg(target_os = "linux")]
  if let Some(secret) = value.strip_prefix("private:") {
    return decode(secret);
  }
  let id = value.strip_prefix("keyring:").ok_or_else(unavailable)?;
  let secret = Zeroizing::new(
    entry(service, id)?
      .get_password()
      .map_err(|_| unavailable())?,
  );
  decode(&secret)
}

#[cfg(target_os = "linux")]
fn headless() -> bool {
  let present = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
  // WSLg exports display variables even in a command-line-only distro.
  (!present("DISPLAY") && !present("WAYLAND_DISPLAY"))
    || (present("WSL_DISTRO_NAME") && !present("XDG_CURRENT_DESKTOP"))
}

/// Return a distinct key for this document or identity. Only pass `create`
/// for a new or legacy plaintext document. A missing or locked native key never
/// authorizes a replacement key or a fallback to private-file storage.
///
/// # Errors
/// Returns a fixed diagnostic if the file or credential store is inaccessible.
pub fn key(path: &Path, create: bool) -> io::Result<Key> {
  scoped_key(SERVICE, path, create)
}

/// Fetch a device-local mesh signing seed. Keep these entries separate from
/// VPN secrets even if a reference is moved between profiles.
///
/// # Errors
/// Returns a fixed diagnostic if the file or credential store is inaccessible.
pub fn mesh_key(path: &Path, create: bool) -> io::Result<Key> {
  scoped_key("dev.tokn-ai.ctl.mesh", path, create).map_err(|_| {
    io::Error::other(
      "Cannot access the mesh signing key. Check the profile and unlock the credential store.",
    )
  })
}

fn scoped_key(service: &str, path: &Path, create: bool) -> io::Result<Key> {
  let path = reference(path);
  if let Some(value) = read_reference(&path)? {
    return resolve(service, &value);
  }
  if !create {
    return Err(unavailable());
  }
  let mut key = Key::default();
  getrandom::fill(&mut *key).map_err(|_| unavailable())?;
  let secret = Zeroizing::new(STANDARD.encode(key.as_slice()));
  #[cfg(target_os = "linux")]
  if headless() {
    save_reference(
      &path,
      &Zeroizing::new(format!("private:{}", secret.as_str())),
    )?;
    return Ok(key);
  }
  let id = uuid::Uuid::new_v4().simple().to_string();
  let vault = entry(service, &id)?;
  vault.set_password(&secret).map_err(|_| unavailable())?;
  let value = format!("keyring:{id}");
  // Check that the native store can return the value before migrating data.
  if !resolve(service, &value).is_ok_and(|stored| stored == key)
    || save_reference(&path, &value).is_err()
  {
    let _ = vault.delete_credential();
    return Err(unavailable());
  }
  Ok(key)
}

/// Pre-provision one disposable, private key for a new, isolated test fixture.
/// Never accesses the developer's credential store.
///
/// # Errors
/// Returns an error for a missing parent or an existing key.
#[cfg(feature = "test-fixtures")]
pub fn fixture_key(path: &Path) -> io::Result<()> {
  let mut key = Key::default();
  getrandom::fill(&mut *key).map_err(|_| unavailable())?;
  let secret = Zeroizing::new(STANDARD.encode(key.as_slice()));
  save_reference(
    &reference(path),
    &Zeroizing::new(format!("fixture:{}", secret.as_str())),
  )
}

fn save_reference(path: &Path, value: &str) -> io::Result<()> {
  let mut file = private_fs::options()
    .create_new(true)
    .write(true)
    .open(path)
    .map_err(|_| unavailable())?;
  let result = (|| {
    require_private(&file.metadata()?)?;
    file.write_all(value.as_bytes())?;
    file.sync_all()?;
    let parent = path
      .parent()
      .filter(|p| !p.as_os_str().is_empty())
      .unwrap_or(Path::new("."));
    private_fs::sync_directory(parent)
  })();
  drop(file);
  if result.is_err() {
    let _ = fs::remove_file(path);
    return Err(unavailable());
  }
  Ok(())
}

/// Forget the key for a stopped identity, including its native vault entry.
///
/// # Errors
/// Refuses unsafe files and reports unsuccessful key removal.
pub fn forget(path: &Path) -> io::Result<()> {
  let path = reference(path);
  let Some(value) = read_reference(&path)? else {
    return Ok(());
  };
  if let Some(id) = value.strip_prefix("keyring:") {
    match entry(SERVICE, id)?.delete_credential() {
      Ok(()) | Err(keyring::Error::NoEntry) => {}
      Err(_) => return Err(unavailable()),
    }
  } else {
    resolve(SERVICE, &value)?;
  }
  fs::remove_file(path).map_err(|_| unavailable())
}
