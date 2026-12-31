//! A distinct encrypted tsnet identity per connection on this VPN host.
//! The owner holds the exclusive lock until vpnd has exited. The same lock
//! protects forget operations against other locally running brokers.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ctl_core::{private_fs, vpn_vault};
use ctl_ipc::vpnd::Identity;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

mod peers;
pub(super) use peers::{PeerSource, write_peers};

struct Storage {
  lock: File,
  state: PathBuf,
  exists: bool,
}

fn storage(root: &Path, id: &str) -> io::Result<Storage> {
  if id.is_empty() || id.len() > 128 || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
    return Err(io::Error::other("Invalid Tailscale connection ID"));
  }
  let directory = crate::vpnd::private_directory(root, "tailscale")?;
  // Never interpret connection IDs as file names or shell arguments.
  let base = directory.join(hex::encode(Sha256::digest(id)));
  let lock = private_fs::options()
    .create(true)
    .read(true)
    .write(true)
    .open(base.with_extension("lock"))?;
  if !private_fs::is_private_file(&lock.metadata()?) {
    return Err(io::Error::other("Unsafe Tailscale identity lock"));
  }
  lock
    .try_lock()
    .map_err(|_| io::Error::other("Another ctld is using this Tailscale identity"))?;
  let state = base.with_extension("state");
  let exists = match fs::symlink_metadata(&state) {
    Ok(meta) if private_fs::is_private_file(&meta) => true,
    Ok(_) => return Err(io::Error::other("Unsafe Tailscale identity file")),
    Err(error) if error.kind() == io::ErrorKind::NotFound => false,
    Err(error) => return Err(error),
  };
  Ok(Storage {
    lock,
    state,
    exists,
  })
}

impl Storage {
  fn unlock(self) -> io::Result<(Identity, File)> {
    let key = vpn_vault::key(&self.state, !self.exists)?;
    let identity = Identity {
      state_file: self.state,
      state_key: Zeroizing::new(STANDARD.encode(key.as_slice())),
    };
    Ok((identity, self.lock))
  }

  fn forget(self) -> io::Result<()> {
    if self.exists {
      fs::remove_file(&self.state)?;
    }
    vpn_vault::forget(&self.state)
  }
}

pub(super) fn default_hostname(id: &str) -> String {
  let mut hash = Sha256::new();
  if let Some(root) = ctl_core::paths::data_override().or_else(dirs::home_dir) {
    hash.update(root.as_os_str().as_encoded_bytes());
  }
  hash.update([0]);
  hash.update(id);
  format!("ctmux-{}", &hex::encode(hash.finalize())[..12])
}

pub(super) async fn unlock(id: String) -> io::Result<(Identity, File)> {
  tokio::task::spawn_blocking(move || storage(&ctl_core::paths::directory()?, &id)?.unlock())
    .await
    .map_err(|_| io::Error::other("Could not open Tailscale identity"))?
}

pub(super) async fn forget_identity(id: &str) -> io::Result<()> {
  let id = id.to_owned();
  tokio::task::spawn_blocking(move || storage(&ctl_core::paths::directory()?, &id)?.forget())
    .await
    .map_err(|_| io::Error::other("Could not forget Tailscale identity"))?
}

#[cfg(test)]
mod tests;
