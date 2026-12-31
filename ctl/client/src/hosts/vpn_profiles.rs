//! Private saved profiles shared by VPN commands and host VPN routes.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use crate::hosts::{ConnectionTargetDto, SavedVpnDocument, storage};
use ctl_core::vpn_vault::{self, Key};
use ctl_ipc::{VpnConnection, VpnSnapshot, VpnState};
use sha2::{Digest as _, Sha256};

mod protected;
use protected::Envelope;

// Allow room for the envelope and base64, preserving the plaintext limit.
const MAX_STORED_BYTES: u64 = 3 * 1024 * 1024;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Returns the configured VPN profiles path.
///
/// # Errors
/// Returns an error when there is no override and the home directory is unavailable.
pub fn path() -> Result<PathBuf, Error> {
  std::env::var_os("CTL_VPNS_PATH").map_or_else(
    || {
      ctl_core::paths::config_directory()
        .map(|directory| directory.join("vpns.json"))
        .map_err(|_| Error::HomeUnavailable)
    },
    |path| Ok(PathBuf::from(path)),
  )
}

/// Read the private VPN profiles, returning an empty list when absent.
///
/// # Errors
/// Returns an error for an unreadable, unsafe, oversized, or invalid file.
pub fn load(path: &Path) -> Result<SavedVpnDocument, Error> {
  let loaded = read(path)?;
  // Readers of an encrypted file stay lock-free. Re-read old documents under
  // the writer lock so migration never replaces a concurrent edit.
  if loaded.legacy() {
    return Ok(LockedProfiles::load(path)?.document);
  }
  Ok(loaded.document)
}

/// Read a snapshot for a pending interactive choice, without committing a
/// migration if the user cancels or the selected item disappears.
///
/// # Errors
/// Returns an error for an unreadable, unsafe, oversized, or invalid file.
pub fn preview(path: &Path) -> Result<SavedVpnDocument, Error> {
  read(path).map(|loaded| loaded.document)
}

/// Recheck a picker selection and migrate a legacy catalog only if the
/// stable ID still exists. Never resolve a deleted ID as a display name.
///
/// # Errors
/// Reports missing profiles or failures reading or protecting the catalog.
pub fn load_selected(path: &Path, id: &str) -> Result<VpnConnection, Error> {
  let current = LockedProfiles::open(path)?;
  let selected = current
    .find(id)
    .cloned()
    .ok_or_else(|| Error::NotFound(id.to_owned()))?;
  current.protect()?;
  Ok(selected)
}

fn read(path: &Path) -> Result<Loaded, Error> {
  match fs::symlink_metadata(parent(path)) {
    Ok(metadata) if !metadata.is_dir() || !safe_directory_permissions(&metadata) => {
      return Err(Error::UnsafeDirectory);
    }
    Ok(_) => {}
    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Loaded::default()),
    Err(_) => return Err(Error::Unreadable),
  }
  read_file(path)
}

/// Check the latest local runtime inventory before editing or deleting a profile.
///
/// # Errors
/// Returns an error when the runtime is active or cannot be verified as stopped.
pub fn require_stopped(connection: &VpnConnection, snapshot: &VpnSnapshot) -> Result<(), Error> {
  if !snapshot.supports_multiple
    || !snapshot
      .supported_providers
      .contains(&connection.provider())
    || !snapshot.discovery_warnings.is_empty()
  {
    return Err(Error::InventoryUnavailable);
  }
  let id = connection.connection_id.as_str();
  for status in &snapshot.connections {
    // Older owned containers only have a runtime ID. A shared container
    // belongs to a saved profile only when its explicit connection ID matches.
    if status.connection_id.as_deref() == Some(id)
      || (status.connection_id.is_none()
        && !status.shared_container
        && status.vpn_id.as_deref() == Some(id))
    {
      if status.status_unavailable {
        return Err(Error::InventoryUnavailable);
      }
      if status.running || status.state != VpnState::Stopped {
        return Err(Error::Active(id.to_owned()));
      }
    }
  }
  Ok(())
}

#[derive(Default)]
struct Loaded {
  document: SavedVpnDocument,
  revision: Option<String>,
  key: Option<Key>,
}

impl Loaded {
  fn legacy(&self) -> bool {
    self.revision.is_some() && self.key.is_none()
  }
}

fn read_file(path: &Path) -> Result<Loaded, Error> {
  match fs::symlink_metadata(path) {
    Ok(metadata) if !metadata.is_file() => return Err(Error::UnsafeFile),
    Ok(_) => {}
    Err(error) if error.kind() == io::ErrorKind::NotFound => {
      return Ok(Loaded::default());
    }
    Err(_) => return Err(Error::Unreadable),
  }
  let file = private_options()
    .read(true)
    .open(path)
    .map_err(|_| Error::Unreadable)?;
  let metadata = file.metadata().map_err(|_| Error::Unreadable)?;
  require_private_file(&metadata)?;
  let mut bytes = zeroize::Zeroizing::new(Vec::new());
  file
    .take(MAX_STORED_BYTES + 1)
    .read_to_end(&mut bytes)
    .map_err(|_| Error::Unreadable)?;
  if bytes.len() as u64 > MAX_STORED_BYTES {
    return Err(Error::TooLarge);
  }
  let revision = Some(revision(&bytes));
  let mut key = None;
  if let Ok(envelope) = serde_json::from_slice::<Envelope>(&bytes) {
    let stored = vpn_vault::key(path, false).map_err(|_| Error::Protection)?;
    bytes = envelope.open(&stored)?;
    key = Some(stored);
  }
  if bytes.len() as u64 > MAX_BYTES {
    return Err(Error::TooLarge);
  }
  // Expose a fixed error because JSON parser diagnostics can contain passwords.
  let document: SavedVpnDocument = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
  document.validate()?;
  Ok(Loaded {
    document,
    revision,
    key,
  })
}

fn revision(bytes: &[u8]) -> String {
  format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// A private profile snapshot pinned to the writer lock. Never hold it while
/// waiting for an interactive prompt or a daemon response.
pub struct LockedProfiles<'a> {
  path: &'a Path,
  _lock: File,
  document: SavedVpnDocument,
  revision: Option<String>,
  key: Option<Key>,
}

impl<'a> LockedProfiles<'a> {
  /// # Errors
  /// Returns an error for an unsafe path, failed lock, or invalid profile file.
  pub fn open(path: &'a Path) -> Result<Self, Error> {
    let directory = parent(path);
    prepare_directory(directory)?;
    let lock = lock_directory(directory)?;
    let loaded = read(path)?;
    Ok(Self {
      path,
      _lock: lock,
      document: loaded.document,
      revision: loaded.revision,
      key: loaded.key,
    })
  }

  /// Open a snapshot for reading, migrating a valid legacy catalog atomically.
  /// Edits instead use `open` so only successful mutations rewrite the file.
  ///
  /// # Errors
  /// Returns an error when opening or protecting the file fails.
  pub fn load(path: &'a Path) -> Result<Self, Error> {
    Self::open(path)?.protect()
  }

  fn protect(self) -> Result<Self, Error> {
    if self.revision.is_some() && self.key.is_none() {
      self.commit()
    } else {
      Ok(self)
    }
  }

  #[must_use]
  pub fn revision(&self) -> Option<&str> {
    self.revision.as_deref()
  }

  #[must_use]
  pub fn connections(&self) -> &[VpnConnection] {
    &self.document.connections
  }

  #[must_use]
  pub fn find(&self, id: &str) -> Option<&VpnConnection> {
    self
      .connections()
      .iter()
      .find(|saved| saved.connection_id == id)
  }

  /// Append without ever replacing a profile with the same identifier.
  ///
  /// # Errors
  /// Returns an error for duplicate IDs or names, invalid profiles or write failures.
  pub fn append(mut self, connection: VpnConnection) -> Result<Self, Error> {
    if self.find(&connection.connection_id).is_some() {
      return Err(Error::DuplicateId);
    }
    self.check_name(&connection.name)?;
    self.document.connections.push(connection);
    self.commit()
  }

  /// Replace the settings of an existing profile, preserving its ID and provider.
  ///
  /// # Errors
  /// Returns an error for a missing profile, provider change or invalid update.
  pub fn replace(mut self, connection: VpnConnection) -> Result<Self, Error> {
    let index = self
      .document
      .connections
      .iter()
      .position(|saved| saved.connection_id == connection.connection_id)
      .ok_or(Error::RemovalConflict)?;
    let previous = &self.document.connections[index];
    if previous.provider() != connection.provider() {
      return Err(Error::ProviderChanged);
    }
    // Keep previously saved duplicate names usable until explicitly renamed.
    if previous.name != connection.name {
      self.check_name(&connection.name)?;
    }
    self.document.connections[index] = connection;
    self.commit()
  }

  fn check_name(&self, name: &str) -> Result<(), Error> {
    if self.connections().iter().any(|saved| saved.name == name) {
      return Err(Error::DuplicateName);
    }
    Ok(())
  }

  /// Remove a profile while holding both locks through the atomic commit.
  ///
  /// # Errors
  /// Returns an error if the profile is missing, referenced, or cannot be safely removed.
  pub fn delete(mut self, hosts_path: &Path, id: &str) -> Result<Self, Error> {
    let index = self
      .document
      .connections
      .iter()
      .position(|saved| saved.connection_id == id)
      .ok_or(Error::RemovalConflict)?;
    let directory = parent(hosts_path);
    let _hosts = storage::lock_directory(directory).map_err(|_| Error::HostsUnavailable)?;
    storage::check_workspace_migrated(directory)?;
    let hosts = storage::load(hosts_path).map_err(|_| Error::HostsUnavailable)?;
    // Every linked route ultimately names a concrete method. Inspect every
    // method, including non-preferred ones, and point at the one to edit.
    for host in &hosts.document.hosts {
      for method in &host.connection_methods {
        if let ConnectionTargetDto::Ssh {
          vpn_connection_id,
          gateway_route,
          ..
        } = &method.target
          && (vpn_connection_id.as_deref() == Some(id)
            || gateway_route
              .iter()
              .any(|step| step.vpn_connection_id() == Some(id)))
        {
          return Err(Error::InUse {
            host: host.name.clone(),
            method: method.name.clone(),
          });
        }
      }
    }
    self.document.connections.remove(index);
    self.commit()
  }

  fn commit(mut self) -> Result<Self, Error> {
    self.document.schema_version = 2;
    self.document.validate()?;
    let bytes = zeroize::Zeroizing::new(
      serde_json::to_vec_pretty(&self.document).map_err(|_| Error::EncodingFailed)?,
    );
    if bytes.len() as u64 > MAX_BYTES {
      return Err(Error::TooLarge);
    }
    if self.key.is_none() {
      self.key = Some(vpn_vault::key(self.path, true).map_err(|_| Error::Protection)?);
    }
    let bytes = Envelope::seal(&bytes, self.key.as_ref().ok_or(Error::Protection)?)?;
    persist_under_lock(self.path, &bytes)?;
    self.revision = Some(revision(&bytes));
    Ok(self)
  }
}

/// Append one new profile under the same writer lock used by the desktop.
/// Read profiles after locking so unrelated edits made during the questionnaire
/// are preserved.
///
/// # Errors
/// Returns an error for invalid or duplicate profiles or when loading, locking,
/// or saving the file fails.
pub fn create(path: &Path, connection: &VpnConnection) -> Result<(), Error> {
  connection
    .validate()
    .map_err(|_| Error::InvalidConnection)?;
  LockedProfiles::open(path)?.append(connection.clone())?;
  Ok(())
}

/// Remove only the confirmed profile, preserving edits to other profiles.
/// Comparing all settings under the desktop writer lock prevents confirmation
/// from deleting a profile that was edited or replaced while the prompt was open.
///
/// # Errors
/// Returns an error if the profile changed, is in use by a host, or cannot be
/// safely loaded, locked, or saved.
pub fn remove(path: &Path, expected: &VpnConnection) -> Result<(), Error> {
  remove_with_hosts(path, &storage::path()?, expected)
}

fn remove_with_hosts(
  path: &Path,
  hosts_path: &Path,
  expected: &VpnConnection,
) -> Result<(), Error> {
  let current = LockedProfiles::open(path)?;
  if current.find(&expected.connection_id) != Some(expected) {
    return Err(Error::RemovalConflict);
  }
  current.delete(hosts_path, &expected.connection_id)?;
  Ok(())
}

fn parent(path: &Path) -> &Path {
  path
    .parent()
    .filter(|parent| !parent.as_os_str().is_empty())
    .unwrap_or_else(|| Path::new("."))
}

fn persist_under_lock(path: &Path, bytes: &[u8]) -> Result<(), Error> {
  let directory = parent(path);
  let temporary = TemporaryFile(directory.join(format!(".vpns-{}.tmp", uuid::Uuid::new_v4())));
  let mut file = private_options()
    .create_new(true)
    .write(true)
    .open(&temporary.0)
    .map_err(|_| Error::WriteFailed)?;
  require_private_file(&file.metadata().map_err(|_| Error::WriteFailed)?)?;
  file.write_all(bytes).map_err(|_| Error::WriteFailed)?;
  file.sync_all().map_err(|_| Error::WriteFailed)?;
  drop(file);
  require_private_file_or_absent(path)?;
  fs::rename(&temporary.0, path).map_err(|_| Error::WriteFailed)?;
  #[cfg(unix)]
  File::open(directory)
    .and_then(|file| file.sync_all())
    .map_err(|_| Error::WriteFailed)?;
  Ok(())
}

fn prepare_directory(directory: &Path) -> Result<(), Error> {
  match fs::symlink_metadata(directory) {
    Ok(_) => {}
    Err(error) if error.kind() == io::ErrorKind::NotFound => {
      let mut builder = fs::DirBuilder::new();
      builder.recursive(true);
      #[cfg(unix)]
      {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
      }
      builder.create(directory).map_err(|_| Error::WriteFailed)?;
    }
    Err(_) => return Err(Error::WriteFailed),
  }
  let metadata = fs::symlink_metadata(directory).map_err(|_| Error::WriteFailed)?;
  if !metadata.is_dir() || !safe_directory_permissions(&metadata) {
    return Err(Error::UnsafeDirectory);
  }
  Ok(())
}

fn lock_directory(directory: &Path) -> Result<File, Error> {
  // Keep the VPN lock separate from workspace.lock and retain both during
  // removal until the atomic commit finishes.
  let path = directory.join("vpns.lock");
  require_private_file_or_absent(&path)?;
  let file = private_options()
    .create(true)
    .read(true)
    .write(true)
    .open(path)
    .map_err(|_| Error::WriteFailed)?;
  require_private_file(&file.metadata().map_err(|_| Error::WriteFailed)?)?;
  file.lock().map_err(|_| Error::WriteFailed)?;
  Ok(file)
}

fn private_options() -> OpenOptions {
  let mut options = OpenOptions::new();
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt as _;
    options.mode(0o600).custom_flags(i32::from_ne_bytes(
      (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK)
        .bits()
        .to_ne_bytes(),
    ));
  }
  #[cfg(windows)]
  {
    use std::os::windows::fs::OpenOptionsExt as _;
    options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
  }
  options
}

fn require_private_file_or_absent(path: &Path) -> Result<(), Error> {
  match fs::symlink_metadata(path) {
    Ok(metadata) => require_private_file(&metadata),
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
    Err(_) => Err(Error::Unreadable),
  }
}

fn require_private_file(metadata: &Metadata) -> Result<(), Error> {
  if !metadata.is_file() || !owned_and_private(metadata) {
    return Err(Error::UnsafeFile);
  }
  Ok(())
}

fn owned_and_private(metadata: &Metadata) -> bool {
  #[cfg(unix)]
  {
    use std::os::unix::fs::MetadataExt as _;
    #[allow(
      clippy::useless_conversion,
      reason = "mode_t is u16 on macOS and u32 on Linux; MetadataExt::mode is always u32"
    )]
    let public_permissions = u32::from((rustix::fs::Mode::RWXG | rustix::fs::Mode::RWXO).bits());
    metadata.mode() & public_permissions == 0
      && metadata.uid() == rustix::process::getuid().as_raw()
  }
  #[cfg(not(unix))]
  {
    let _ = metadata;
    true
  }
}

fn safe_directory_permissions(metadata: &Metadata) -> bool {
  #[cfg(unix)]
  {
    use std::os::unix::fs::MetadataExt as _;
    metadata.mode() & 0o022 == 0 && metadata.uid() == rustix::process::getuid().as_raw()
  }
  #[cfg(not(unix))]
  {
    let _ = metadata;
    true
  }
}

struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
  fn drop(&mut self) {
    let _ = fs::remove_file(&self.0);
  }
}

/// Selects a VPN profile by ID or unique name.
///
/// # Errors
/// Returns an error for a missing profile or an ambiguous name.
pub fn resolve(mut document: SavedVpnDocument, selector: &str) -> Result<VpnConnection, Error> {
  let index = if let Some(index) = document
    .connections
    .iter()
    .position(|connection| connection.connection_id == selector)
  {
    index
  } else {
    let mut matches = document
      .connections
      .iter()
      .enumerate()
      .filter(|(_, connection)| connection.name == selector);
    let Some((index, _)) = matches.next() else {
      return Err(Error::NotFound(selector.into()));
    };
    if matches.next().is_some() {
      return Err(Error::Ambiguous(selector.into()));
    }
    index
  };
  Ok(document.connections.swap_remove(index))
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("Could not locate the home directory for saved VPN profiles.")]
  HomeUnavailable,
  #[error("Could not read saved VPN profiles. The file is unchanged.")]
  Unreadable,
  #[error("VPN settings must be a regular file owned by the current user and private (mode 0600).")]
  UnsafeFile,
  #[error(
    "The VPN settings directory must be owned by the current user, not writable by other users, and not a symlink."
  )]
  UnsafeDirectory,
  #[error("Saved VPN profiles exceed the 2 MiB size limit. The file is unchanged.")]
  TooLarge,
  #[error(
    "Could not protect or unlock the VPN profiles. Check the system credential store and the original VPN key file."
  )]
  Protection,
  #[error("Could not parse the VPN profiles file. Check its JSON before retrying.")]
  Invalid,
  #[error("The new VPN profile has invalid settings. Saved profiles are unchanged.")]
  InvalidConnection,
  #[error("A saved VPN already uses this connection ID. Saved profiles are unchanged.")]
  DuplicateId,
  #[error("A saved VPN already uses this name. Choose another name.")]
  DuplicateName,
  #[error("Create a new connection to use a different VPN provider.")]
  ProviderChanged,
  #[error("VPN status is incomplete. Check ctld, then refresh before changing this profile.")]
  InventoryUnavailable,
  #[error(
    "VPN {0:?} is active. Stop it and wait for it to disconnect before changing this profile."
  )]
  Active(String),
  #[error(
    "Change the VPN route for host {host:?}, method {method:?}, before removing this profile."
  )]
  InUse { host: String, method: String },
  #[error("Could not check saved host routes. Repair the host settings before removing this VPN.")]
  HostsUnavailable,
  #[error("The selected VPN profile changed or was removed. Reload profiles before trying again.")]
  RemovalConflict,
  #[error("Could not encode the VPN profiles. The file is unchanged.")]
  EncodingFailed,
  #[error("Could not finish saving the VPN profiles. Reload them before retrying.")]
  WriteFailed,
  #[error(transparent)]
  Validation(#[from] crate::hosts::HostError),
  #[error("No saved VPN matches {0:?}. Use `ctl vpn list` to see saved profiles.")]
  NotFound(String),
  #[error("More than one saved VPN matches {0:?}. Use its VPN ID from `ctl vpn list`.")]
  Ambiguous(String),
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;
  use ctl_ipc::VpnSettings;
  use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _, symlink};
  use std::sync::{Arc, Barrier, mpsc};
  use std::time::Duration;

  struct Fixture(PathBuf);

  fn remove(path: &Path, expected: &VpnConnection) -> Result<(), Error> {
    remove_with_hosts(path, &parent(path).join("hosts.json"), expected)
  }

  impl Fixture {
    fn new() -> Self {
      let root = std::env::temp_dir().join(format!("ctl-vpn-profiles-{}", uuid::Uuid::new_v4()));
      fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
      vpn_vault::fixture_key(&root.join("vpns.json")).unwrap();
      Self(root)
    }

    fn path(&self) -> PathBuf {
      self.0.join("vpns.json")
    }

    fn write(&self, bytes: &[u8]) {
      fs::write(self.path(), bytes).unwrap();
      fs::set_permissions(self.path(), fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn write_document(&self, connections: Vec<VpnConnection>) {
      self.write(
        &serde_json::to_vec_pretty(&SavedVpnDocument {
          connections,
          ..SavedVpnDocument::default()
        })
        .unwrap(),
      );
    }

    fn assert_no_temporary_files(&self) {
      assert!(fs::read_dir(&self.0).unwrap().all(|entry| {
        !entry
          .unwrap()
          .file_name()
          .to_string_lossy()
          .starts_with(".vpns-")
      }));
    }
  }

  impl Drop for Fixture {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  fn profile(id: &str) -> VpnConnection {
    VpnConnection {
      connection_id: id.into(),
      name: format!("Profile {id}"),
      settings: VpnSettings::Openconnect {
        url: "https://vpn.example.test/private?token=fixture-token".into(),
        username: "fixture-user".into(),
        password: zeroize::Zeroizing::new("fixture-password".into()),
        auth_method: Some("fixture-group".into()),
        target_ip: Some("192.0.2.1".into()),
      },
    }
  }

  fn tailscale_profile(id: &str) -> VpnConnection {
    VpnConnection {
      connection_id: id.into(),
      name: format!("Profile {id}"),
      settings: VpnSettings::Tailscale {
        hostname: Some("fixture-device".into()),
        accept_routes: true,
      },
    }
  }

  #[test]
  fn removal_protects_every_host_method_and_allows_unrelated_profiles() {
    use serde_json::json;

    for (key, value) in [
      ("vpn_connection_id", json!("work")),
      ("gateway_route", json!([{ "vpn_connection_id": "work" }])),
    ] {
      let fixture = Fixture::new();
      let hosts = fixture.0.join("workspace").join("routes.json");
      let selected = profile("work");
      let other = tailscale_profile("tailnet");
      fixture.write_document(vec![selected.clone(), other.clone()]);
      let document = serde_json::from_value(json!({
        "schema_version": 1, "ssh_gateways": [],
        "hosts": [
          {
            "host_id": "builder", "name": "Builder", "preferred_method_id": "linked",
            "connection_methods": [{
              "method_id": "linked", "name": "Via relay",
              "target": {
                "kind": "ssh", "destination": "builder.example.test",
                "gateway_route": [{"host_id": "relay", "method_id": "private", "mode": "automatic"}]
              }
            }]
          },
          {
            "host_id": "relay", "name": "Relay", "preferred_method_id": "direct",
            "connection_methods": [
              {
                "method_id": "direct", "name": "Direct SSH",
                "target": { "kind": "ssh", "destination": "relay.example.test" }
              },
              {
                "method_id": "private", "name": "Private SSH",
                "target": { "kind": "ssh", "destination": "relay.example.test", (key): value }
              }
            ]
          }
        ]
      }))
      .unwrap();
      storage::update(&hosts, None, document).unwrap();
      let before = fs::read(fixture.path()).unwrap();
      assert!(matches!(
        remove_with_hosts(&fixture.path(), &hosts, &selected),
        Err(Error::InUse { host, method }) if host == "Relay" && method == "Private SSH"
      ));
      assert_eq!(fs::read(fixture.path()).unwrap(), before);
      remove_with_hosts(&fixture.path(), &hosts, &other).unwrap();
      assert!(load(&fixture.path()).unwrap().connections == [selected]);
    }
  }

  #[test]
  fn unresolved_hosts_or_pending_workspace_migration_fail_closed() {
    let fixture = Fixture::new();
    let selected = profile("work");
    fixture.write_document(vec![selected.clone()]);
    let before = fs::read(fixture.path()).unwrap();
    fs::write(fixture.0.join("hosts.json"), "private-value").unwrap();
    let error = remove(&fixture.path(), &selected).unwrap_err();
    assert!(matches!(error, Error::HostsUnavailable));
    assert!(!error.to_string().contains("private-value"));
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
    fs::remove_file(fixture.0.join("hosts.json")).unwrap();
    fs::write(
      fixture.0.join("workspace.json"),
      br#"{"document":{"schema_version":7}}"#,
    )
    .unwrap();
    let error = remove(&fixture.path(), &selected).unwrap_err();
    assert!(error.to_string().contains("migrate"));
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
  }

  #[test]
  fn removes_each_provider_by_exact_id_and_preserves_other_profiles_in_order() {
    for selected in [profile("work"), tailscale_profile("tailnet")] {
      let fixture = Fixture::new();
      let first = VpnConnection {
        name: selected.name.clone(),
        ..profile("first")
      };
      let last = profile("last");
      fixture.write_document(vec![first.clone(), selected.clone(), last.clone()]);
      remove(&fixture.path(), &selected).unwrap();
      let saved = load(&fixture.path()).unwrap();
      assert_eq!(saved.schema_version, 2);
      assert_eq!(saved.connections.len(), 2);
      assert!(saved.connections[0] == first);
      assert!(saved.connections[1] == last);
      assert_eq!(
        fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777,
        0o600
      );
      assert_eq!(
        fs::metadata(fixture.0.join("vpns.lock"))
          .unwrap()
          .permissions()
          .mode()
          & 0o777,
        0o600
      );
      fixture.assert_no_temporary_files();
    }
  }

  #[test]
  fn removing_the_last_profile_keeps_a_catalog_and_repeated_removal_is_a_conflict() {
    let fixture = Fixture::new();
    let selected = profile("work");
    fixture.write_document(vec![selected.clone()]);
    remove(&fixture.path(), &selected).unwrap();
    assert!(load(&fixture.path()).unwrap().connections.is_empty());
    let empty = fs::read(fixture.path()).unwrap();
    assert!(matches!(
      remove(&fixture.path(), &selected),
      Err(Error::RemovalConflict)
    ));
    assert_eq!(fs::read(fixture.path()).unwrap(), empty);
    fs::remove_file(fixture.path()).unwrap();
    assert!(matches!(
      remove(&fixture.path(), &selected),
      Err(Error::RemovalConflict)
    ));
    assert!(!fixture.path().exists());
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn waiting_removal_rereads_under_the_desktop_lock_and_preserves_unrelated_edits() {
    let fixture = Fixture::new();
    let selected = profile("selected");
    fixture.write_document(vec![selected.clone(), profile("other")]);
    let lock = private_options()
      .create(true)
      .read(true)
      .write(true)
      .open(fixture.0.join("vpns.lock"))
      .unwrap();
    lock.lock().unwrap();
    let path = fixture.path();
    let expected = selected.clone();
    let (started_sender, started_receiver) = mpsc::channel();
    let (completed_sender, completed_receiver) = mpsc::channel();
    let writer = std::thread::spawn(move || {
      started_sender.send(()).unwrap();
      completed_sender.send(remove(&path, &expected)).unwrap();
    });
    started_receiver.recv().unwrap();
    assert!(matches!(
      completed_receiver.recv_timeout(Duration::from_millis(50)),
      Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let updated = VpnConnection {
      name: "Edited in desktop".into(),
      ..profile("other")
    };
    let added = tailscale_profile("desktop-added");
    fixture.write_document(vec![selected, updated.clone(), added.clone()]);
    drop(lock);
    completed_receiver
      .recv_timeout(Duration::from_secs(5))
      .unwrap()
      .unwrap();
    writer.join().unwrap();
    let saved = load(&fixture.path()).unwrap();
    assert_eq!(saved.connections.len(), 2);
    assert!(saved.connections[0] == updated);
    assert!(saved.connections[1] == added);
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn selected_profile_changes_or_deletion_reject_removal_without_rewriting() {
    let fixture = Fixture::new();
    let expected = profile("selected");
    let mut credentials_changed = expected.clone();
    let VpnSettings::Openconnect { password, .. } = &mut credentials_changed.settings else {
      unreachable!();
    };
    *password = zeroize::Zeroizing::new("edited-private-password-marker".into());
    let renamed = VpnConnection {
      name: "Edited name".into(),
      ..expected.clone()
    };
    let provider_changed = VpnConnection {
      name: expected.name.clone(),
      ..tailscale_profile(&expected.connection_id)
    };
    for current in [
      Some(credentials_changed),
      Some(renamed),
      Some(provider_changed),
      None,
    ] {
      let mut connections = vec![profile("other")];
      connections.extend(current);
      fixture.write_document(connections);
      let original = fs::read(fixture.path()).unwrap();
      let error = remove(&fixture.path(), &expected).unwrap_err();
      assert!(matches!(error, Error::RemovalConflict));
      assert!(!error.to_string().contains("edited-private-password-marker"));
      assert_eq!(fs::read(fixture.path()).unwrap(), original);
      fixture.assert_no_temporary_files();
    }
  }

  #[test]
  fn removal_migrates_a_legacy_catalog_and_preserves_the_remaining_settings() {
    let fixture = Fixture::new();
    let connections = ["first", "selected", "last"].map(|id| {
      serde_json::json!({
        "connection_id": id,
        "name": format!("Profile {id}"),
        "url": "https://vpn.example.test/private?token=fixture-token",
        "username": "fixture-user",
        "password": "fixture-password",
        "auth_method": "fixture-group",
        "target_ip": "192.0.2.1"
      })
    });
    let legacy = serde_json::json!({
      "schema_version": 1,
      "connections": connections
    });
    fixture.write(&serde_json::to_vec(&legacy).unwrap());
    remove(&fixture.path(), &profile("selected")).unwrap();
    let saved = load(&fixture.path()).unwrap();
    assert_eq!(saved.schema_version, 2);
    assert_eq!(saved.connections.len(), 2);
    assert!(saved.connections[0] == profile("first"));
    assert!(saved.connections[1] == profile("last"));
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn removal_preserves_malformed_and_invalid_catalogs_with_secret_safe_errors() {
    let fixture = Fixture::new();
    let selected = profile("selected");
    for bytes in [
      br#"{"schema_version": 2, "connections": ["private-password-marker"]}"#.as_slice(),
      br#"{"schema_version": 999, "connections": []}"#.as_slice(),
      br#"{"schema_version": 2, "connections": [{"connection_id":"selected","name":"Profile selected","provider":"openconnect","url":"http://invalid.example.test","username":"fixture-user","password":"private-password-marker","auth_method":null,"target_ip":null}]}"#.as_slice(),
    ] {
      fixture.write(bytes);
      let error = remove(&fixture.path(), &selected).unwrap_err();
      assert!(matches!(error, Error::Invalid | Error::Validation(_)));
      assert!(!error.to_string().contains("private-password-marker"));
      assert_eq!(fs::read(fixture.path()).unwrap(), bytes);
      fixture.assert_no_temporary_files();
    }
  }

  #[test]
  fn removal_preserves_catalogs_with_unsafe_file_or_directory_permissions() {
    let fixture = Fixture::new();
    let selected = profile("selected");
    fixture.write_document(vec![selected.clone()]);
    let original = fs::read(fixture.path()).unwrap();
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
      remove(&fixture.path(), &selected),
      Err(Error::UnsafeFile)
    ));
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    assert_eq!(
      fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777,
      0o644
    );
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
      remove(&fixture.path(), &selected),
      Err(Error::UnsafeDirectory)
    ));
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    assert_eq!(
      fs::metadata(&fixture.0).unwrap().permissions().mode() & 0o777,
      0o777
    );
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn removal_rejects_symlink_parents_catalogs_and_locks_without_touching_targets() {
    let fixture = Fixture::new();
    let selected = profile("selected");
    let actual = fixture.0.join("actual");
    fs::DirBuilder::new().mode(0o700).create(&actual).unwrap();
    let original = serde_json::to_vec(&SavedVpnDocument {
      connections: vec![selected.clone()],
      ..SavedVpnDocument::default()
    })
    .unwrap();
    let target = actual.join("vpns.json");
    fs::write(&target, &original).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    let parent_link = fixture.0.join("directory-link");
    symlink(&actual, &parent_link).unwrap();
    assert!(matches!(
      remove(&parent_link.join("vpns.json"), &selected),
      Err(Error::UnsafeDirectory)
    ));
    assert_eq!(fs::read(&target).unwrap(), original);
    assert!(!actual.join("vpns.lock").exists());
    symlink(&target, fixture.path()).unwrap();
    assert!(matches!(
      remove(&fixture.path(), &selected),
      Err(Error::UnsafeFile)
    ));
    assert_eq!(fs::read(&target).unwrap(), original);
    fs::remove_file(fixture.path()).unwrap();
    fixture.write_document(vec![selected.clone()]);
    fs::remove_file(fixture.0.join("vpns.lock")).unwrap();
    symlink(&target, fixture.0.join("vpns.lock")).unwrap();
    assert!(matches!(
      remove(&fixture.path(), &selected),
      Err(Error::UnsafeFile)
    ));
    assert_eq!(fs::read(&target).unwrap(), original);
    assert_eq!(
      fs::read(fixture.path()).unwrap(),
      serde_json::to_vec_pretty(&SavedVpnDocument {
        connections: vec![selected],
        ..SavedVpnDocument::default()
      })
      .unwrap()
    );
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn encrypted_catalog_uses_fresh_nonces_and_rejects_tampering_or_missing_keys() {
    let fixture = Fixture::new();
    let path = fixture.path();
    let key = fixture.0.join("vpns.json.key");
    let save = || {
      let bytes = fs::read_to_string(&path).unwrap();
      for secret in [
        "fixture-token",
        "fixture-user",
        "fixture-password",
        "example.test",
      ] {
        assert!(!bytes.contains(secret));
      }
      serde_json::from_str::<serde_json::Value>(&bytes).unwrap()
    };
    create(&path, &profile("test")).unwrap();
    let first = save();
    LockedProfiles::open(&path)
      .unwrap()
      .replace(profile("test"))
      .unwrap();
    let mut current = save();
    assert_ne!(first["nonce"], current["nonce"]);
    assert_ne!(first["ciphertext"], current["ciphertext"]);
    assert!(load(&path).unwrap().connections == vec![profile("test")]);

    let intact = fs::read(&path).unwrap();
    current["ciphertext"] = first["ciphertext"].clone();
    let tampered = serde_json::to_vec(&current).unwrap();
    fixture.write(&tampered);
    assert!(matches!(load(&path), Err(Error::Protection)));
    assert!(matches!(
      create(&path, &profile("other")),
      Err(Error::Protection)
    ));
    assert_eq!(fs::read(&path).unwrap(), tampered);
    fixture.write(&intact);
    fs::remove_file(&key).unwrap();
    assert!(matches!(load(&path), Err(Error::Protection)));
    assert!(matches!(
      create(&path, &profile("other")),
      Err(Error::Protection)
    ));
    assert!(!key.exists());
    vpn_vault::fixture_key(&path).unwrap();
    assert!(matches!(load(&path), Err(Error::Protection)));
    assert_eq!(fs::read(path).unwrap(), intact);
  }

  #[test]
  fn rejects_public_or_linked_keys_without_overwriting_plaintext_or_ciphertext() {
    let fixture = Fixture::new();
    let path = fixture.path();
    let key = fixture.0.join("vpns.json.key");
    let other = fixture.0.join("other.key");
    fixture.write_document(vec![profile("test")]);
    let original = fs::read(&path).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(load(&path), Err(Error::Protection)));
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(load(&path).unwrap().connections == vec![profile("test")]);
    let encrypted = fs::read(&path).unwrap();
    assert_ne!(encrypted, original);
    fs::hard_link(&key, &other).unwrap();
    assert!(matches!(load(&path), Err(Error::Protection)));
    fs::remove_file(&key).unwrap();
    symlink(&other, &key).unwrap();
    assert!(matches!(load(&path), Err(Error::Protection)));
    assert_eq!(fs::read(path).unwrap(), encrypted);
  }

  #[test]
  fn creates_private_catalog_and_lock_in_new_private_directories() {
    let fixture = Fixture::new();
    let directory = fixture.0.join("new/nested");
    let path = directory.join("custom.json");
    let connection = profile("work");
    let locked = LockedProfiles::open(&path).unwrap();
    vpn_vault::fixture_key(&path).unwrap();
    drop(locked.append(connection.clone()).unwrap());
    let saved = load(&path).unwrap();
    assert_eq!(saved.schema_version, 2);
    assert_eq!(saved.connections.len(), 1);
    assert!(saved.connections[0] == connection);
    for path in [&directory, &fixture.0.join("new")] {
      assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o700
      );
    }
    for path in [
      &path,
      &directory.join("vpns.lock"),
      &directory.join("custom.json.key"),
    ] {
      assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
      );
    }
    assert_eq!(fs::read_dir(directory).unwrap().count(), 3);
  }

  #[test]
  fn accepts_owned_readable_parent_without_changing_its_permissions() {
    let fixture = Fixture::new();
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o755)).unwrap();
    create(&fixture.path(), &profile("work")).unwrap();
    assert_eq!(load(&fixture.path()).unwrap().connections.len(), 1);
    assert_eq!(
      fs::metadata(&fixture.0).unwrap().permissions().mode() & 0o777,
      0o755
    );
    assert_eq!(
      fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777,
      0o600
    );
  }

  #[test]
  fn migrates_legacy_catalog_on_read_and_preserves_existing_settings() {
    let fixture = Fixture::new();
    let legacy = serde_json::json!({
      "schema_version": 1,
      "connections": [{
        "connection_id": "legacy",
        "name": "Legacy profile",
        "url": "https://vpn.example.test/group?token=legacy-token",
        "username": "legacy-user",
        "password": "legacy-password",
        "auth_method": "legacy-group",
        "target_ip": "192.0.2.2"
      }]
    });
    let original = serde_json::to_vec(&legacy).unwrap();
    fixture.write(&original);
    let before = load(&fixture.path()).unwrap();
    assert_eq!(before.schema_version, 2);
    let stored = fs::read_to_string(fixture.path()).unwrap();
    assert!(!stored.contains("legacy-token") && !stored.contains("legacy-password"));
    assert_eq!(
      serde_json::from_str::<serde_json::Value>(&stored).unwrap()["schema_version"],
      3
    );
    assert!(load(&fixture.path()).unwrap().connections == before.connections);
    assert_eq!(fs::read(fixture.path()).unwrap(), stored.as_bytes());
    let tailscale = VpnConnection {
      connection_id: "tailnet".into(),
      name: "Tailnet".into(),
      settings: VpnSettings::Tailscale {
        hostname: Some("fixture-device".into()),
        accept_routes: true,
      },
    };
    create(&fixture.path(), &tailscale).unwrap();
    let after = load(&fixture.path()).unwrap();
    assert_eq!(after.schema_version, 2);
    assert_eq!(after.connections.len(), 2);
    assert!(after.connections[0] == before.connections[0]);
    assert!(after.connections[1] == tailscale);
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn rejects_duplicate_ids_and_new_duplicate_names_without_rewriting() {
    let fixture = Fixture::new();
    fixture.write_document(vec![profile("work")]);
    let original = fs::read(fixture.path()).unwrap();
    let duplicate_id = VpnConnection {
      name: "Different name".into(),
      ..profile("work")
    };
    assert!(matches!(
      create(&fixture.path(), &duplicate_id),
      Err(Error::DuplicateId)
    ));
    let duplicate_name = VpnConnection {
      name: "Profile work".into(),
      ..profile("another")
    };
    assert!(matches!(
      create(&fixture.path(), &duplicate_name),
      Err(Error::DuplicateName)
    ));
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn existing_duplicate_names_remain_usable_but_new_collisions_are_rejected() {
    let fixture = Fixture::new();
    let first = profile("first");
    let second = VpnConnection {
      name: first.name.clone(),
      ..profile("second")
    };
    fixture.write_document(vec![first, second]);
    create(&fixture.path(), &profile("third")).unwrap();
    let saved = load(&fixture.path()).unwrap();
    assert_eq!(saved.connections.len(), 3);
    assert!(matches!(
      resolve(saved, "Profile first"),
      Err(Error::Ambiguous(_))
    ));
    let path = fixture.path();
    let current = LockedProfiles::open(&path).unwrap();
    let mut edit = current.find("second").unwrap().clone();
    if let VpnSettings::Openconnect { username, .. } = &mut edit.settings {
      *username = "another-fixture".into();
    }
    let current = current.replace(edit).unwrap();
    let mut third = profile("third");
    third.name = "Profile first".into();
    assert!(matches!(current.replace(third), Err(Error::DuplicateName)));
  }

  #[test]
  fn concurrent_creates_preserve_both_appended_profiles() {
    let fixture = Fixture::new();
    let barrier = Arc::new(Barrier::new(3));
    let writers: Vec<_> = ["first", "second"]
      .into_iter()
      .map(|id| {
        let path = fixture.path();
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
          barrier.wait();
          create(&path, &profile(id))
        })
      })
      .collect();
    barrier.wait();
    for writer in writers {
      writer.join().unwrap().unwrap();
    }
    let saved = load(&fixture.path()).unwrap();
    assert_eq!(saved.connections.len(), 2);
    for id in ["first", "second"] {
      assert!(
        saved
          .connections
          .iter()
          .any(|profile| profile.connection_id == id)
      );
    }
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn rereads_after_acquiring_the_desktop_lock_so_waiting_creates_preserve_edits() {
    let fixture = Fixture::new();
    fixture.write_document(vec![profile("existing")]);
    let lock = private_options()
      .create(true)
      .read(true)
      .write(true)
      .open(fixture.0.join("vpns.lock"))
      .unwrap();
    lock.lock().unwrap();
    let path = fixture.path();
    let (started_sender, started_receiver) = mpsc::channel();
    let (completed_sender, completed_receiver) = mpsc::channel();
    let writer = std::thread::spawn(move || {
      started_sender.send(()).unwrap();
      completed_sender
        .send(create(&path, &profile("created")))
        .unwrap();
    });
    started_receiver.recv().unwrap();
    assert!(matches!(
      completed_receiver.recv_timeout(Duration::from_millis(50)),
      Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let updated = VpnConnection {
      name: "Updated in desktop".into(),
      ..profile("existing")
    };
    fixture.write_document(vec![updated.clone(), profile("desktop-added")]);
    drop(lock);
    completed_receiver
      .recv_timeout(Duration::from_secs(5))
      .unwrap()
      .unwrap();
    writer.join().unwrap();
    let saved = load(&fixture.path()).unwrap();
    assert_eq!(saved.connections.len(), 3);
    assert!(saved.connections[0] == updated);
    assert_eq!(saved.connections[1].connection_id, "desktop-added");
    assert_eq!(saved.connections[2].connection_id, "created");
  }

  #[test]
  fn rejects_unsafe_parent_permissions_without_changing_them() {
    let fixture = Fixture::new();
    for mode in [0o777, 0o775] {
      fs::set_permissions(&fixture.0, fs::Permissions::from_mode(mode)).unwrap();
      assert!(matches!(
        create(&fixture.path(), &profile("work")),
        Err(Error::UnsafeDirectory)
      ));
      assert!(!fixture.path().exists());
      assert!(!fixture.0.join("vpns.lock").exists());
      assert_eq!(
        fs::metadata(&fixture.0).unwrap().permissions().mode() & 0o777,
        mode
      );
    }
  }

  #[test]
  fn rejects_symlink_parents_catalogs_and_locks_without_touching_their_targets() {
    let fixture = Fixture::new();
    let actual = fixture.0.join("actual");
    fs::DirBuilder::new().mode(0o700).create(&actual).unwrap();
    let link = fixture.0.join("directory-link");
    symlink(&actual, &link).unwrap();
    assert!(matches!(
      load(&link.join("vpns.json")),
      Err(Error::UnsafeDirectory)
    ));
    assert!(matches!(
      create(&link.join("vpns.json"), &profile("work")),
      Err(Error::UnsafeDirectory)
    ));
    assert_eq!(fs::read_dir(&actual).unwrap().count(), 0);

    let target = fixture.0.join("target.json");
    fs::write(&target, b"private-target-marker").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, fixture.path()).unwrap();
    assert!(matches!(
      create(&fixture.path(), &profile("work")),
      Err(Error::UnsafeFile)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"private-target-marker");
    fs::remove_file(fixture.path()).unwrap();
    fs::remove_file(fixture.0.join("vpns.lock")).unwrap();
    symlink(&target, fixture.0.join("vpns.lock")).unwrap();
    assert!(matches!(
      create(&fixture.path(), &profile("work")),
      Err(Error::UnsafeFile)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"private-target-marker");
    assert!(!fixture.path().exists());
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn malformed_or_public_catalogs_are_preserved_with_secret_safe_errors() {
    let fixture = Fixture::new();
    let malformed = br#"{"schema_version": 2, "connections": ["private-password-marker"]}"#;
    fixture.write(malformed);
    let error = create(&fixture.path(), &profile("work")).unwrap_err();
    assert!(matches!(error, Error::Invalid));
    assert!(!error.to_string().contains("private-password-marker"));
    assert_eq!(fs::read(fixture.path()).unwrap(), malformed);

    fixture.write_document(vec![profile("existing")]);
    let original = fs::read(fixture.path()).unwrap();
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
      create(&fixture.path(), &profile("work")),
      Err(Error::UnsafeFile)
    ));
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    assert_eq!(
      fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777,
      0o644
    );
    fixture.assert_no_temporary_files();
  }

  #[test]
  fn oversized_commit_preserves_the_previous_catalog() {
    let fixture = Fixture::new();
    let mut document = SavedVpnDocument::default();
    let incoming = loop {
      let mut candidate = profile(&format!("large-{}", document.connections.len()));
      let VpnSettings::Openconnect { password, .. } = &mut candidate.settings else {
        unreachable!();
      };
      *password = zeroize::Zeroizing::new("\u{1b}".repeat(4096));
      document.connections.push(candidate.clone());
      if serde_json::to_vec_pretty(&document).unwrap().len() as u64 > MAX_BYTES {
        document.connections.pop();
        break candidate;
      }
    };
    document.validate().unwrap();
    let original = serde_json::to_vec_pretty(&document).unwrap();
    fixture.write(&original);
    assert!(matches!(
      create(&fixture.path(), &incoming),
      Err(Error::TooLarge)
    ));
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    fixture.assert_no_temporary_files();
  }
}
