//! Selection of the builds behind the public runtime and desktop launch entries.

use super::{
  CatalogEntry, CatalogOrigin, DesktopSelection, DesktopSource, Installations, catalog, filesystem,
};
use crate::bundles::{Manifest, local_target, read_manifest};
use crate::private_fs::sync_directory;
use semver::Version;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io;

/// Snapshot of the builds that launch by default for this account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DefaultSelection {
  /// The recorded selector or an unambiguous selector inherited from older installations.
  pub selector: Option<String>,
  pub runtime: Option<RuntimeDefault>,
  pub desktop: Option<DesktopSelection>,
}

/// An active runtime and its selected source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeDefault {
  pub bundle_id: String,
  pub origin: CatalogOrigin,
  /// Product version, when the retained manifest is available.
  pub version: Option<String>,
}

/// Work for the caller's already staged native desktop launch entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultDesktopAction {
  Publish,
  Restore,
}

impl Installations {
  /// Reads the defaults together without changing the registry.
  ///
  /// # Errors
  /// Reports unsafe storage or invalid selection metadata.
  pub fn default_selection(&self) -> io::Result<DefaultSelection> {
    if !filesystem::root_exists(self)? {
      return Ok(DefaultSelection::default());
    }
    let _lock = filesystem::Lock::acquire(self)?;
    let state = catalog::read_index(self)?;
    self.read_default(&state)
  }

  /// Selects the retained builds for a channel or exact version. A caller that
  /// manages desktop launch entries stages the replacement and backup first.
  /// The callback runs with the registry lock held and must not reacquire it.
  ///
  /// # Errors
  /// Reports an invalid selector, ambiguous or missing builds, concurrent
  /// changes, and storage or launch entry publication failures.
  pub fn switch_default(
    &self,
    selector: &str,
    expected: &DefaultSelection,
    desktop: Option<DesktopSelection>,
    mut publish_desktop: impl FnMut(DefaultDesktopAction) -> io::Result<()>,
  ) -> io::Result<DefaultSelection> {
    let selector = Selector::parse(selector)?;
    if !filesystem::root_exists(self)? {
      return Err(no_default(selector.value));
    }
    let _lock = filesystem::Lock::acquire(self)?;
    let mut state = catalog::read_index(self)?;
    if !matches_snapshot(&state, expected) {
      return Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "the installation changed while preparing the default. Retry the switch.",
      ));
    }
    let runtime = self.resolve_runtime_default(&state, &selector)?;
    if runtime.is_none() && state.active_runtime.is_some() {
      return Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
          "no retained native runtime matches {}. Install that runtime first.",
          selector.value
        ),
      ));
    }
    self.verify_desktop_default(&state, &selector, desktop.as_ref())?;
    if runtime.is_none() && desktop.is_none() {
      return Err(no_default(selector.value));
    }
    if runtime.is_some() {
      require_runtime_launcher(&state)?;
    }
    state.active_runtime = runtime.as_ref().map(|selected| catalog::RuntimeSelection {
      bundle_id: selected.bundle_id.clone(),
      origin: selected.origin.clone(),
    });
    state.desktop.clone_from(&desktop);
    state.default_selector = Some(selector.value.to_owned());
    let metadata = catalog::stage_metadata(self, &state)?;
    if runtime.is_some() {
      filesystem::prepare_activation(self)?;
    }
    let result = publish_desktop(DefaultDesktopAction::Publish).and_then(|()| metadata.publish());
    if let Err(error) = result {
      return match publish_desktop(DefaultDesktopAction::Restore) {
        Ok(()) => Err(error),
        Err(restore) => Err(io::Error::other(format!(
          "could not set the default installation ({error}). Restoring the previous desktop launch entry also failed ({restore})."
        ))),
      };
    }
    // Both entries now reflect the committed selection. A subsequent sync
    // error does not roll back only one of them.
    sync_directory(&self.state_root())?;
    Ok(DefaultSelection {
      selector: state.default_selector,
      runtime,
      desktop,
    })
  }

  fn read_default(&self, state: &catalog::State) -> io::Result<DefaultSelection> {
    let runtime = if let Some(selected) = &state.active_runtime {
      let version = self
        .manifest_for_default(state, &selected.bundle_id)?
        .map(|manifest| manifest.components["ctl-agent"].build.version.clone());
      Some(RuntimeDefault {
        bundle_id: selected.bundle_id.clone(),
        origin: selected.origin.clone(),
        version,
      })
    } else {
      None
    };
    Ok(DefaultSelection {
      selector: effective_selector(state).map(str::to_owned),
      runtime,
      desktop: state.desktop.clone(),
    })
  }

  fn verify_desktop_default(
    &self,
    state: &catalog::State,
    selector: &Selector<'_>,
    desktop: Option<&DesktopSelection>,
  ) -> io::Result<()> {
    if let Some(desktop) = desktop {
      desktop.validate()?;
      validate_desktop_source(selector.value, &desktop.source)?;
      if !filesystem::desktop_available(self, &state.desktop_paths, &desktop.content_id)? {
        return Err(io::Error::new(
          io::ErrorKind::NotFound,
          "the selected desktop build is missing. Reinstall it before switching.",
        ));
      }
    } else if state.desktop.is_some() {
      return Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
          "no retained desktop build matches {}. Install that desktop build first.",
          selector.value
        ),
      ));
    }
    Ok(())
  }

  fn manifest_for_default(&self, state: &catalog::State, id: &str) -> io::Result<Option<Manifest>> {
    let Some(path) = filesystem::payload_dir(self, state, id)? else {
      return Ok(None);
    };
    let manifest = read_manifest(&path)?;
    if manifest.schema_version != 2 || manifest.bundle_id != id {
      return Err(filesystem::invalid(
        "runtime manifest does not match the registry",
      ));
    }
    Ok(Some(manifest))
  }

  fn resolve_runtime_default(
    &self,
    state: &catalog::State,
    selector: &Selector<'_>,
  ) -> io::Result<Option<RuntimeDefault>> {
    let mut identities = BTreeMap::new();
    let mut candidates = Vec::new();
    for entry in state
      .entries
      .iter()
      .filter(|entry| local_target(&entry.target_triple))
    {
      let origin = entry.origin.as_ref().expect("validated catalog entry");
      let priority = if selector.is_channel {
        if !entry.current || origin.channel != selector.value {
          continue;
        }
        Match::Exact
      } else {
        use std::collections::btree_map::Entry;
        let identity = match identities.entry(entry.bundle_id.as_str()) {
          Entry::Occupied(slot) => slot.into_mut(),
          Entry::Vacant(slot) => slot.insert(
            self
              .manifest_for_default(state, &entry.bundle_id)?
              .map(|manifest| VersionIdentity {
                version: semver(&manifest.components["ctl-agent"].build.version),
                distribution_id: manifest.distribution_id,
              }),
          ),
        };
        let label = state
          .runtime_paths
          .location(&entry.bundle_id)
          .and_then(|location| {
            let (first, second) = location.split_once('/')?;
            Some(if first == entry.target_triple {
              second
            } else {
              first
            })
          });
        if entry.bundle_id == selector.value {
          Match::Exact
        } else if let Some(priority) = selector.matches(origin, identity.as_ref(), label) {
          priority
        } else {
          continue;
        }
      };
      candidates.push((priority, entry));
    }

    let Some(entry) = choose_runtime(&mut candidates, selector)? else {
      return Ok(None);
    };
    let bundle = self
      .load_entry(state, entry)?
      .ok_or_else(|| filesystem::missing_payload(&entry.bundle_id))?;
    filesystem::validate_native(&bundle)?;
    let origin = selected_runtime_origin(
      entry.origin.as_ref().expect("validated catalog entry"),
      &bundle.manifest,
      selector.is_channel,
    );
    Ok(Some(RuntimeDefault {
      bundle_id: entry.bundle_id.clone(),
      origin,
      version: Some(
        bundle.manifest.components["ctl-agent"]
          .build
          .version
          .clone(),
      ),
    }))
  }
}

fn matches_snapshot(state: &catalog::State, expected: &DefaultSelection) -> bool {
  let present = state
    .active_runtime
    .as_ref()
    .map(|runtime| (&runtime.bundle_id, &runtime.origin));
  let expected_runtime = expected
    .runtime
    .as_ref()
    .map(|runtime| (&runtime.bundle_id, &runtime.origin));
  present == expected_runtime
    && state.desktop == expected.desktop
    && effective_selector(state) == expected.selector.as_deref()
}

pub(super) fn effective_selector(state: &catalog::State) -> Option<&str> {
  if state.default_selector.is_some() {
    return state.default_selector.as_deref();
  }
  let runtime = state.active_runtime.as_ref().map(|selected| {
    if tracked(&selected.origin.channel) {
      selected.origin.channel.as_str()
    } else {
      selected
        .origin
        .publication_id
        .as_deref()
        .filter(|id| validate_selector(id).is_ok())
        .unwrap_or(&selected.bundle_id)
    }
  });
  let desktop = state
    .desktop
    .as_ref()
    .map(|selected| match &selected.source {
      DesktopSource::Channel { channel } => channel.as_str(),
      DesktopSource::Release { publication_id } if validate_selector(publication_id).is_ok() => {
        publication_id.as_str()
      }
      _ => selected.content_id.as_str(),
    });
  match (runtime, desktop) {
    (Some(runtime), Some(desktop))
      if runtime == desktop
        || semver(runtime).is_some_and(|version| semver(desktop) == Some(version)) =>
    {
      Some(runtime)
    }
    (Some(selector), None) | (None, Some(selector)) => Some(selector),
    _ => None,
  }
}

pub(super) struct RuntimeActivation {
  pub(super) origin: CatalogOrigin,
  pub(super) selector: Option<String>,
}

pub(super) fn runtime_activation(
  state: &catalog::State,
  manifest: &Manifest,
  origin: &CatalogOrigin,
  retain: bool,
) -> io::Result<Option<RuntimeActivation>> {
  if retain {
    return runtime_install_default(state, manifest, origin)?
      .map(|(selector, origin)| {
        require_runtime_launcher(state)?;
        Ok(RuntimeActivation {
          origin,
          selector: Some(selector),
        })
      })
      .transpose();
  }
  let origin = if let Some(value) = &state.default_selector {
    authorize_runtime_activation(state, manifest, origin, &Selector::parse(value)?)?
  } else {
    origin.clone()
  };
  Ok(Some(RuntimeActivation {
    origin,
    selector: None,
  }))
}

fn authorize_runtime_activation(
  state: &catalog::State,
  manifest: &Manifest,
  origin: &CatalogOrigin,
  selector: &Selector<'_>,
) -> io::Result<CatalogOrigin> {
  let active = state.active_runtime.as_ref();
  // A known runtime can be repaired without replacing the provenance of the
  // selected bytes. Pinned signing variants share their verified publication.
  if selector.is_channel && origin.channel == selector.value {
    return Ok(origin.clone());
  }
  if let Some(active) = active {
    let same_publication = !selector.is_channel
      && active
        .origin
        .publication_id
        .as_ref()
        .is_some_and(|publication| {
          origin.publication_id.as_ref() == Some(publication)
            || manifest.distribution_id.as_ref() == Some(publication)
        });
    if active.bundle_id == manifest.bundle_id || same_publication {
      return Ok(active.origin.clone());
    }
  } else if !selector.is_channel && runtime_matches_selector(manifest, origin, selector) {
    return Ok(selected_runtime_origin(origin, manifest, false));
  }
  Err(io::Error::new(
    io::ErrorKind::InvalidInput,
    format!(
      "the runtime build differs from the {} installation default. Use ctlup default to switch installations.",
      selector.value
    ),
  ))
}

fn runtime_install_default(
  state: &catalog::State,
  manifest: &Manifest,
  origin: &CatalogOrigin,
) -> io::Result<Option<(String, CatalogOrigin)>> {
  if state.active_runtime.is_some() {
    return Ok(None);
  }
  if let Some(value) = effective_selector(state) {
    let selector = Selector::parse(value)?;
    return Ok(
      runtime_matches_selector(manifest, origin, &selector).then(|| {
        (
          value.to_owned(),
          selected_runtime_origin(origin, manifest, selector.is_channel),
        )
      }),
    );
  }
  if state.desktop.is_some() {
    return Ok(None);
  }
  let value = if tracked(&origin.channel) {
    origin.channel.as_str()
  } else {
    manifest
      .distribution_id
      .as_deref()
      .or(origin.publication_id.as_deref())
      .filter(|value| !tracked(value) && validate_selector(value).is_ok())
      .unwrap_or(&manifest.bundle_id)
  };
  Ok(Some((value.to_owned(), origin.clone())))
}

fn runtime_matches_selector(
  manifest: &Manifest,
  origin: &CatalogOrigin,
  selector: &Selector<'_>,
) -> bool {
  if selector.is_channel {
    return origin.channel == selector.value;
  }
  let build = &manifest.components["ctl-agent"].build;
  let identity = VersionIdentity {
    version: semver(&build.version),
    distribution_id: manifest.distribution_id.clone(),
  };
  let label = crate::installed_build_name::label(build, Some(origin), &manifest.bundle_id);
  manifest.bundle_id == selector.value
    || selector
      .matches(origin, Some(&identity), Some(&label))
      .is_some()
}

fn selected_runtime_origin(
  origin: &CatalogOrigin,
  manifest: &Manifest,
  channel: bool,
) -> CatalogOrigin {
  let mut origin = origin.clone();
  if !channel && tracked(&origin.channel) {
    origin.channel = "release".into();
    if origin.publication_id.is_none() {
      origin.publication_id.clone_from(&manifest.distribution_id);
    }
  }
  origin
}

fn tracked(channel: &str) -> bool {
  matches!(channel, "stable" | "nightly")
}

pub(super) fn require_runtime_launcher(state: &catalog::State) -> io::Result<()> {
  if state.updater.is_none() {
    return Err(io::Error::new(
      io::ErrorKind::NotFound,
      "runtime launchers need a managed updater. Run ctlup install to set up the runtime first.",
    ));
  }
  Ok(())
}

pub(super) fn validate_selector(value: &str) -> io::Result<()> {
  Selector::parse(value).map(|_| ())
}

pub(super) fn validate_desktop_source(selector: &str, source: &DesktopSource) -> io::Result<()> {
  let matches = match source {
    DesktopSource::Channel { channel } => channel == selector,
    _ => !tracked(selector),
  };
  if !matches {
    return Err(filesystem::invalid(
      "the desktop source differs from the installation default",
    ));
  }
  Ok(())
}

pub(super) fn validate_runtime_source(selector: &str, origin: &CatalogOrigin) -> io::Result<()> {
  let matches = if tracked(selector) {
    selector == origin.channel
  } else {
    !tracked(&origin.channel)
  };
  if !matches {
    return Err(filesystem::invalid(
      "the runtime source differs from the installation default",
    ));
  }
  Ok(())
}

fn no_default(selector: &str) -> io::Error {
  io::Error::new(
    io::ErrorKind::NotFound,
    format!("no retained installation matches {selector}. Install the requested build first."),
  )
}

struct Selector<'a> {
  value: &'a str,
  version: Option<Version>,
  is_channel: bool,
}

struct VersionIdentity {
  version: Option<Version>,
  distribution_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
  ProductVersion,
  Exact,
}

impl<'a> Selector<'a> {
  fn parse(value: &'a str) -> io::Result<Self> {
    // Publication IDs and readable build labels use this portable alphabet.
    if value.is_empty()
      || value.len() > 256
      || matches!(value, "." | "..")
      || !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte))
    {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid channel or version",
      ));
    }
    Ok(Self {
      value,
      version: semver(value),
      is_channel: tracked(value),
    })
  }

  fn matches(
    &self,
    origin: &CatalogOrigin,
    identity: Option<&VersionIdentity>,
    label: Option<&str>,
  ) -> Option<Match> {
    let exact = |id: &str| {
      self.value == id
        || self
          .version
          .as_ref()
          .is_some_and(|version| semver(id).as_ref() == Some(version))
    };
    if label == Some(self.value)
      || origin.publication_id.as_deref().is_some_and(exact)
      || identity
        .and_then(|identity| identity.distribution_id.as_deref())
        .is_some_and(exact)
    {
      return Some(Match::Exact);
    }
    (self.version.is_some() && self.version == identity?.version).then_some(Match::ProductVersion)
  }
}

fn semver(value: &str) -> Option<Version> {
  Version::parse(value.strip_prefix('v').unwrap_or(value)).ok()
}

fn choose_runtime<'a>(
  candidates: &mut Vec<(Match, &'a CatalogEntry)>,
  selector: &Selector<'_>,
) -> io::Result<Option<&'a CatalogEntry>> {
  let Some(best) = candidates.iter().map(|(score, _)| *score).max() else {
    return Ok(None);
  };
  candidates.retain(|(score, _)| *score == best);
  if candidates
    .iter()
    .any(|(_, entry)| entry.target_triple == crate::paths::native_target())
  {
    candidates.retain(|(_, entry)| entry.target_triple == crate::paths::native_target());
  }
  let first = candidates[0].1;
  if candidates
    .iter()
    .any(|(_, entry)| entry.bundle_id != first.bundle_id)
  {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      format!(
        "multiple native runtime builds match {}. Select an exact publication ID or the build label shown by ctlup status.",
        selector.value
      ),
    ));
  }
  // Prefer the row that names the matching publication, then the current row,
  // when the same bytes are registered in more than one channel.
  Ok(
    candidates
      .iter()
      .map(|(_, entry)| *entry)
      .max_by_key(|entry| {
        let own_publication = entry
          .origin
          .as_ref()
          .and_then(|origin| origin.publication_id.as_deref())
          == Some(selector.value);
        (own_publication, entry.current)
      }),
  )
}
