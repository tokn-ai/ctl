use super::sign::SigningMode;
use ctl_client::cli::Channel;
use ctl_client::remote_bundle::desktop::{self, DesktopRelease, DesktopSigning, DesktopTarget};
use ctl_client::remote_bundle::published;
use ctl_core::component_update::BundleChannel;
use ctl_core::installations::{
  CatalogOrigin, DESKTOP_OBJECT_PATH_LAYOUT_VERSION, DesktopSelection, DesktopSource, Installations,
};
use ctl_core::installed_build_name;
use ctl_core::private_fs;
use serde::{Deserialize, Serialize};
use std::{
  collections::BTreeSet,
  fs::File,
  io::{self, Read as _, Write as _},
  path::{Path, PathBuf},
};

mod activation;
pub(super) use activation::{recover_default_desktop, with_default_desktop};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub(super) mod macos;
#[cfg(target_os = "macos")]
mod signing;
#[cfg(target_os = "macos")]
pub(super) use signing::sign_cached;
#[cfg(any(windows, test))]
mod portable;
#[cfg(windows)]
mod shortcut;

const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

pub(super) async fn install(
  home: &Path,
  channel: Option<Channel>,
  release: Option<&str>,
  pr: Option<u64>,
  from: Option<&Path>,
  signing: Option<SigningMode>,
  json: bool,
) -> io::Result<()> {
  let work = activation::Workspace::begin(home)?;
  let target = DesktopTarget::native()?;
  let default = if channel.is_none() && release.is_none() && pr.is_none() && from.is_none() {
    work.installations().default_selection()?.selector
  } else {
    None
  };
  let (package, source) = if let Some(path) = from {
    let metadata = DesktopMetadata::provided(target);
    (
      prepare_supplied(&work, path, metadata)?,
      DesktopSource::Provided,
    )
  } else if let Some(number) = pr {
    let release = desktop::pull_request(number, target, work.staging()).await?;
    (
      prepare_published(&work, release, target, None).await?,
      DesktopSource::PullRequest { number },
    )
  } else if let Some(publication_id) = release {
    prepare_release(&work, target, publication_id).await?
  } else if let Some(selector) = default
    .as_deref()
    .filter(|value| parse_channel(value).is_err())
  {
    if let Some(retained) = work.cached_default(selector)? {
      retained
    } else {
      prepare_release(&work, target, selector).await.map_err(|error| {
        io::Error::new(error.kind(), format!(
          "could not find the desktop for the default {selector} ({error}). Use --release or --from to install a matching desktop build."
        ))
      })?
    }
  } else {
    let channel = channel
      .map(Into::into)
      .or_else(|| {
        default
          .as_deref()
          .and_then(|value| parse_channel(value).ok())
      })
      .unwrap_or_else(BundleChannel::configured_default);
    let release = desktop::latest(channel, target, work.staging()).await?;
    (
      prepare_published(&work, release, target, Some(channel)).await?,
      DesktopSource::Channel {
        channel: channel.name().to_owned(),
      },
    )
  };
  let is_retained_supplied = default
    .as_deref()
    .is_some_and(|selector| parse_channel(selector).is_err())
    && package.metadata.signing == Signing::Provided;
  let mode = signing
    .or(package.metadata.signing_mode)
    .unwrap_or_default();
  let package = if is_retained_supplied && signing.is_none() {
    package
  } else {
    prepare_signing(home, &work, package, mode, !json).await?
  };
  publish_app(&work, &package, source, DesktopOperation::Install, json)
}

async fn prepare_release(
  work: &activation::Workspace,
  target: DesktopTarget,
  publication_id: &str,
) -> io::Result<(CachedPackage, DesktopSource)> {
  let publication = published::view_retained_release(publication_id)
    .await
    .map_err(io::Error::other)?
    .release;
  let channel = publication.channel;
  let release = desktop::resolve(publication, target, work.staging()).await?;
  Ok((
    prepare_published(work, release, target, Some(channel)).await?,
    DesktopSource::Release {
      publication_id: publication_id.to_owned(),
    },
  ))
}

pub(super) async fn update(
  home: &Path,
  check: bool,
  signing: Option<SigningMode>,
  json: bool,
) -> io::Result<()> {
  let installations = Installations::new(home);
  let Some(selected) = installations.desktop_selection()? else {
    if check {
      return report_inactive_check(app_status(home, None)?, CheckState::Uninstalled, json);
    }
    return Err(io::Error::new(
      io::ErrorKind::NotFound,
      "Run ctlup install app to install ctmux.",
    ));
  };
  let work = (!check)
    .then(|| activation::Workspace::begin(home))
    .transpose()?;
  if let Some(work) = &work
    && work.installations().desktop_selection()?.as_ref() != Some(&selected)
  {
    return Err(invalid(
      "the desktop selection changed; retry the operation",
    ));
  }
  let installed = app_status(home, Some(selected.clone()))?;
  let mode = signing.or(installed.signing_mode).unwrap_or_default();
  let DesktopSource::Channel { channel } = &selected.source else {
    if let Some(work) = &work
      && (installed.missing
        || signing.is_some()
        || matches!(
          installed.signing,
          Some(Signing::Unsigned | Signing::Provisioned)
        ))
    {
      return ensure_selected(home, work, &selected, mode, json).await;
    }
    let state = if installed.missing {
      CheckState::Missing
    } else {
      CheckState::Pinned
    };
    return report_inactive_check(installed, state, json);
  };
  let channel = parse_channel(channel)?;
  let target = DesktopTarget::native()?;
  if check {
    return check_updates(home, selected, target, channel, json).await;
  }
  let work = work.expect("updating acquires a desktop workspace");
  let release = desktop::latest(channel, target, work.staging()).await?;
  let package = prepare_published(&work, release, target, Some(channel)).await?;
  let package = prepare_signing(home, &work, package, mode, !json).await?;
  let source = selected.source.clone();
  publish_app(
    &work,
    &package,
    source,
    DesktopOperation::Update(&selected),
    json,
  )
}

fn report_inactive_check(installed: AppStatus, state: CheckState, json: bool) -> io::Result<()> {
  if json {
    return report_json(&UpdateCheck {
      installed,
      latest_bundle_id: None,
      publication_id: None,
      state,
    });
  }
  report_status(installed, false)?;
  if matches!(state, CheckState::Pinned) {
    println!("Install another build, then use ctlup default to switch.");
  }
  Ok(())
}

pub(super) fn status(home: &Path, json: bool) -> io::Result<()> {
  report_status(
    app_status(home, Installations::new(home).desktop_selection()?)?,
    json,
  )
}

pub(super) fn with_current_launch_entry<T>(
  home: &Path,
  operation: impl FnOnce(&BTreeSet<String>) -> io::Result<T>,
) -> io::Result<T> {
  if !activation::has_desktop_storage(home)? {
    return operation(&BTreeSet::new());
  }
  let work = activation::Workspace::begin(home)?;
  let before = work.installations().desktop_selection()?;
  if let Some(selection) = before.as_ref() {
    work.refresh(selection)?;
  }
  let result = operation(&work.retained_channel_heads()?)?;
  let after = work.installations().desktop_selection()?;
  if before.is_some() && after.is_none() {
    work.clear_launch_entry()?;
  }
  work.prune_downloads(after.as_ref())?;
  Ok(result)
}

pub(super) async fn install_development(
  home: &Path,
  workspace: &Path,
  signing: ctl_client::development::DesktopHelperSigning<'_>,
  json: bool,
) -> io::Result<()> {
  let work = activation::Workspace::begin(home)?;
  eprintln!("Building the ctmux desktop app from local source…");
  let built =
    ctl_client::development::build_desktop(workspace, &work.staging().join("local-build"), signing)
      .await?;
  let mut metadata = DesktopMetadata::provided(DesktopTarget::native()?);
  metadata.app_version = Some(built.app_version);
  metadata.bundle_id = Some(built.bundle_id);
  let mut package = prepare_supplied(&work, &built.archive, metadata)?;
  package.naming = DesktopNaming {
    installation_layout_version: built.installation_layout_version,
    source_revision: built.source_revision,
    built_at: built.built_at,
  };
  publish_app(
    &work,
    &package,
    DesktopSource::Checkout,
    DesktopOperation::Install,
    json,
  )
}

async fn ensure_selected(
  home: &Path,
  work: &activation::Workspace,
  selected: &DesktopSelection,
  mode: SigningMode,
  json: bool,
) -> io::Result<()> {
  let digest = Digest::parse(&selected.content_id)?;
  // Detect an active selection changed by another updater before refreshing
  // the projection or repairing its payload.
  if work.installations().desktop_selection()?.as_ref() != Some(selected) {
    return Err(io::Error::other(
      "the desktop selection changed; retry the operation",
    ));
  }
  let cached = work.cached(&digest)?;
  let Some(cached) = cached else {
    let payload = work.existing(&digest)?.ok_or_else(|| {
      io::Error::new(io::ErrorKind::NotFound, "The desktop payload and its verified archive are missing. Select a source with ctlup install app.")
    })?;
    let metadata = activation::read_metadata(
      payload
        .parent()
        .expect("managed desktop object has a parent"),
      &digest,
    )?;
    work.refresh(selected)?;
    return report_activation(
      work.destination(),
      &metadata,
      Action::AlreadyInstalled,
      json,
    );
  };
  let package = if cached.metadata.signing == Signing::Provided && mode == SigningMode::DeveloperId
  {
    cached
  } else {
    prepare_signing(home, work, cached, mode, !json).await?
  };
  publish_app(
    work,
    &package,
    selected.source.clone(),
    DesktopOperation::Update(selected),
    json,
  )
}

#[derive(Clone, Copy)]
enum DesktopOperation<'a> {
  Install,
  Update(&'a DesktopSelection),
}

fn publish_app(
  work: &activation::Workspace,
  package: &CachedPackage,
  source: DesktopSource,
  operation: DesktopOperation<'_>,
  json: bool,
) -> io::Result<()> {
  if package_digest(&package.archive)? != package.metadata.content_id {
    return Err(invalid(
      "desktop archive checksum does not match its selected content ID",
    ));
  }
  let prepared = prepare_payload(work.staging(), package)?;
  let label = package.naming.label(&source, &prepared.metadata);
  work.cache_archive(&CachedPackage {
    metadata: prepared.metadata.clone(),
    archive: package.archive.clone(),
    naming: DesktopNaming::default(),
  })?;
  let selected = DesktopSelection {
    content_id: package.metadata.content_id.0.clone(),
    source,
  };
  let (action, destination) = match operation {
    DesktopOperation::Install => {
      let installed = work.install(&prepared, &selected, label.as_deref())?;
      let action = if installed.activated {
        Action::Installed
      } else if work
        .installations()
        .desktop_selection()?
        .as_ref()
        .is_some_and(|item| item.content_id == selected.content_id)
      {
        Action::AlreadyInstalled
      } else {
        Action::Retained
      };
      let path = if matches!(action, Action::Retained) {
        installed.payload
      } else {
        work.destination().to_owned()
      };
      (action, path)
    }
    DesktopOperation::Update(current) => {
      let reused = work.activate(&prepared, Some(current), &selected, label.as_deref())?;
      let action = if current == &selected && reused {
        Action::AlreadyInstalled
      } else {
        Action::Updated
      };
      (action, work.destination().to_owned())
    }
  };
  work.remember_package(
    &prepared.metadata,
    matches!(selected.source, DesktopSource::Channel { .. }),
  )?;
  report_activation(&destination, &prepared.metadata, action, json)
}

async fn check_updates(
  home: &Path,
  selected: DesktopSelection,
  target: DesktopTarget,
  channel: BundleChannel,
  json: bool,
) -> io::Result<()> {
  let current = app_status(home, Some(selected))?;
  let publication = published::view_release(channel, None)
    .await
    .map_err(io::Error::other)?
    .release;
  let newest = publication.bundle_id.clone();
  let publication_id = publication.publication_id.clone();
  let state = if channel == BundleChannel::Nightly {
    if !current.missing && current.publication_id.as_deref() == Some(publication_id.as_str()) {
      CheckState::Current
    } else if desktop::nightly_available(&publication, target).await? {
      CheckState::UpdateAvailable
    } else {
      CheckState::Unavailable
    }
  } else {
    match desktop::stable_descriptor(publication, target).await {
      Ok(release)
        if !current.missing
          && current.source_content_id.as_deref() == Some(release.content_id()) =>
      {
        CheckState::Current
      }
      Ok(_) => CheckState::UpdateAvailable,
      Err(error) if error.kind() == io::ErrorKind::NotFound => CheckState::Unavailable,
      Err(error) => return Err(error),
    }
  };
  if json {
    return report_json(&UpdateCheck {
      installed: current,
      latest_bundle_id: Some(newest),
      publication_id: Some(publication_id),
      state,
    });
  }
  match state {
    CheckState::Current => println!("ctmux is up to date on {}.", channel.name()),
    CheckState::UpdateAvailable => println!("ctmux {newest} is available on {}.", channel.name()),
    _ => println!(
      "The latest {} desktop package is unavailable for this platform.",
      channel.name()
    ),
  }
  Ok(())
}

#[derive(Serialize)]
struct UpdateCheck {
  installed: AppStatus,
  latest_bundle_id: Option<String>,
  publication_id: Option<String>,
  state: CheckState,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum CheckState {
  Uninstalled,
  Pinned,
  Missing,
  Current,
  UpdateAvailable,
  Unavailable,
}

#[derive(Serialize)]
struct AppStatus {
  content_id: Option<String>,
  #[serde(skip)]
  source_content_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  signing: Option<Signing>,
  #[serde(skip)]
  signing_mode: Option<SigningMode>,
  bundle_id: Option<String>,
  #[serde(skip)]
  app_version: Option<String>,
  publication_id: Option<String>,
  source: Option<DesktopSource>,
  payload: Option<PathBuf>,
  launch_entry: PathBuf,
  missing: bool,
}

fn app_status(home: &Path, selected: Option<DesktopSelection>) -> io::Result<AppStatus> {
  let launch_entry = app_destination(home)?;
  let Some(selected) = selected else {
    return Ok(AppStatus {
      content_id: None,
      source_content_id: None,
      signing: None,
      signing_mode: None,
      bundle_id: None,
      app_version: None,
      publication_id: None,
      source: None,
      payload: None,
      launch_entry,
      missing: false,
    });
  };
  let digest = Digest::parse(&selected.content_id)?;
  let paths = Installations::new(home);
  let store = paths.updater_root();
  let payload = activation::status_payload(&paths, &digest)?;
  let missing = payload.is_none();
  let metadata = if let Some(payload) = payload.as_ref() {
    let object = payload
      .parent()
      .ok_or_else(|| invalid("managed desktop payload has no parent"))?;
    Some(activation::read_metadata(object, &digest)?)
  } else {
    activation::cached_metadata(&store, &digest)?
  };
  let source_content_id = metadata
    .as_ref()
    .and_then(|metadata| metadata.signed_from.as_ref())
    .map_or_else(|| selected.content_id.clone(), |digest| digest.0.clone());
  let signing = metadata
    .as_ref()
    .and_then(|metadata| cfg!(target_os = "macos").then_some(metadata.signing));
  let signing_mode = metadata.as_ref().and_then(|metadata| metadata.signing_mode);
  let (bundle_id, app_version, publication_id) = metadata
    .map(|metadata| {
      (
        metadata.bundle_id,
        metadata.app_version,
        metadata.publication_id,
      )
    })
    .unwrap_or_default();
  Ok(AppStatus {
    content_id: Some(selected.content_id),
    source_content_id: Some(source_content_id),
    signing,
    signing_mode,
    bundle_id,
    app_version,
    publication_id,
    source: Some(selected.source),
    payload,
    launch_entry,
    missing,
  })
}

#[derive(Serialize)]
pub(super) struct DesktopDefault {
  pub(super) content_id: String,
  pub(super) source: DesktopSource,
  pub(super) version: Option<String>,
  pub(super) bundle_id: Option<String>,
  pub(super) publication_id: Option<String>,
  pub(super) missing: bool,
}

pub(super) fn default_display(
  home: &Path,
  selected: Option<DesktopSelection>,
) -> io::Result<Option<DesktopDefault>> {
  let Some(selected) = selected else {
    return Ok(None);
  };
  let content_id = selected.content_id.clone();
  let source = selected.source.clone();
  let status = app_status(home, Some(selected))?;
  Ok(Some(DesktopDefault {
    content_id,
    source,
    version: status.app_version,
    bundle_id: status.bundle_id,
    publication_id: status.publication_id,
    missing: status.missing,
  }))
}

fn report_status(status: AppStatus, json: bool) -> io::Result<()> {
  if json {
    return report_json(&status);
  }
  let Some(content_id) = status.content_id else {
    println!("The ctmux desktop app is not installed.");
    return Ok(());
  };
  let build = status.bundle_id.as_deref().unwrap_or(&content_id);
  if status.missing {
    println!("ctmux {build} (missing)");
  } else {
    println!("ctmux {build} at {}.", status.launch_entry.display());
  }
  #[cfg(target_os = "macos")]
  match status.signing {
    Some(Signing::Provisioned) => println!("Signing: provisioned for this Mac."),
    Some(Signing::AdHoc) => println!("Signing: ad hoc."),
    Some(Signing::Signed) => println!("Signing: notarized Developer ID."),
    Some(Signing::Unsigned) => println!("Signing: unsigned."),
    _ => {}
  }
  if let Some(source) = status.source {
    match source {
      DesktopSource::Channel { channel } => println!("Tracking {channel}."),
      DesktopSource::Release { publication_id } => println!("Pinned to release {publication_id}."),
      DesktopSource::PullRequest { number } => println!("Pinned to PR #{number}."),
      DesktopSource::Provided => println!("Installed from a supplied archive."),
      DesktopSource::Checkout => println!("Built from a checkout."),
    }
  }
  Ok(())
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(transparent)]
struct Digest(String);

impl Digest {
  fn parse(value: &str) -> io::Result<Self> {
    if value.len() == 64
      && value
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
      return Ok(Self(value.to_owned()));
    }
    Err(invalid("invalid desktop package content ID"))
  }

  fn as_str(&self) -> &str {
    &self.0
  }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopMetadata {
  schema_version: u16,
  content_id: Digest,
  bundle_id: Option<String>,
  app_version: Option<String>,
  publication_id: Option<String>,
  target_triple: String,
  signing: Signing,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  signing_mode: Option<SigningMode>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  provenance: Option<DesktopProvenance>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  signed_from: Option<Digest>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopProvenance {
  channel: Option<BundleChannel>,
  source_revision: String,
  installation_layout_version: Option<u16>,
  built_at: Option<String>,
}

impl DesktopMetadata {
  fn provided(target: DesktopTarget) -> Self {
    Self {
      schema_version: 1,
      content_id: Digest(String::new()),
      bundle_id: None,
      app_version: None,
      publication_id: None,
      target_triple: target.triple().to_owned(),
      signing: Signing::Provided,
      signing_mode: None,
      provenance: None,
      signed_from: None,
    }
  }

  fn validate(&self, digest: &Digest) -> io::Result<()> {
    if self.schema_version != 1
      || self.content_id != *digest
      || self.target_triple != DesktopTarget::native()?.triple()
      || [&self.bundle_id, &self.app_version, &self.publication_id]
        .into_iter()
        .flatten()
        .any(|value| value.is_empty() || value.len() > 256 || value.chars().any(char::is_control))
    {
      return Err(invalid(
        "desktop package metadata does not match the stored object",
      ));
    }
    if let Some(source) = &self.signed_from
      && (Digest::parse(source.as_str()).is_err()
        || source == digest
        || !matches!(
          self.signing,
          Signing::Signed | Signing::Provisioned | Signing::AdHoc
        ))
    {
      return Err(invalid(
        "invalid unsigned source for the signed desktop package",
      ));
    }
    Ok(())
  }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Signing {
  Signed,
  Unsigned,
  Provisioned,
  AdHoc,
  NotApplicable,
  Provided,
}

impl From<DesktopSigning> for Signing {
  fn from(value: DesktopSigning) -> Self {
    match value {
      DesktopSigning::Signed => Self::Signed,
      DesktopSigning::Unsigned => Self::Unsigned,
      DesktopSigning::NotApplicable => Self::NotApplicable,
    }
  }
}

struct CachedPackage {
  archive: PathBuf,
  metadata: DesktopMetadata,
  naming: DesktopNaming,
}

#[derive(Default)]
struct DesktopNaming {
  installation_layout_version: Option<u16>,
  source_revision: Option<String>,
  built_at: Option<String>,
}

impl DesktopNaming {
  fn label(&self, source: &DesktopSource, metadata: &DesktopMetadata) -> Option<String> {
    if self.installation_layout_version? < DESKTOP_OBJECT_PATH_LAYOUT_VERSION {
      return None;
    }
    let channel = match source {
      DesktopSource::Channel { channel } => channel.clone(),
      DesktopSource::Release { .. } => "release".to_owned(),
      DesktopSource::PullRequest { number } => format!("pr-{number}"),
      DesktopSource::Provided => "provided".to_owned(),
      DesktopSource::Checkout => "local".to_owned(),
    };
    let origin = CatalogOrigin {
      channel,
      publication_id: metadata.publication_id.clone(),
      built_at: self.built_at.clone(),
    };
    Some(installed_build_name::label_from_version(
      metadata.app_version.as_deref().unwrap_or("unknown"),
      self.source_revision.as_deref(),
      Some(&origin),
      metadata.content_id.as_str(),
    ))
  }
}

struct DesktopPayload {
  path: PathBuf,
  metadata: DesktopMetadata,
}

async fn prepare_published(
  work: &activation::Workspace,
  release: DesktopRelease,
  target: DesktopTarget,
  channel: Option<BundleChannel>,
) -> io::Result<CachedPackage> {
  let signing = release.signing();
  let signing_note = if signing == DesktopSigning::Unsigned {
    " (unsigned macOS release)"
  } else {
    ""
  };
  let digest = Digest::parse(release.content_id())?;
  let cached = work.cached(&digest)?;
  let verified = match cached
    .as_ref()
    .map(|package| release.matches(&package.archive))
    .transpose()
  {
    Ok(matches) => matches == Some(true),
    Err(error) if error.kind() == io::ErrorKind::NotFound => false,
    Err(error) => return Err(error),
  };
  let archive = if let Some(cached) = cached.filter(|_| verified) {
    cached.archive
  } else {
    eprintln!("Downloading ctmux {}{signing_note}…", release.bundle_id);
    let archive = work.staging().join(release.asset_name());
    release.download(&archive).await?;
    archive
  };
  let installation_layout_version = release.installation_layout_version();
  let provenance = DesktopProvenance {
    channel,
    source_revision: release.source_revision,
    installation_layout_version,
    built_at: release.built_at,
  };
  let package = CachedPackage {
    archive,
    naming: DesktopNaming {
      installation_layout_version,
      source_revision: Some(provenance.source_revision.clone()),
      built_at: provenance.built_at.clone(),
    },
    metadata: DesktopMetadata {
      content_id: digest,
      app_version: Some(release.app_version),
      bundle_id: Some(release.bundle_id),
      publication_id: release.publication_id,
      signing: signing.into(),
      provenance: Some(provenance),
      ..DesktopMetadata::provided(target)
    },
  };
  Ok(package)
}

#[cfg(target_os = "macos")]
use signing::prepare_signing;

#[cfg(not(target_os = "macos"))]
fn prepare_signing(
  _: &Path,
  _: &activation::Workspace,
  package: CachedPackage,
  _: SigningMode,
  _: bool,
) -> std::future::Ready<io::Result<CachedPackage>> {
  std::future::ready(Ok(package))
}

fn prepare_supplied(
  work: &activation::Workspace,
  path: &Path,
  mut metadata: DesktopMetadata,
) -> io::Result<CachedPackage> {
  let archive = work.staging().join("provided-package");
  copy_package(path, &archive)?;
  metadata.content_id = package_digest(&archive)?;
  Ok(CachedPackage {
    archive,
    metadata,
    naming: DesktopNaming::default(),
  })
}

fn prepare_payload(staging: &Path, package: &CachedPackage) -> io::Result<DesktopPayload> {
  let metadata = package.metadata.clone();
  metadata.validate(&metadata.content_id)?;
  #[cfg(target_os = "macos")]
  let (path, metadata) = {
    let mut metadata = metadata;
    let path = match metadata.signing {
      Signing::Provided => {
        macos::stage_provided(&package.archive, staging, metadata.app_version.as_deref())?
      }
      Signing::Signed | Signing::Unsigned => macos::stage(
        &package.archive,
        staging,
        metadata
          .app_version
          .as_deref()
          .ok_or_else(|| invalid("desktop metadata has no version"))?,
        if matches!(metadata.signing, Signing::Signed) {
          DesktopSigning::Signed
        } else {
          DesktopSigning::Unsigned
        },
      )?,
      Signing::Provisioned | Signing::AdHoc => {
        macos::stage_local(
          &package.archive,
          staging,
          metadata
            .app_version
            .as_deref()
            .ok_or_else(|| invalid("desktop metadata has no version"))?,
          if metadata.signing == Signing::Provisioned {
            SigningMode::Provision
          } else {
            SigningMode::AdHoc
          },
        )?
        .0
      }
      Signing::NotApplicable => return Err(invalid("macOS desktop package has no signing mode")),
    };
    if metadata.app_version.is_none() {
      metadata.app_version = Some(macos::installed_version(&path)?);
    }
    if metadata.bundle_id.is_none() {
      metadata.bundle_id.clone_from(&metadata.app_version);
    }
    (path, metadata)
  };
  #[cfg(target_os = "linux")]
  let path = {
    let destination = staging.join(payload_name());
    copy_package(&package.archive, &destination)?;
    linux::prepare(destination)?
  };
  #[cfg(windows)]
  let (path, metadata) = {
    let mut metadata = metadata;
    let path = portable::stage_package(
      &package.archive,
      staging,
      metadata.app_version.as_deref(),
      &metadata.target_triple,
    )?;
    if metadata.app_version.is_none() {
      metadata.app_version = Some(portable::manifest(&path)?.app_version);
    }
    if metadata.bundle_id.is_none() {
      metadata.bundle_id.clone_from(&metadata.app_version);
    }
    (path, metadata)
  };
  Ok(DesktopPayload { path, metadata })
}

fn open_package(path: &Path) -> io::Result<File> {
  let file = private_fs::options().read(true).open(path)?;
  let info = file.metadata()?;
  if !private_fs::is_owned_file(&info) || !(1..=MAX_PACKAGE_BYTES).contains(&info.len()) {
    return Err(invalid(
      "expected an owned desktop package within the size limit",
    ));
  }
  Ok(file)
}

fn copy_package(source: &Path, destination: &Path) -> io::Result<()> {
  let mut input = open_package(source)?.take(MAX_PACKAGE_BYTES + 1);
  let mut output = private_fs::options()
    .write(true)
    .create_new(true)
    .open(destination)?;
  if !(1..=MAX_PACKAGE_BYTES).contains(&io::copy(&mut input, &mut output)?) {
    return Err(invalid("desktop package exceeds the size limit"));
  }
  output.sync_all()
}

fn package_digest(path: &Path) -> io::Result<Digest> {
  let file = open_package(path)?.take(MAX_PACKAGE_BYTES + 1);
  let (bytes, digest) = ctl_core::bundles::sha256_reader(file)?;
  if !(1..=MAX_PACKAGE_BYTES).contains(&bytes) {
    return Err(invalid("desktop package exceeds the size limit"));
  }
  Ok(Digest(hex::encode(digest)))
}

fn payload_name() -> &'static str {
  #[cfg(target_os = "macos")]
  return macos::APP_NAME;
  #[cfg(target_os = "linux")]
  return "ctmux.AppImage";
  #[cfg(windows)]
  return "ctmux";
}

fn app_destination(home: &Path) -> io::Result<PathBuf> {
  let directory = ctl_client::desktop_storage::app_directory(home, false)?;
  let name = if cfg!(windows) {
    "ctmux.lnk"
  } else {
    payload_name()
  };
  Ok(directory.join(name))
}

fn payload_matches(installed: &Path, staged: &Path) -> io::Result<bool> {
  #[cfg(target_os = "macos")]
  return macos::matches(installed, staged);
  #[cfg(target_os = "linux")]
  return linux::matches(installed, staged);
  #[cfg(windows)]
  return portable::matches(installed, staged);
}

fn parse_channel(value: &str) -> io::Result<BundleChannel> {
  match value {
    "stable" => Ok(BundleChannel::Stable),
    "nightly" => Ok(BundleChannel::Nightly),
    _ => Err(invalid("invalid tracked desktop channel")),
  }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
  Installed,
  Updated,
  AlreadyInstalled,
  Retained,
}

#[derive(Serialize)]
struct InstalledApp<'a> {
  action: Action,
  bundle_id: Option<&'a str>,
  content_id: &'a str,
  destination: &'a Path,
}

fn report_activation(
  destination: &Path,
  metadata: &DesktopMetadata,
  action: Action,
  json: bool,
) -> io::Result<()> {
  if json {
    return report_json(&InstalledApp {
      action,
      bundle_id: metadata.bundle_id.as_deref(),
      content_id: metadata.content_id.as_str(),
      destination,
    });
  }
  let build = metadata
    .bundle_id
    .as_deref()
    .unwrap_or(metadata.content_id.as_str());
  let destination = destination.display();
  match action {
    Action::Installed => println!("Installed ctmux {build} at {destination}."),
    Action::Updated => println!("Updated ctmux {build} at {destination}."),
    Action::AlreadyInstalled => println!("ctmux {build} is already installed at {destination}."),
    Action::Retained => println!(
      "Installed ctmux {build} at {destination}. Use ctlup default to switch to its channel or version."
    ),
  }
  if metadata.signing == Signing::AdHoc {
    println!(
      "Ad hoc signing is for this Mac. An ad hoc ctld cannot access saved credentials or use Touch ID approval."
    );
  }
  Ok(())
}

fn report_json(value: &impl Serialize) -> io::Result<()> {
  let mut output = io::stdout().lock();
  serde_json::to_writer(&mut output, value).map_err(io::Error::other)?;
  writeln!(output)
}

fn invalid(message: &str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests;
