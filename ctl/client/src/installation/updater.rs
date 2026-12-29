use ctl_core::bundles::Bundle;
use ctl_core::component::ComponentBuildInfo;
use ctl_core::component_update::BundleChannel;
use ctl_core::installations::{
  CatalogOrigin, DEVELOPMENT_LAYOUT_VERSION, Installations, UpdaterSelection,
};
use ctl_core::private_fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::remote_bundle::published::{self, PublishedUpdater};

/// Resolve the channel's updater for this machine, without fetching its binary.
/// # Errors
/// Reports unsupported targets, unavailable channels and invalid publication metadata.
pub async fn resolve_native_updater(channel: BundleChannel) -> io::Result<PublishedUpdater> {
  let target = crate::component_update::publisher_target(
    ctl_core::paths::native_target(),
    ctl_core::bundles::Purpose::Local,
  );
  published::resolve_updater(channel, &target)
    .await
    .map_err(io::Error::other)
}

/// Verify and select the updater from the resolved publication without changing the runtime.
/// # Errors
/// Rejects damaged downloads, unsupported updater executables, unsafe profiles and concurrent changes.
pub async fn select_published_manager(
  home: &Path,
  publication: PublishedUpdater,
  channel: BundleChannel,
  expected: Option<UpdaterSelection>,
) -> io::Result<()> {
  let cache = ctl_core::paths::updater_directory_for_account(home).join("cache/updaters");
  let updater = publication
    .download_cached(&cache)
    .await
    .map_err(io::Error::other)?;
  let stage = stage_manager(home, updater.bytes).await?;
  let (bytes, build) = verified_native_updater(&stage.0).await?;
  if build != publication.build {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "ctlup build differs from its verified publication",
    ));
  }
  let channel_version = updater_output(&stage.0, "updater-channel-version")
    .await?
    .and_then(|output| String::from_utf8(output).ok())
    .and_then(|output| output.trim().parse::<u16>().ok());
  if channel_version.is_none_or(|version| version < 1)
    || !supports_manager_requirements(&stage.0, cfg!(target_os = "macos")).await
  {
    return Err(io::Error::new(
      io::ErrorKind::Unsupported,
      format!(
        "the published {} ctlup {} predates independent updater channels; select a newer publication when available",
        channel.name(),
        build.version,
      ),
    ));
  }
  let lock = lock_manager_provisioning(home).await?;
  let store = Installations::new(home);
  tokio::task::spawn_blocking(move || {
    let _lock = lock;
    store.select_manager_channel(
      &bytes,
      &build,
      &publication.origin,
      channel,
      expected.as_ref(),
    )
  })
  .await
  .map_err(io::Error::other)?
}

/// Resolve a verified target updater, independently of the active runtime build.
/// Native executions can bootstrap from their installed/sibling manager. Foreign
/// targets need an explicit sidecar or the updater from a trusted publication.
///
/// # Errors
/// Rejects unsafe/corrupt candidates or missing target publications.
pub async fn updater_for_bundle(home: &Path, bundle: &Bundle) -> io::Result<Vec<u8>> {
  updater_for_manifest(home, &bundle.manifest).await
}

/// Provision the independent native manager for both CLI and desktop installs.
/// The updater entry point is independent of runtime activation.
///
/// # Errors
/// Rejects foreign installs, unavailable managers, unsafe storage or an invalid
/// executable. A failed probe leaves the existing manager untouched.
pub async fn provision_manager(home: &Path, bundle: &Bundle) -> io::Result<()> {
  provision_manager_with_origin(home, bundle, None).await
}

pub(crate) async fn provision_manager_with_origin(
  home: &Path,
  bundle: &Bundle,
  origin: Option<&CatalogOrigin>,
) -> io::Result<()> {
  bundle.manifest.validate()?;
  if !ctl_core::bundles::local_target(&bundle.manifest.target_triple) {
    return Err(io::Error::other(
      "manager provisioning requires a native installation",
    ));
  }
  let executable = std::env::current_exe()?;
  let bytes = if let Some(bytes) = supplied_updater(home, &bundle.manifest)? {
    bytes
  } else if updater_path(&executable) {
    native_updater(&executable).await?
  } else {
    updater_for_bundle(home, bundle).await?
  };
  provision_manager_bytes(
    home,
    bytes,
    origin.map(|origin| (origin, &bundle.manifest.components["ctl-agent"].build)),
  )
  .await
}

/// Provision a verified native manager from a development build or bootstrap.
/// Keep a compatible manager if the candidate cannot retain checkout builds.
///
/// # Errors
/// Rejects invalid executables or unsafe manager storage before activation.
pub async fn provision_manager_from(home: &Path, executable: &Path) -> io::Result<()> {
  provision_manager_bytes(home, native_updater(executable).await?, None).await
}

pub(crate) async fn provision_manager_from_for_build(
  home: &Path,
  executable: &Path,
  origin: Option<&CatalogOrigin>,
  expected_build: &ComponentBuildInfo,
) -> io::Result<()> {
  provision_manager_bytes(
    home,
    native_updater(executable).await?,
    origin.map(|origin| (origin, expected_build)),
  )
  .await
}

pub(crate) async fn provision_manager_bytes(
  home: &Path,
  bytes: Vec<u8>,
  provenance: Option<(&CatalogOrigin, &ComponentBuildInfo)>,
) -> io::Result<()> {
  provision_manager_candidate(home, bytes, provenance, false, false).await
}

pub(crate) async fn ensure_manager_from(
  home: &Path,
  executable: &Path,
  provenance: Option<(&CatalogOrigin, &ComponentBuildInfo)>,
  require_runtime_signing: bool,
) -> io::Result<()> {
  if !require_runtime_signing && Installations::new(home).active_manager_id()?.is_some() {
    return Ok(());
  }
  provision_manager_candidate(
    home,
    native_updater(executable).await?,
    provenance,
    require_runtime_signing,
    true,
  )
  .await
}

pub(crate) async fn ensure_runtime_manager(
  home: &Path,
  bundle: &Bundle,
  updater: Option<&[u8]>,
  origin: &CatalogOrigin,
  require_runtime_signing: bool,
) -> io::Result<()> {
  let installations = Installations::new(home);
  if !require_runtime_signing && installations.active_manager_id()?.is_some() {
    return Ok(());
  }
  let executable = std::env::current_exe()?;
  let provenance = Some((origin, &bundle.manifest.components["ctl-agent"].build));
  if updater_path(&executable) {
    // A running ctlup knows this installation's default-selection rules.
    // A bundled updater may come from a release that predates them.
    return ensure_manager_from(home, &executable, provenance, require_runtime_signing).await;
  }
  let bytes = if let Some(updater) = updater {
    updater.to_vec()
  } else {
    updater_for_bundle(home, bundle).await?
  };
  provision_manager_candidate(home, bytes, provenance, require_runtime_signing, true).await
}

#[cfg(target_os = "macos")]
pub(crate) async fn provision_runtime_signing_manager(
  home: &Path,
  bytes: Option<&[u8]>,
  origin: &CatalogOrigin,
  build: &ComponentBuildInfo,
) -> io::Result<()> {
  let bytes = if let Some(bytes) = bytes {
    bytes.to_vec()
  } else {
    native_updater(&std::env::current_exe()?).await?
  };
  provision_manager_candidate(home, bytes, Some((origin, build)), true, false).await
}

async fn provision_manager_candidate(
  home: &Path,
  bytes: Vec<u8>,
  mut provenance: Option<(&CatalogOrigin, &ComponentBuildInfo)>,
  require_runtime_signing: bool,
  retain_existing: bool,
) -> io::Result<()> {
  if let Some((origin, _)) = provenance {
    origin.validate()?;
  }
  let lock = lock_manager_provisioning(home).await?;
  let installations = Installations::new(home);
  if (retain_existing && installations.active_manager_id()?.is_some())
    || installations
      .updater_selection()?
      .is_some_and(|selection| selection.tracked_channel.is_some())
  {
    #[cfg(target_os = "macos")]
    if require_runtime_signing {
      let (path, _lease) = installations.manager_and_lease()?.ok_or_else(|| {
        io::Error::new(
          io::ErrorKind::NotFound,
          "selected updater is missing; run ctlup update updater",
        )
      })?;
      if !supports_manager_requirements(&path, true).await {
        return Err(io::Error::other(
          "macOS runtime signing requires a compatible updater; run ctlup update updater",
        ));
      }
      let (bytes, build) = verified_native_updater(&path).await?;
      return tokio::task::spawn_blocking(move || {
        let _lock = lock;
        installations.install_manager_and_refresh_launcher(&bytes, &build, None)
      })
      .await
      .map_err(io::Error::other)?;
    }
    return Ok(());
  }
  let mut stage = stage_manager(home, bytes).await?;
  // Probe the exact staged bytes, including architecture and command identity.
  let (mut verified, mut build) = verified_native_updater(&stage.0).await?;
  let capable = supports_manager_requirements(&stage.0, require_runtime_signing).await;
  if !capable {
    if !require_runtime_signing && installed_supports_development_layout(home).await? {
      return Ok(());
    }
    let bytes = compatible_manager_bytes(home, require_runtime_signing).await?;
    stage = stage_manager(home, bytes).await?;
    (verified, build) = verified_native_updater(&stage.0).await?;
    if !supports_manager_requirements(&stage.0, require_runtime_signing).await {
      return Err(io::Error::other(
        "the running updater changed during provisioning",
      ));
    }
    provenance = None;
  }
  let origin = provenance.and_then(|(origin, expected)| (expected == &build).then_some(origin));
  let origin = match origin {
    Some(origin) => origin.clone(),
    None => CatalogOrigin {
      channel: "provided".into(),
      publication_id: None,
      built_at: Some(
        time::OffsetDateTime::now_utc()
          .format(&time::format_description::well_known::Rfc3339)
          .map_err(io::Error::other)?,
      ),
    },
  };
  let home = home.to_owned();
  tokio::task::spawn_blocking(move || {
    let _lock = lock;
    let installations = Installations::new(&home);
    #[cfg(target_os = "macos")]
    if require_runtime_signing {
      return installations.install_manager_and_refresh_launcher(&verified, &build, Some(&origin));
    }
    installations.install_manager(&verified, &build, Some(&origin))
  })
  .await
  .map_err(io::Error::other)?
}

async fn compatible_manager_bytes(
  home: &Path,
  require_runtime_signing: bool,
) -> io::Result<Vec<u8>> {
  if require_runtime_signing
    && let Some((path, _lease)) = Installations::new(home).manager_and_lease()?
    && supports_manager_requirements(&path, true).await
  {
    return native_updater(&path).await;
  }
  let executable = std::env::current_exe()?;
  if !updater_path(&executable)
    || !supports_manager_requirements(&executable, require_runtime_signing).await
  {
    let detail = if require_runtime_signing {
      "macOS runtime signing".to_owned()
    } else {
      format!("storage layout {DEVELOPMENT_LAYOUT_VERSION}")
    };
    return Err(io::Error::other(format!(
      "this installation requires a compatible ctlup; install an updater that supports {detail}"
    )));
  }
  native_updater(&executable).await
}

async fn supports_manager_requirements(path: &Path, require_runtime_signing: bool) -> bool {
  supports_development_layout(path).await
    && (!require_runtime_signing
      || updater_output(path, "macos-runtime-signing-version")
        .await
        .ok()
        .flatten()
        .and_then(|output| String::from_utf8(output).ok())
        .and_then(|output| output.trim().parse::<u16>().ok())
        .is_some_and(|version| version >= 1))
}

async fn lock_manager_provisioning(home: &Path) -> io::Result<std::fs::File> {
  let directory = ctl_core::paths::updater_directory_for_account(home).join("state");
  super::safe_directory(&directory)?;
  let path = directory.join("manager.lock");
  tokio::task::spawn_blocking(move || {
    let file = private_fs::options()
      .read(true)
      .write(true)
      .create(true)
      .truncate(false)
      .open(path)?;
    if !private_fs::is_private_file(&file.metadata()?) {
      return Err(io::Error::other("unsafe manager provisioning lock"));
    }
    file.lock()?;
    Ok(file)
  })
  .await
  .map_err(io::Error::other)?
}

async fn stage_manager(home: &Path, bytes: Vec<u8>) -> io::Result<TemporaryManager> {
  let directory = ctl_core::paths::updater_directory_for_account(home).join("staging");
  tokio::task::spawn_blocking(move || {
    use std::io::Write as _;
    super::safe_directory(&directory)?;
    let stage = TemporaryManager(directory.join(format!(
      ".ctlup-{}{}",
      uuid::Uuid::new_v4(),
      std::env::consts::EXE_SUFFIX
    )));
    let mut file = private_fs::options()
      .write(true)
      .create_new(true)
      .open(&stage.0)?;
    file.write_all(&bytes)?;
    private_fs::set_executable(&file)?;
    file.sync_all()?;
    Ok::<_, io::Error>(stage)
  })
  .await
  .map_err(io::Error::other)?
}

async fn installed_supports_development_layout(home: &Path) -> io::Result<bool> {
  let Some((path, _lease)) = Installations::new(home).manager_and_lease()? else {
    return Ok(false);
  };
  Ok(supports_development_layout(&path).await)
}

async fn supports_development_layout(path: &Path) -> bool {
  updater_output(path, "installation-layout-version")
    .await
    .ok()
    .flatten()
    .and_then(|output| String::from_utf8(output).ok())
    .and_then(|output| output.trim().parse::<u16>().ok())
    .is_some_and(|version| version >= DEVELOPMENT_LAYOUT_VERSION)
}

struct TemporaryManager(PathBuf);

impl Drop for TemporaryManager {
  fn drop(&mut self) {
    let _ = std::fs::remove_file(&self.0);
  }
}

/// Resolve a target updater for a verified managed archive before importing it.
///
/// # Errors
/// Reports invalid metadata, corrupt candidates or unavailable publications.
pub async fn updater_for_manifest(
  home: &Path,
  manifest: &ctl_core::bundles::Manifest,
) -> io::Result<Vec<u8>> {
  manifest.validate()?;
  let target = &manifest.target_triple;
  if let Some(bytes) = supplied_updater(home, manifest)? {
    return Ok(bytes);
  }
  if ctl_core::bundles::local_target(target)
    && let Some(path) = std::env::var_os("CTLUP_BIN")
  {
    return native_updater(Path::new(&path)).await;
  }
  if target == ctl_core::paths::native_target() {
    let executable = std::env::current_exe()?;
    let source = if updater_path(&executable) {
      executable.clone()
    } else {
      executable.with_file_name(format!("ctlup{}", std::env::consts::EXE_SUFFIX))
    };
    {
      match native_updater(&source).await {
        Ok(bytes) => return Ok(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
      }
    }
    if let Some((path, _lease)) =
      ctl_core::installations::Installations::new(home).manager_and_lease()?
    {
      return native_updater(&path).await;
    }
  }
  let configured = ["CTL_REMOTE_BUNDLES_DIR", "CTLUP_BUNDLES_DIR"]
    .into_iter()
    .filter_map(std::env::var_os)
    .map(PathBuf::from);
  let mut directories = Vec::new();
  if let Some(workspace) = crate::component_update::development_workspace() {
    directories.push(
      workspace
        .join("target/development-bundles/updaters")
        .join(target),
    );
    directories.push(workspace.join("apps/desktop/src-tauri/resources/agent-bundles"));
  }
  if let Some(parent) = std::env::current_exe()?.parent() {
    directories.push(parent.join("resources/agent-bundles"));
    directories.push(parent.join("../Resources/agent-bundles"));
  }
  for (directory, explicit) in configured
    .map(|path| (path, true))
    .chain(directories.into_iter().map(|path| (path, false)))
  {
    match crate::remote_bundle::published::read_updater(&directory, target) {
      Ok(updater) => {
        // An app or debug checkout may include an unrelated publication.
        // A sidecar explicitly provided by the caller must match.
        if !explicit && verify_supplied_identity(manifest, &updater.info).is_err() {
          continue;
        }
        remember_verified_updater(home, manifest, &updater)?;
        return Ok(updater.bytes);
      }
      Err(crate::remote_bundle::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
      Err(error) => return Err(io::Error::other(error)),
    }
  }
  let channel = match manifest.source {
    ctl_core::bundles::Source::Release
      if !manifest.components["ctl-agent"]
        .build
        .version
        .split('+')
        .next()
        .unwrap_or_default()
        .contains('-') =>
    {
      ctl_core::component_update::BundleChannel::Stable
    }
    ctl_core::bundles::Source::Ci | ctl_core::bundles::Source::Release => {
      ctl_core::component_update::BundleChannel::Nightly
    }
    ctl_core::bundles::Source::Local => super::default_channel(home)?,
  };
  let updater = crate::remote_bundle::published::download_updater_cached(
    channel,
    target,
    &ctl_core::paths::updater_directory_for_account(home).join("cache/updaters"),
  )
  .await
  .map_err(io::Error::other)?;
  remember_verified_updater(home, manifest, &updater)?;
  Ok(updater.bytes)
}

fn updater_path(path: &Path) -> bool {
  path
    .file_stem()
    .and_then(|name| name.to_str())
    .is_some_and(|name| name == "ctlup" || name.starts_with("ctlup-"))
}

pub(crate) fn remember_supplied_updater(
  home: &Path,
  bundle: &Bundle,
  directory: &Path,
) -> io::Result<Option<crate::remote_bundle::published::VerifiedUpdater>> {
  let target = &bundle.manifest.target_triple;
  // Native builds such as GNU Linux do not have publisher updater sidecars.
  // Their manager is resolved from the native executable during provisioning.
  if ctl_core::bundles::local_target(target) && !crate::remote_bundle::supported_target(target) {
    return Ok(None);
  }
  let updater = match crate::remote_bundle::published::read_updater(directory, target) {
    Ok(updater) => updater,
    Err(crate::remote_bundle::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
      return Ok(None);
    }
    Err(error) => return Err(io::Error::other(error)),
  };
  remember_verified_updater(home, &bundle.manifest, &updater)?;
  Ok(Some(updater))
}

pub(crate) fn remember_verified_updater(
  home: &Path,
  manifest: &ctl_core::bundles::Manifest,
  updater: &crate::remote_bundle::published::VerifiedUpdater,
) -> io::Result<()> {
  verify_supplied_identity(manifest, &updater.info)?;
  crate::remote_bundle::published::cache_verified_for_manifest(
    &ctl_core::paths::updater_directory_for_account(home).join("cache/updaters"),
    manifest,
    updater,
  )
  .map_err(io::Error::other)
}

fn supplied_updater(
  home: &Path,
  manifest: &ctl_core::bundles::Manifest,
) -> io::Result<Option<Vec<u8>>> {
  let Some(info) = supplied_updater_info(home, manifest)? else {
    return Ok(None);
  };
  crate::remote_bundle::published::read_cached_updater(
    &ctl_core::paths::updater_directory_for_account(home).join("cache/updaters"),
    &info,
  )
  .map(|updater| updater.map(|updater| updater.bytes))
  .map_err(io::Error::other)
}

pub(crate) fn supplied_updater_info(
  home: &Path,
  manifest: &ctl_core::bundles::Manifest,
) -> io::Result<Option<crate::remote_bundle::published::UpdaterInfo>> {
  let root = ctl_core::paths::updater_directory_for_account(home).join("cache/updaters");
  if !super::storage_exists(&root.join("records"))? {
    return Ok(None);
  }
  let metadata = match crate::components::read_input(
    &root
      .join("records")
      .join(format!("{}.json", manifest.bundle_id)),
    64 * 1024,
  ) {
    Ok(bytes) => bytes,
    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
    Err(error) => return Err(error),
  };
  let info =
    crate::remote_bundle::published::UpdaterInfo::parse(&metadata, &manifest.target_triple)
      .map_err(io::Error::other)?;
  verify_supplied_identity(manifest, &info)?;
  Ok(Some(info))
}

fn verify_supplied_identity(
  manifest: &ctl_core::bundles::Manifest,
  updater: &crate::remote_bundle::published::UpdaterInfo,
) -> io::Result<()> {
  let build = &manifest.components["ctl-agent"].build;
  if updater.target_triple != manifest.target_triple
    || updater.app_version != build.version
    || Some(updater.git_revision.as_str()) != build.source_revision.as_deref()
    || manifest
      .distribution_id
      .as_ref()
      .is_some_and(|id| *id != updater.bundle_id)
  {
    return Err(io::Error::new(
      io::ErrorKind::InvalidData,
      "supplied updater differs from the runtime bundle's publication",
    ));
  }
  Ok(())
}

async fn native_updater(path: &Path) -> io::Result<Vec<u8>> {
  verified_native_updater(path).await.map(|(bytes, _)| bytes)
}

async fn verified_native_updater(path: &Path) -> io::Result<(Vec<u8>, ComponentBuildInfo)> {
  let before = crate::components::read_input(path, ctl_core::bundles::MAX_FILE_BYTES)?;
  let info = ctl_core::executable::inspect(path).await?;
  if !info.is_valid() {
    return Err(io::Error::other("invalid ctlup component metadata"));
  }
  verify_updater_name(path).await?;
  if before != crate::components::read_input(path, ctl_core::bundles::MAX_FILE_BYTES)? {
    return Err(io::Error::other("ctlup changed while preparing deployment"));
  }
  Ok((before, info.build))
}

async fn verify_updater_name(path: &Path) -> io::Result<()> {
  if updater_output(path, "--version")
    .await?
    .is_none_or(|stdout| !stdout.starts_with(b"ctlup "))
  {
    return Err(io::Error::other("selected updater executable is not ctlup"));
  }
  Ok(())
}

async fn updater_output(path: &Path, argument: &str) -> io::Result<Option<Vec<u8>>> {
  use std::process::Stdio;
  let mut child = ctl_core::process::background_command(path)
    .arg(argument)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true)
    .spawn()?;
  let stdout = child
    .stdout
    .take()
    .ok_or_else(|| io::Error::other("missing updater version output"))?;
  let stderr = child
    .stderr
    .take()
    .ok_or_else(|| io::Error::other("missing updater version diagnostics"))?;
  let (status, stdout, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
    tokio::try_join!(child.wait(), read_version(stdout), read_version(stderr))
  })
  .await
  .map_err(|_| {
    io::Error::new(
      io::ErrorKind::TimedOut,
      "updater version inspection timed out",
    )
  })??;
  Ok(status.success().then_some(stdout))
}

async fn read_version(reader: impl tokio::io::AsyncRead + Unpin) -> io::Result<Vec<u8>> {
  use tokio::io::AsyncReadExt as _;
  let mut bytes = Vec::new();
  reader.take(4097).read_to_end(&mut bytes).await?;
  if bytes.len() > 4096 {
    return Err(io::Error::other(
      "updater version output exceeds its size limit",
    ));
  }
  Ok(bytes)
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;
  use sha2::{Digest as _, Sha256};
  use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

  #[test]
  fn native_builds_without_publisher_updaters_can_be_imported() {
    let root = super::super::TemporaryDirectory::new("native-updater").unwrap();
    let fixture =
      crate::remote_bundle::compatibility::tests::Fixture::new("0.1.0", &"a".repeat(40))
        .with_clients();
    let target = ctl_core::paths::native_target();
    let components = serde_json::from_value(fixture.inner["components"].clone()).unwrap();
    let manifest = ctl_core::bundles::Manifest::new(
      target,
      ctl_core::bundles::Source::Local,
      components,
      &fixture.files,
    )
    .unwrap();
    let bundle = ctl_core::bundles::Store::cache(&root.0)
      .publish(&manifest, &fixture.files)
      .unwrap();
    let _ = remember_supplied_updater(&root.0, &bundle, &root.0).unwrap();
    assert!(supplied_updater(&root.0, &manifest).unwrap().is_none());
    assert!(!root.0.join(".tokn/ctl/ctlup/cache/updaters").exists());

    // Explicit publisher lookups still reject GNU targets, even without files.
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
      assert!(matches!(
        crate::remote_bundle::published::read_updater(&root.0, target),
        Err(crate::remote_bundle::Error::UnsupportedTarget(_))
      ));
    }
  }

  #[tokio::test]
  async fn a_runtime_cli_with_valid_metadata_is_not_accepted_as_the_updater() {
    let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let root = std::env::temp_dir().join(format!("ctlup-identity-test-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
      .mode(0o700)
      .create(&root)
      .unwrap();
    let path = root.join("candidate");
    let fixture =
      crate::remote_bundle::compatibility::tests::Fixture::new("0.1.0", &"a".repeat(40))
        .with_clients();
    let info = &fixture.outer["targets"]["aarch64-apple-darwin"]["components"]["ctl"];
    for name in ["ctl", "ctlup"] {
      let script = format!(
        "#!/bin/sh\ncase \"$1\" in --component-info) cat <<'METADATA'\n{info}\nMETADATA\n;; --version) printf '{name} 0.1.0\\n';; *) exit 1;; esac\n"
      );
      std::fs::write(&path, &script).unwrap();
      std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
      let result = native_updater(&path).await;
      if name == "ctl" {
        assert!(result.unwrap_err().to_string().contains("not ctlup"));
      } else {
        assert_eq!(result.unwrap(), script.as_bytes());
      }
    }
    std::fs::remove_dir_all(root).unwrap();
  }

  #[tokio::test]
  async fn older_bundle_manager_does_not_replace_a_checkout_aware_manager() {
    let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let home = super::super::TemporaryDirectory::new("updater-layout").unwrap();
    let fixture =
      crate::remote_bundle::compatibility::tests::Fixture::new("0.1.0", &"a".repeat(40))
        .with_clients();
    let metadata = &fixture.outer["targets"]["aarch64-apple-darwin"]["components"]["ctl"];
    let manager = |version: Option<u16>, marker: &str| {
      let probe = version
        .map(|version| format!("installation-layout-version) printf '{version}\\n';;"))
        .unwrap_or_default();
      format!(
        "#!/bin/sh\n# {marker}\ncase \"$1\" in --component-info) cat <<'METADATA'\n{metadata}\nMETADATA\n;; --version) printf 'ctlup 0.1.0\\n';; {probe} *) exit 1;; esac\n"
      )
      .into_bytes()
    };
    let old = manager(None, "older publication");
    let capable = manager(Some(DEVELOPMENT_LAYOUT_VERSION), "development build");
    let next = manager(Some(DEVELOPMENT_LAYOUT_VERSION), "new publication");
    let store = Installations::new(&home.0);
    for (candidate, expected, retain_existing) in [
      (&capable, &capable, false),
      (&old, &capable, false),
      (&next, &capable, true),
      (&next, &next, false),
    ] {
      provision_manager_candidate(&home.0, candidate.clone(), None, false, retain_existing)
        .await
        .unwrap();
      let (installed, _lease) = store.manager_and_lease().unwrap().unwrap();
      assert_eq!(&std::fs::read(&installed).unwrap(), expected);
    }
  }

  #[cfg(target_os = "macos")]
  #[tokio::test]
  async fn local_runtime_signing_keeps_a_capable_manager_and_refreshes_an_older_launcher() {
    let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let home = super::super::TemporaryDirectory::new("updater-signing").unwrap();
    let fixture =
      crate::remote_bundle::compatibility::tests::Fixture::new("0.1.0", &"a".repeat(40))
        .with_clients();
    let metadata = &fixture.outer["targets"]["aarch64-apple-darwin"]["components"]["ctl"];
    let manager = |capability: &str| {
      format!(
        "#!/bin/sh\ncase \"$1\" in --component-info) cat <<'METADATA'\n{metadata}\nMETADATA\n;; --version) printf 'ctlup 0.1.0\\n';; installation-layout-version) printf '{DEVELOPMENT_LAYOUT_VERSION}\\n';; {capability} *) exit 1;; esac\n"
      )
      .into_bytes()
    };
    let old = manager("");
    let capable = manager("macos-runtime-signing-version) printf '1\\n';;");
    let store = Installations::new(&home.0);
    let launcher = store.root().join("bin/.ctl-launcher");

    provision_manager_bytes(&home.0, old.clone(), None)
      .await
      .unwrap();
    assert_eq!(std::fs::read(&launcher).unwrap(), old);
    for candidate in [capable.clone(), old] {
      provision_manager_candidate(&home.0, candidate, None, true, false)
        .await
        .unwrap();
      let (installed, _lease) = store.manager_and_lease().unwrap().unwrap();
      assert_eq!(std::fs::read(installed).unwrap(), capable);
      assert_eq!(std::fs::read(&launcher).unwrap(), capable);
    }
  }

  #[tokio::test]
  async fn shared_local_provisioning_checks_the_staged_manager_before_replacing_it() {
    let _process_guard = ctl_core::test_fixtures::ProcessGuard::acquire().await;
    let home = super::super::TemporaryDirectory::new("updater-provision").unwrap();
    let root = home.0.clone();
    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
      ("macos", "aarch64") => "aarch64-apple-darwin",
      ("macos", _) => "x86_64-apple-darwin",
      (_, "aarch64") => "aarch64-unknown-linux-musl",
      _ => "x86_64-unknown-linux-musl",
    };
    let fixture =
      crate::remote_bundle::compatibility::tests::Fixture::new("0.1.0", &"a".repeat(40))
        .with_clients();
    let components =
      serde_json::from_value(fixture.outer["targets"][target]["components"].clone()).unwrap();
    let manifest = ctl_core::bundles::Manifest::new(
      target,
      ctl_core::bundles::Source::Ci,
      components,
      &fixture.files,
    )
    .unwrap();
    let bundle = ctl_core::bundles::Store::cache(&root)
      .publish(&manifest, &fixture.files)
      .unwrap();
    let provided = root.join("provided");
    std::fs::DirBuilder::new()
      .mode(0o700)
      .create(&provided)
      .unwrap();
    let metadata = &fixture.outer["targets"][target]["components"]["ctl"];
    let binary = format!("ctlup-0.1.0-dev.{}-{target}", "a".repeat(12));
    let origin = CatalogOrigin {
      channel: "nightly".into(),
      publication_id: Some(format!("0.1.0-dev.{}", "a".repeat(12))),
      built_at: Some("2026-11-21T08:15:25Z".into()),
    };
    let mut previous = Vec::new();
    for (name, fingerprint, label) in [
      ("ctlup", None, "nightly-20261121T081525Z-v0.1.0-aaaaaaa"),
      ("ctlup", Some("b".repeat(64)), "provided-"),
      ("ctl", None, ""),
    ] {
      let mut reported = metadata.clone();
      if let Some(fingerprint) = fingerprint {
        reported["build"]["source_fingerprint"] = fingerprint.into();
      }
      let script = format!(
        "#!/bin/sh\ncase \"$1\" in --component-info) cat <<'METADATA'\n{reported}\nMETADATA\n;; --version) printf '{name} 0.1.0\\n';; installation-layout-version) printf '{DEVELOPMENT_LAYOUT_VERSION}\\n';; *) exit 1;; esac\n"
      );
      std::fs::write(provided.join(&binary), &script).unwrap();
      let info = serde_json::json!({
        "schema_version": 1, "app_version": "0.1.0", "bundle_id": format!("0.1.0-dev.{}", "a".repeat(12)),
        "git_revision": "a".repeat(40), "target_triple": target, "binary": binary,
        "sha256": hex::encode(Sha256::digest(script.as_bytes())), "size": script.len(),
      });
      std::fs::write(
        provided.join(format!("ctlup-{target}.json")),
        serde_json::to_vec(&info).unwrap(),
      )
      .unwrap();
      let _ = remember_supplied_updater(&root, &bundle, &provided).unwrap();
      let outcome = provision_manager_with_origin(&root, &bundle, Some(&origin)).await;
      if name == "ctlup" {
        outcome.unwrap();
        let (installed, _lease) = Installations::new(&root)
          .manager_and_lease()
          .unwrap()
          .unwrap();
        let installed_build = installed.parent().unwrap();
        assert_eq!(
          installed_build.parent().unwrap(),
          Installations::new(&root)
            .updater_root()
            .join("store/updater")
        );
        let installed_name = installed_build.file_name().unwrap().to_str().unwrap();
        assert!(installed_name.starts_with(label), "{installed_name}");
        previous = std::fs::read(&installed).unwrap();
        assert_eq!(previous, script.as_bytes());
        assert!(
          !std::fs::symlink_metadata(&installed)
            .unwrap()
            .file_type()
            .is_symlink()
        );
      } else {
        assert!(outcome.unwrap_err().to_string().contains("not ctlup"));
        let (installed, _lease) = Installations::new(&root)
          .manager_and_lease()
          .unwrap()
          .unwrap();
        assert_eq!(std::fs::read(installed).unwrap(), previous);
      }
    }
  }
}
