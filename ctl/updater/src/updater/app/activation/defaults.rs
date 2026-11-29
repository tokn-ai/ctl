use super::{
  CachedPackage, DesktopMetadata, DesktopSelection, Digest, LaunchEntry, Workspace,
  app_destination, existing_subdirectories, invalid, metadata, object_payload,
  read_installed_source, read_private_json,
};
use crate::updater::app::{DesktopSource, Signing, parse_channel};
use ctl_core::{
  component_update::BundleChannel,
  installations::{DefaultDesktopAction, Installations},
  installed_build_name, private_fs,
};
use std::{
  collections::BTreeSet,
  fs, io,
  path::{Path, PathBuf},
};

const PENDING_DESKTOP_DEFAULT: &str = "desktop-default-pending";

struct InstalledDesktop {
  metadata: DesktopMetadata,
  payload: PathBuf,
  source: Option<DesktopSource>,
}

impl InstalledDesktop {
  fn content_id(&self) -> &str {
    self.metadata.content_id.as_str()
  }

  fn source_id(&self) -> &Digest {
    self
      .metadata
      .signed_from
      .as_ref()
      .unwrap_or(&self.metadata.content_id)
  }

  fn version_match(&self, selector: &str) -> u8 {
    let label = self
      .payload
      .parent()
      .and_then(Path::file_name)
      .and_then(std::ffi::OsStr::to_str);
    version_match(&self.metadata, label, selector)
  }
}

fn version_match(metadata: &DesktopMetadata, label: Option<&str>, selector: &str) -> u8 {
  if metadata.content_id.as_str() == selector {
    return 3;
  }
  if metadata.publication_id.as_deref() == Some(selector)
    || label == Some(selector)
    || metadata
      .bundle_id
      .as_deref()
      .is_some_and(|id| version_matches(id, selector))
  {
    return 2;
  }
  u8::from(
    metadata
      .app_version
      .as_deref()
      .is_some_and(|version| version_matches(version, selector)),
  )
}

fn version_matches(left: &str, right: &str) -> bool {
  left.strip_prefix('v').unwrap_or(left) == right.strip_prefix('v').unwrap_or(right)
}

pub(super) fn initial_selector<'a>(
  metadata: &'a DesktopMetadata,
  source: &'a DesktopSource,
) -> &'a str {
  match source {
    DesktopSource::Channel { channel } => channel,
    DesktopSource::Release { publication_id } => publication_id,
    DesktopSource::PullRequest { .. } | DesktopSource::Checkout => metadata
      .bundle_id
      .as_deref()
      .unwrap_or(metadata.content_id.as_str()),
    DesktopSource::Provided => metadata.content_id.as_str(),
  }
}

pub(super) fn attached_source(
  selector: &str,
  metadata: &DesktopMetadata,
  source: &DesktopSource,
  label: Option<&str>,
) -> Option<DesktopSource> {
  if parse_channel(selector).is_ok() {
    return matches!(source, DesktopSource::Channel { channel } if channel == selector)
      .then(|| source.clone());
  }
  (version_match(metadata, label, selector) != 0).then(|| pin_source(metadata, Some(source)))
}

pub(in crate::updater::app) fn has_desktop_storage(home: &Path) -> io::Result<bool> {
  let installations = Installations::new(home);
  Ok(
    installations.desktop_selection()?.is_some()
      || existing_subdirectories(&installations.updater_root(), &["store", "desktop"])?.is_some()
      || metadata(&app_destination(home)?)?.is_some(),
  )
}

pub(in crate::updater) fn recover_default_desktop(home: &Path) -> io::Result<()> {
  if pending_default(&Installations::new(home))?.is_some() {
    Workspace::begin(home)?;
  }
  Ok(())
}

pub(in crate::updater) fn with_default_desktop<T>(
  home: &Path,
  selector: &str,
  operation: impl FnOnce(
    Option<&DesktopSelection>,
    Option<&DesktopSelection>,
    &mut dyn FnMut(DefaultDesktopAction) -> io::Result<()>,
  ) -> io::Result<T>,
) -> io::Result<T> {
  if !has_desktop_storage(home)? {
    return operation(None, None, &mut |_| Ok(()));
  }
  let work = Workspace::begin(home)?;
  let current = work.installations().desktop_selection()?;
  let channel = parse_channel(selector).ok();
  let installed = work.installed_desktops()?;
  // Preserve the verified recorded channel of the active pre-provenance desktop.
  work.remember_legacy_channel(current.as_ref(), &installed)?;
  let found = work.default_desktop(selector, channel, current.as_ref(), &installed)?;
  if found.is_none() && current.is_some() {
    return Err(io::Error::new(
      io::ErrorKind::NotFound,
      format!(
        "No retained desktop matches {selector}. Install its desktop build before switching."
      ),
    ));
  }
  let selected = found.map(|build| DesktopSelection {
    content_id: build.content_id().to_owned(),
    source: match channel {
      Some(channel) => DesktopSource::Channel {
        channel: channel.name().to_owned(),
      },
      None => pinned_source(build, current.as_ref()),
    },
  });
  let mut launch = SwitchLaunchEntry::prepare(&work, found.map(|build| build.payload.as_path()))?;
  let result = operation(current.as_ref(), selected.as_ref(), &mut |action| {
    launch.apply(action)
  });
  if result.is_ok() {
    launch.clear_pending()?;
  }
  result
}

fn pinned_source(build: &InstalledDesktop, current: Option<&DesktopSelection>) -> DesktopSource {
  if let Some(current) = current.filter(|current| current.content_id == build.content_id())
    && !matches!(current.source, DesktopSource::Channel { .. })
  {
    return current.source.clone();
  }
  pin_source(&build.metadata, build.source.as_ref())
}

fn pin_source(metadata: &DesktopMetadata, source: Option<&DesktopSource>) -> DesktopSource {
  if let Some(source) = source.filter(|source| !matches!(source, DesktopSource::Channel { .. })) {
    return source.clone();
  }
  metadata
    .publication_id
    .as_ref()
    .map_or(DesktopSource::Provided, |publication_id| {
      DesktopSource::Release {
        publication_id: publication_id.clone(),
      }
    })
}

impl Workspace {
  pub(in crate::updater::app) fn cached_default(
    &self,
    selector: &str,
  ) -> io::Result<Option<(CachedPackage, DesktopSource)>> {
    let current = self.installations().desktop_selection()?;
    let installed = self.installed_desktops()?;
    if let Some(build) = self.default_desktop(selector, None, current.as_ref(), &installed)? {
      let package = self.cached(&build.metadata.content_id)?;
      return Ok(package.map(|package| (package, pinned_source(build, current.as_ref()))));
    }
    let Some(current) = current else {
      return Ok(None);
    };
    let Some(package) = self.cached(&Digest::parse(&current.content_id)?)? else {
      return Ok(None);
    };
    Ok(
      attached_source(selector, &package.metadata, &current.source, None)
        .map(|source| (package, source)),
    )
  }

  pub(super) fn recover_default_launch(&self) -> io::Result<()> {
    let Some(pending) = pending_default(self.installations())? else {
      return Ok(());
    };
    // Whichever registry snapshot survived the interrupted switch remains
    // authoritative. Publish its native launch entry before removing the marker.
    if let Some(selected) = self.installations().desktop_selection()? {
      self.refresh(&selected)?;
    } else {
      self.clear_launch_entry()?;
    }
    private_fs::sync_directory(
      self
        .destination()
        .parent()
        .expect("desktop launch path has a parent"),
    )?;
    clear_pending(&pending)
  }

  fn installed_desktops(&self) -> io::Result<Vec<InstalledDesktop>> {
    let mut installed = Vec::new();
    for entry in fs::read_dir(&self.store)? {
      let entry = entry?;
      let name = entry.file_name();
      if !name
        .to_str()
        .is_some_and(|name| installed_build_name::valid_label(name) || Digest::parse(name).is_ok())
      {
        continue;
      }
      let object = entry.path();
      let Some(payload) = object_payload(&object)? else {
        continue;
      };
      let receipt: DesktopMetadata = read_private_json(&object.join("desktop.json"))?;
      let digest = Digest::parse(receipt.content_id.as_str())?;
      receipt.validate(&digest)?;
      if self.installations.desktop_object_path(digest.as_str())? != object {
        return Err(invalid(
          "desktop receipt does not match its registered storage path",
        ));
      }
      installed.push(InstalledDesktop {
        metadata: receipt,
        payload,
        source: read_installed_source(&object)?,
      });
    }
    Ok(installed)
  }

  fn remember_legacy_channel(
    &self,
    current: Option<&DesktopSelection>,
    installed: &[InstalledDesktop],
  ) -> io::Result<()> {
    let Some(DesktopSelection {
      content_id,
      source: DesktopSource::Channel { channel },
    }) = current
    else {
      return Ok(());
    };
    let Some(build) = installed
      .iter()
      .find(|build| build.content_id() == content_id)
    else {
      return Ok(());
    };
    if build.metadata.provenance.is_some() {
      return Ok(());
    }
    let mut references = self.references()?;
    let reference = references.channel_mut(parse_channel(channel)?);
    if reference.is_none() {
      *reference = Some(build.source_id().clone());
      self.write_reference(&self.downloads, super::CACHE_REFERENCES, &references)?;
    }
    Ok(())
  }

  fn default_desktop<'a>(
    &self,
    selector: &str,
    channel: Option<BundleChannel>,
    current: Option<&DesktopSelection>,
    installed: &'a [InstalledDesktop],
  ) -> io::Result<Option<&'a InstalledDesktop>> {
    let candidates = if let Some(channel) = channel {
      let mut references = self.references()?;
      let reference = references.channel_mut(channel).as_ref();
      installed
        .iter()
        .filter(|build| in_channel_head(build, channel, reference))
        .collect::<Vec<_>>()
    } else {
      let best_match = installed
        .iter()
        .map(|build| build.version_match(selector))
        .max()
        .unwrap_or(0);
      installed
        .iter()
        .filter(|build| best_match > 0 && build.version_match(selector) == best_match)
        .collect::<Vec<_>>()
    };
    let first = match candidates.as_slice() {
      [] => return Ok(None),
      [only] => return Ok(Some(only)),
      [first, ..] => first,
    };
    if candidates
      .iter()
      .any(|build| build.source_id() != first.source_id())
    {
      return Err(invalid(
        "multiple retained desktop builds match. Use an exact publication or build ID.",
      ));
    }
    for signing in [Signing::Signed, Signing::Provisioned, Signing::AdHoc] {
      let Some(reference) =
        self.signed_reference(first.source_id(), super::signing_reference(signing))?
      else {
        continue;
      };
      if let Some(build) = candidates
        .iter()
        .find(|build| build.metadata.content_id == reference && build.metadata.signing == signing)
      {
        return Ok(Some(build));
      }
    }
    let mut candidates = candidates;
    let rank = |build: &InstalledDesktop| {
      (
        signing_rank(build.metadata.signing),
        current.is_none_or(|selected| selected.content_id != build.content_id()),
      )
    };
    candidates.sort_by_key(|build| rank(build));
    match candidates.as_slice() {
      [best, other, ..] if rank(best) == rank(other) => Err(invalid(
        "multiple retained variants of the desktop match. Use an exact content ID.",
      )),
      [best, ..] => Ok(Some(best)),
      [] => Ok(None),
    }
  }

  pub(in crate::updater::app) fn retained_channel_heads(&self) -> io::Result<BTreeSet<String>> {
    let references = self.references()?;
    let installed = self.installed_desktops()?;
    Ok(
      installed
        .into_iter()
        .filter(|build| {
          in_channel_head(build, BundleChannel::Stable, references.stable.as_ref())
            || in_channel_head(build, BundleChannel::Nightly, references.nightly.as_ref())
        })
        .map(|build| build.metadata.content_id.0)
        .collect(),
    )
  }
}

fn in_channel_head(
  build: &InstalledDesktop,
  channel: BundleChannel,
  reference: Option<&Digest>,
) -> bool {
  let known = build
    .metadata
    .provenance
    .as_ref()
    .and_then(|record| record.channel);
  reference.map_or(known == Some(channel), |reference| {
    build.source_id() == reference && known.is_none_or(|known| known == channel)
  })
}

fn signing_rank(signing: Signing) -> u8 {
  match signing {
    Signing::Signed => 0,
    Signing::Provisioned => 1,
    Signing::AdHoc => 2,
    Signing::Unsigned | Signing::NotApplicable | Signing::Provided => 3,
  }
}

struct SwitchLaunchEntry {
  destination: PathBuf,
  marker: PathBuf,
  previous: Option<LaunchEntry>,
  next: Option<LaunchEntry>,
  pending: bool,
  published: bool,
}

impl SwitchLaunchEntry {
  fn prepare(work: &Workspace, payload: Option<&Path>) -> io::Result<Self> {
    let destination = work.destination().to_owned();
    let previous = if work.managed_entry()? {
      let backup = work.staging().join("previous-ctmux-entry");
      backup_launch_entry(&destination, &backup)?;
      Some(LaunchEntry {
        staged: backup,
        destination: destination.clone(),
      })
    } else {
      None
    };
    let next = payload
      .map(|payload| work.prepare_launch_entry(payload))
      .transpose()?;
    Ok(Self {
      destination,
      marker: work
        .installations()
        .updater_root()
        .join("state")
        .join(PENDING_DESKTOP_DEFAULT),
      previous,
      next,
      pending: false,
      published: false,
    })
  }

  fn apply(&mut self, action: DefaultDesktopAction) -> io::Result<()> {
    match action {
      DefaultDesktopAction::Publish => {
        if self.next.is_none() && self.previous.is_none() {
          return Ok(());
        }
        let file = private_fs::options()
          .create_new(true)
          .write(true)
          .open(&self.marker)?;
        self.pending = true;
        file.sync_all()?;
        private_fs::sync_directory(self.marker.parent().expect("default marker has a parent"))?;
        if let Some(next) = &self.next {
          fs::rename(&next.staged, &self.destination)?;
        } else {
          fs::remove_file(&self.destination)?;
        }
        self.published = true;
        self.sync_launch_directory()
      }
      DefaultDesktopAction::Restore => {
        if self.published {
          if let Some(previous) = &self.previous {
            fs::rename(&previous.staged, &self.destination)?;
          } else {
            fs::remove_file(&self.destination)?;
          }
          self.published = false;
          self.sync_launch_directory()?;
        }
        self.clear_pending()
      }
    }
  }

  fn sync_launch_directory(&self) -> io::Result<()> {
    if let Some(parent) = self.destination.parent() {
      private_fs::sync_directory(parent)?;
    }
    Ok(())
  }

  fn clear_pending(&mut self) -> io::Result<()> {
    if self.pending {
      clear_pending(&self.marker)?;
      self.pending = false;
    }
    Ok(())
  }
}

fn pending_default(installations: &Installations) -> io::Result<Option<PathBuf>> {
  let root = installations.updater_root();
  let Some(state) = existing_subdirectories(&root, &["state"])? else {
    return Ok(None);
  };
  let marker = state.join(PENDING_DESKTOP_DEFAULT);
  match metadata(&marker)? {
    Some(info) if private_fs::is_private_file(&info) => Ok(Some(marker)),
    Some(_) => Err(invalid(
      "default switch marker must be a private owned file",
    )),
    None => Ok(None),
  }
}

pub(super) fn mark_pending(installations: &Installations) -> io::Result<PathBuf> {
  let state = installations.updater_root().join("state");
  let marker = state.join(PENDING_DESKTOP_DEFAULT);
  let file = private_fs::options()
    .create_new(true)
    .write(true)
    .open(&marker)?;
  file.sync_all()?;
  private_fs::sync_directory(&state)?;
  Ok(marker)
}

pub(super) fn clear_pending(marker: &Path) -> io::Result<()> {
  fs::remove_file(marker)?;
  private_fs::sync_directory(marker.parent().expect("default marker has a parent"))
}

#[cfg(unix)]
fn backup_launch_entry(source: &Path, backup: &Path) -> io::Result<()> {
  std::os::unix::fs::symlink(fs::read_link(source)?, backup)
}

#[cfg(windows)]
fn backup_launch_entry(source: &Path, backup: &Path) -> io::Result<()> {
  let mut source = private_fs::options().read(true).open(source)?;
  if !private_fs::is_owned_file(&source.metadata()?) {
    return Err(invalid(
      "desktop launch path is occupied by an unmanaged file",
    ));
  }
  let mut backup = private_fs::options()
    .create_new(true)
    .write(true)
    .open(backup)?;
  io::copy(&mut source, &mut backup)?;
  backup.sync_all()
}
