//! A saved route is only a discovery hint. Only a committed private lease
//! authorizes the next broker to hold a particular local SSH master open.

use std::os::unix::fs::FileTypeExt as _;
use std::sync::{Arc, Mutex};

use tokio::task::JoinSet;

use super::*;
use crate::State;
use crate::master_ownership::PrivateMasterLease;

const MAX_CONCURRENT_PROBES: usize = 16;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LeaseRecord {
  version: u8,
  control_name: String,
  identity: SocketIdentity,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SocketIdentity {
  device: u64,
  inode: u64,
  ctime: i64,
  ctime_nsec: i64,
}

impl SocketIdentity {
  fn read(path: &Path) -> io::Result<Self> {
    if !check_directory(path.parent().ok_or_else(invalid_record)?)? {
      return Err(io::ErrorKind::NotFound.into());
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() || metadata.uid() != rustix::process::getuid().as_raw() {
      return Err(invalid_record());
    }
    Ok(Self {
      device: metadata.dev(),
      inode: metadata.ino(),
      ctime: metadata.ctime(),
      ctime_nsec: metadata.ctime_nsec(),
    })
  }
}

impl LeaseRecord {
  async fn verify(&self, endpoint: &MasterEndpoint) -> io::Result<Option<PrivateMasterLease>> {
    // A different socket can be published at the same path during the mux exchange.
    if SocketIdentity::read(&endpoint.control_path)? != self.identity {
      return Ok(None);
    }
    let lease = PrivateMasterLease::reclaim(endpoint).await?;
    Ok(
      (SocketIdentity::read(&endpoint.control_path)? == self.identity && lease.matches(endpoint))
        .then_some(lease),
    )
  }
}

impl Registry {
  pub(super) fn lease_path(&self, key: &str) -> Option<PathBuf> {
    Some(
      self
        .directory
        .as_ref()?
        .join(format!("{}-{key}.lease", self.namespace)),
    )
  }

  pub(crate) fn save_lease(
    &self,
    key: &str,
    socket: &Path,
    lease: &PrivateMasterLease,
  ) -> io::Result<()> {
    let Some(path) = self.lease_path(key) else {
      return Ok(());
    };
    let endpoint = MasterEndpoint::private(self.master_path(key, socket));
    let identity = SocketIdentity::read(&endpoint.control_path)?;
    if !lease.matches(&endpoint) {
      return Err(invalid_record());
    }
    Self::write_record(
      &path,
      &LeaseRecord {
        version: 1,
        control_name: crate::control_name_for_key(key, socket),
        identity,
      },
    )
  }

  pub(crate) fn forget_lease(&self, key: &str) -> Result<(), RequestError> {
    if let Some(path) = self.lease_path(key) {
      Self::remove_path(&path).map_err(|error| registry_error(&error))?;
    }
    Ok(())
  }

  fn lease_keys(&self) -> io::Result<Vec<String>> {
    let Some(directory) = &self.directory else {
      return Ok(Vec::new());
    };
    if !check_directory(directory)? {
      return Ok(Vec::new());
    }
    let prefix = format!("{}-", self.namespace);
    Ok(
      fs::read_dir(directory)?
        .filter_map(|entry| {
          let entry = entry.ok()?;
          let name = entry.file_name();
          let key = name
            .to_str()?
            .strip_prefix(&prefix)?
            .strip_suffix(".lease")?;
          (key.len() == 64
            && entry.file_type().ok()?.is_file()
            && key
              .bytes()
              .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
          .then(|| key.to_owned())
        })
        .collect(),
    )
  }

  async fn reclaim(&self, key: &str, socket: &Path) -> io::Result<Option<PrivateMasterLease>> {
    let Some(path) = self.lease_path(key) else {
      return Ok(None);
    };
    let Some(record) = Self::read_record::<LeaseRecord>(&path)? else {
      return Ok(None);
    };
    if record.version != 1 || record.control_name != crate::control_name_for_key(key, socket) {
      return Err(invalid_record());
    }
    // A record cannot direct a probe to a path outside this daemon's private
    // socket directory. Only discard evidence of a definitively lost master.
    let endpoint = MasterEndpoint::private(self.master_path(key, socket));
    let lease = match record.verify(&endpoint).await {
      Err(error)
        if matches!(
          error.kind(),
          io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        ) =>
      {
        None
      }
      result => result?,
    };
    if lease.is_none() {
      Self::remove_path(&path)?;
    }
    Ok(lease)
  }
}

impl State {
  /// Keep the number of tasks and open probes bounded. The broker cancels
  /// these workers with its request tasks before releasing the daemon socket.
  pub(crate) fn reclaim_private_masters(self: &Arc<Self>, connections: &mut JoinSet<()>) {
    let Ok(keys) = self.endpoint_registry.lease_keys() else {
      return;
    };
    let workers = keys.len().min(MAX_CONCURRENT_PROBES);
    let pending = Arc::new(Mutex::new(keys));
    for _ in 0..workers {
      let state = Arc::clone(self);
      let pending = Arc::clone(&pending);
      connections.spawn(async move {
        loop {
          let Some(key) = pending.lock().unwrap().pop() else {
            break;
          };
          state.reclaim_private_master(key).await;
        }
      });
    }
  }

  async fn reclaim_private_master(&self, key: String) {
    let Some(socket) = &self.socket_path else {
      return;
    };
    let lifecycle = self.target_by_key(key.clone());
    // Read the record under the same lock as Connect and Disconnect. A
    // queued startup task cannot undo a newer decision about this target.
    let _guard = lifecycle.lock.lock().await;
    let mut attempt = lifecycle.attempt();
    if lifecycle.is_paused() || self.private_masters.lock().unwrap().contains_key(&key) {
      return;
    }
    if let Ok(Ok(Some(lease))) = attempt
      .run(self.endpoint_registry.reclaim(&key, socket))
      .await
      && !lifecycle.is_paused()
    {
      self.private_masters.lock().unwrap().insert(key, lease);
    }
  }
}
