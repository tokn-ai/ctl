//! Disk limits shared by the terminal UI and desktop history stores.

use crate::settings::SettingsFile;
use ctl_core::private_fs;
use serde::Deserialize;
use std::{
  cell::Cell,
  collections::BTreeMap,
  fs::{self, DirEntry, File, Metadata, ReadDir},
  io::{self, Read as _, Seek as _, Write as _},
  num::NonZeroU64,
  path::{Component, Path, PathBuf},
  time::{Duration, SystemTime, UNIX_EPOCH},
};

const MIB: u64 = 1024 * 1024;
const USAGE_VERSION: u8 = 2;
const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const STAGING_GRACE: Duration = Duration::from_mins(5);
const DESKTOP_STORE: &str = "desktop/sessions";
const DESKTOP_LIVE: &str = "desktop/sessions/live";
const DESKTOP_ARCHIVES: &str = "desktop/sessions/archives";
const TUI_LIVE: &str = "tui/history";
const ROTATION_DIR: &str = ".history-rotation";

#[derive(Default, Deserialize)]
struct HistorySettings {
  #[serde(default)]
  history: Limits,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct Limits {
  session_limit_bytes: Option<NonZeroU64>,
  total_limit_bytes: Option<NonZeroU64>,
}

impl Limits {
  fn enabled(self) -> bool {
    self.session_limit_bytes.is_some() || self.total_limit_bytes.is_some()
  }

  fn usage_key(self) -> [u8; 16] {
    let mut key = [0; 16];
    key[..8].copy_from_slice(
      &self
        .session_limit_bytes
        .map_or(0, NonZeroU64::get)
        .to_le_bytes(),
    );
    key[8..].copy_from_slice(
      &self
        .total_limit_bytes
        .map_or(0, NonZeroU64::get)
        .to_le_bytes(),
    );
    key
  }
}

#[derive(Clone, Debug)]
enum LimitSource {
  Config(SettingsFile),
  #[cfg(test)]
  Fixed(Limits),
}

#[derive(Clone, Debug)]
pub(crate) struct HistoryRetention {
  root: PathBuf,
  limits: LimitSource,
}

impl HistoryRetention {
  pub(crate) fn for_profile(data_directory: &Path) -> Self {
    Self::with_config(
      data_directory.join("ctmux"),
      SettingsFile::for_profile(data_directory),
    )
  }

  fn with_config(root: PathBuf, file: SettingsFile) -> Self {
    Self {
      root,
      limits: LimitSource::Config(file),
    }
  }

  #[cfg(test)]
  pub(crate) fn with_limits(root: PathBuf, session_bytes: u64, total_bytes: u64) -> Self {
    Self {
      root,
      limits: LimitSource::Fixed(Limits {
        session_limit_bytes: NonZeroU64::new(session_bytes),
        total_limit_bytes: NonZeroU64::new(total_bytes),
      }),
    }
  }

  pub(crate) fn lock(&self) -> io::Result<RetentionGuard> {
    fs::create_dir_all(&self.root)?;
    if !private_fs::is_directory(&fs::symlink_metadata(&self.root)?) {
      return Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "invalid client history root",
      ));
    }
    let lock = open_lock(&self.root.join("history-retention.lock"))?;
    let limits = match &self.limits {
      // Invalid or unreadable settings must never enable deletion or prevent saving history.
      LimitSource::Config(file) => file.read::<HistorySettings>().unwrap_or_default().history,
      #[cfg(test)]
      LimitSource::Fixed(limits) => *limits,
    };
    let mut guard = RetentionGuard {
      root: self.root.clone(),
      limits,
      lock,
      desktop_lock: None,
      before_write: Cell::new(None),
    };
    // Older desktop clients only use store.lock. Acquire it after the shared
    // profile lock before reading or changing their cache files.
    if let Some(directory) = self.desktop_directory()? {
      guard.desktop_lock = Some(open_lock(&directory.join("store.lock"))?);
    }
    Ok(guard)
  }

  fn desktop_directory(&self) -> io::Result<Option<PathBuf>> {
    let mut directory = self.root.clone();
    for component in Path::new(DESKTOP_STORE).components() {
      directory.push(component);
      let metadata = match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
          match private_fs::create_directory(&directory) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => result?,
          }
          fs::symlink_metadata(&directory)?
        }
        result => result?,
      };
      if !private_fs::is_directory(&metadata) {
        return Ok(None);
      }
    }
    Ok(Some(directory))
  }
}

fn open_lock(path: &Path) -> io::Result<File> {
  let file = private_fs::options()
    .read(true)
    .write(true)
    .create(true)
    .truncate(false)
    .open(path)?;
  if !private_fs::is_private_file(&file.metadata()?) {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      "invalid client history store lock",
    ));
  }
  file.lock()?;
  Ok(file)
}

pub(crate) struct RetentionGuard {
  root: PathBuf,
  limits: Limits,
  lock: File,
  desktop_lock: Option<File>,
  before_write: Cell<Option<Usage>>,
}

impl Drop for RetentionGuard {
  fn drop(&mut self) {
    if let Some(lock) = &self.desktop_lock {
      let _ = lock.unlock();
    }
    let _ = self.lock.unlock();
  }
}

impl RetentionGuard {
  pub(crate) fn locks_desktop_store(&self) -> bool {
    self.desktop_lock.is_some()
  }

  pub(crate) fn before_live_write(&self, session_dir: &Path) -> io::Result<u64> {
    if !self.limits.enabled() {
      self.mark_dirty()?;
      return Ok(0);
    }
    let bytes = total_bytes(&self.session(session_dir)?);
    self.before_write.set(self.read_usage()?);
    self.mark_dirty()?;
    Ok(bytes)
  }

  pub(crate) fn after_live_write(&self, session_dir: &Path, before: u64) -> io::Result<()> {
    if !self.limits.enabled() {
      return Ok(());
    }
    let mut entries = self.session(session_dir)?;
    if let Some(limit) = self.limits.session_limit_bytes {
      self.rotate(&mut entries, limit.get());
    }
    let Some(mut usage) = self.before_write.take() else {
      return self.sweep();
    };
    // Never subtract unaccounted bytes from the estimate. If another client
    // left the profile out of sync, the next sweep rereads its actual size.
    let Some(other_sessions) = usage.bytes.checked_sub(before) else {
      return self.sweep();
    };
    let bytes = other_sessions.saturating_add(total_bytes(&entries));
    let exceeded = self
      .limits
      .total_limit_bytes
      .is_some_and(|limit| bytes > limit.get() && bytes > usage.bytes);
    if exceeded || !usage.recent() {
      return self.sweep();
    }
    usage.bytes = bytes;
    self.write_usage(usage)
  }

  pub(crate) fn before_archive_write(&self) -> io::Result<()> {
    self.mark_dirty()
  }

  pub(crate) fn after_archive_write(&self) -> io::Result<()> {
    self.sweep()
  }

  pub(crate) fn maintain(&self) -> io::Result<()> {
    if !self.limits.enabled() || self.read_usage()?.is_some_and(Usage::recent) {
      return Ok(());
    }
    self.sweep()
  }

  fn sweep(&self) -> io::Result<()> {
    if !self.limits.enabled() {
      return Ok(());
    }
    self.mark_dirty()?;
    self.clean_rotated_directories()?;
    let mut entries = Vec::new();
    for folder in [DESKTOP_LIVE, TUI_LIVE] {
      if let Some(sessions) = self.read_directory(&self.root.join(folder))? {
        for session in sessions {
          let session = session?;
          if session.file_name().to_str().is_some_and(digest_key) {
            let mut panes = self.session(&session.path())?;
            if let Some(limit) = self.limits.session_limit_bytes {
              self.rotate(&mut panes, limit.get());
            }
            entries.extend(panes);
          }
        }
      }
    }
    if let Some(limit) = self.limits.total_limit_bytes {
      let mut legacy = self.files(&self.root.join(TUI_LIVE), FileKind::History)?;
      for entry in &mut legacy {
        if entry.artifacts.iter().any(Artifact::tui_presentation) {
          // Older clients still write these files without the profile lock.
          // Keep their checkpoints intact until a new writer migrates them.
          entry.kind = RecordKind::LegacyCheckpoint;
        }
      }
      entries.extend(legacy);
      entries.extend(self.desktop_archives()?);
      entries.extend(self.files(&self.root.join("tui/archives"), FileKind::Archive)?);
      self.rotate(&mut entries, limit.get());
    }
    self.write_usage(Usage {
      bytes: total_bytes(&entries),
      measured_at: seconds_since_epoch(),
    })
  }

  fn session(&self, session_dir: &Path) -> io::Result<Vec<Record>> {
    let Some((parent, key)) = session_dir.parent().zip(session_dir.file_name()) else {
      return Ok(Vec::new());
    };
    if !key.to_str().is_some_and(digest_key) {
      return Ok(Vec::new());
    }
    match parent.strip_prefix(&self.root) {
      Ok(relative) if relative == Path::new(DESKTOP_LIVE) && self.locks_desktop_store() => {
        self.desktop_session(session_dir)
      }
      Ok(relative) if relative == Path::new(TUI_LIVE) => {
        let mut panes = self.files(session_dir, FileKind::History)?;
        for pane in &mut panes {
          pane.kind = RecordKind::LiveTui;
        }
        Ok(panes)
      }
      _ => Ok(Vec::new()),
    }
  }

  fn mark_dirty(&self) -> io::Result<()> {
    if !self.limits.enabled() {
      // An unmetered writer may share the data root with a configured process.
      if self.lock.metadata()?.len() != 0 {
        self.lock.set_len(0)?;
      }
      return Ok(());
    }
    let mut file = &self.lock;
    file.rewind()?;
    file.write_all(&[0])
  }

  fn read_usage(&self) -> io::Result<Option<Usage>> {
    let mut file = &self.lock;
    file.rewind()?;
    let mut record = [0; 33];
    match file.read_exact(&mut record) {
      Ok(()) if record[0] == USAGE_VERSION && record[17..] == self.limits.usage_key() => {
        Ok(Some(Usage {
          bytes: u64::from_le_bytes(record[1..9].try_into().expect("size field length")),
          measured_at: u64::from_le_bytes(record[9..17].try_into().expect("time field length")),
        }))
      }
      Ok(()) => Ok(None),
      Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
      Err(error) => Err(error),
    }
  }

  fn write_usage(&self, usage: Usage) -> io::Result<()> {
    let mut file = &self.lock;
    file.rewind()?;
    let mut record = [0; 33];
    record[1..9].copy_from_slice(&usage.bytes.to_le_bytes());
    record[9..17].copy_from_slice(&usage.measured_at.to_le_bytes());
    record[17..].copy_from_slice(&self.limits.usage_key());
    // Publish the valid marker last. A failed or abandoned operation leaves
    // the estimate dirty and the next caller sweeps real file sizes.
    file.write_all(&record)?;
    file.rewind()?;
    file.write_all(&[USAGE_VERSION])
  }

  fn read_directory(&self, path: &Path) -> io::Result<Option<ReadDir>> {
    let Ok(relative) = path.strip_prefix(&self.root) else {
      return Ok(None);
    };
    let mut directory = self.root.clone();
    for component in relative.components() {
      let Component::Normal(part) = component else {
        return Ok(None);
      };
      directory.push(part);
      match fs::symlink_metadata(&directory) {
        Ok(metadata) if private_fs::is_directory(&metadata) => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
      }
    }
    match fs::read_dir(path) {
      Ok(entries) => Ok(Some(entries)),
      Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
      Err(error) => Err(error),
    }
  }

  fn files(&self, directory: &Path, kind: FileKind) -> io::Result<Vec<Record>> {
    let mut records = BTreeMap::<String, Record>::new();
    if let Some(entries) = self.read_directory(directory)? {
      for entry in entries {
        let entry = entry?;
        let filename = entry.file_name();
        let Some(filename) = filename.to_str() else {
          continue;
        };
        if kind.staging(filename) {
          if let Some(metadata) = regular_file(&entry)?
            && stale(&metadata)?
          {
            match fs::remove_file(entry.path()) {
              Err(error) if error.kind() == io::ErrorKind::NotFound => {}
              result => result?,
            }
          }
          continue;
        }
        let Some(key) = kind.key(filename) else {
          continue;
        };
        if let Some(metadata) = regular_file(&entry)? {
          records
            .entry(key.to_owned())
            .or_insert_with(|| Record::new(directory.join(key)))
            .add(Artifact::File(entry.path()), FileStats::from(&metadata)?);
        }
      }
    }
    Ok(records.into_values().collect())
  }

  fn desktop_session(&self, path: &Path) -> io::Result<Vec<Record>> {
    let mut records = Vec::new();
    if let Some(panes) = self.read_directory(path)? {
      for pane in panes {
        let pane = pane?;
        if pane.file_name().to_str().is_some_and(digest_key) {
          let path = pane.path();
          if let Some(stats) = self.directory_stats(&path, DirectoryKind::Pane)? {
            let mut record = Record::new(path.clone());
            record.kind = RecordKind::LiveDesktop;
            record.add(Artifact::Directory(path), stats);
            records.push(record);
          }
        }
      }
    }
    Ok(records)
  }

  fn desktop_archives(&self) -> io::Result<Vec<Record>> {
    let root = &self.root;
    let directory = root.join(DESKTOP_ARCHIVES);
    let mut records: BTreeMap<_, _> = self
      .files(&root.join("desktop/archives"), FileKind::Archive)?
      .into_iter()
      .map(|record| {
        // The standalone and desktop-cache archive names use the same key.
        let key = record
          .key
          .file_name()
          .expect("archive has a key")
          .to_owned();
        (key, record)
      })
      .collect();
    if self.locks_desktop_store()
      && let Some(entries) = self.read_directory(&directory)?
    {
      for entry in entries {
        let entry = entry?;
        let filename = entry.file_name();
        let Some(filename) = filename.to_str() else {
          continue;
        };
        if archive_staging_directory(filename) {
          let path = entry.path();
          let metadata = fs::symlink_metadata(&path)?;
          if private_fs::is_directory(&metadata)
            && stale(&metadata)?
            && self
              .directory_stats(&path, DirectoryKind::Archive)?
              .is_some_and(|stats| {
                stats
                  .modified
                  .is_none_or(|modified| modified.elapsed().is_ok_and(|age| age >= STAGING_GRACE))
              })
          {
            self.remove_directory(&path)?;
          }
          continue;
        }
        let Some(key) = archive_directory_key(filename) else {
          continue;
        };
        let path = entry.path();
        if let Some(stats) = self.directory_stats(&path, DirectoryKind::Archive)? {
          records
            .entry(key.into())
            .or_insert_with(|| Record::new(directory.join(key)))
            .add(Artifact::Directory(path), stats);
        }
      }
    }
    Ok(records.into_values().collect())
  }

  fn directory_stats(&self, path: &Path, kind: DirectoryKind) -> io::Result<Option<FileStats>> {
    let Some(entries) = self.read_directory(path)? else {
      return Ok(None);
    };
    let mut stats = FileStats::default();
    for entry in entries {
      let entry = entry?;
      let name = entry.file_name();
      let Some(name) = name.to_str() else {
        return Ok(None);
      };
      if kind == DirectoryKind::Archive && digest_key(name) {
        let Some(pane) = self.directory_stats(&entry.path(), DirectoryKind::Pane)? else {
          return Ok(None);
        };
        stats.extend(pane);
      } else if kind.owns_file(name) {
        let Some(metadata) = regular_file(&entry)? else {
          return Ok(None);
        };
        stats.extend(FileStats::from(&metadata)?);
      } else {
        // A directory with an unexpected entry cannot be removed as a cache record.
        return Ok(None);
      }
    }
    Ok(Some(stats))
  }

  fn rotate(&self, records: &mut [Record], limit: u64) {
    let mut total = total_bytes(records);
    if total <= limit {
      return;
    }
    records.sort_unstable_by(|left, right| {
      (left.stats.modified, &left.key).cmp(&(right.stats.modified, &right.key))
    });
    for record in records {
      if total <= limit {
        break;
      }
      let before = record.stats.bytes;
      if before > 0 {
        // Rewriting a history file on every small append would keep it at
        // the exact limit with no room for the next event. Allow modest
        // headroom within the current live record before considering others.
        let headroom = (limit / 32).min(2 * MIB);
        // A damaged or inaccessible record keeps its previous estimate and
        // leaves the remaining entries eligible for rotation.
        let Ok(stats) = self.reclaim(record, (total - limit).saturating_add(headroom)) else {
          continue;
        };
        record.stats = stats;
        total = total
          .saturating_sub(before)
          .saturating_add(record.stats.bytes);
      }
    }
  }

  fn reclaim(&self, record: &Record, extra_bytes: u64) -> io::Result<FileStats> {
    match record.kind {
      RecordKind::Saved => {
        self.remove(record)?;
        Ok(FileStats::default())
      }
      RecordKind::LegacyCheckpoint => Ok(record.stats),
      RecordKind::LiveDesktop => {
        crate::cache::trim_live_history(&record.key, extra_bytes)?;
        Ok(
          self
            .directory_stats(&record.key, DirectoryKind::Pane)?
            .unwrap_or(record.stats),
        )
      }
      RecordKind::LiveTui => {
        let files = record
          .artifacts
          .iter()
          .filter_map(|artifact| match artifact {
            Artifact::File(path) => Some(path.clone()),
            Artifact::Directory(_) => None,
          })
          .collect::<Vec<_>>();
        crate::history_cache::trim_live_history(&files, extra_bytes)?;
        let mut stats = FileStats::default();
        for path in files {
          match fs::symlink_metadata(path) {
            Ok(metadata) if private_fs::is_owned_file(&metadata) => {
              stats.extend(FileStats::from(&metadata)?);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
          }
        }
        Ok(stats)
      }
    }
  }

  fn remove(&self, record: &Record) -> io::Result<()> {
    // Retire fallback formats before their preferred version. A crash must
    // not bring an evicted archive back through a legacy recovery path.
    let mut artifacts = record.artifacts.iter().collect::<Vec<_>>();
    artifacts.sort_by_key(|artifact| artifact.primary());
    for artifact in artifacts {
      let result = match artifact {
        Artifact::Directory(directory) => self.remove_directory(directory),
        Artifact::File(path) => fs::remove_file(path),
      };
      match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        other => other?,
      }
    }
    Ok(())
  }

  fn remove_directory(&self, directory: &Path) -> io::Result<()> {
    let rotation = self.root.join(ROTATION_DIR);
    match private_fs::create_directory(&rotation) {
      Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
      other => other?,
    }
    if !private_fs::is_directory(&fs::symlink_metadata(&rotation)?) {
      return Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "invalid client history rotation directory",
      ));
    }
    let retired = rotation.join(uuid::Uuid::new_v4().to_string());
    // Remove the directory from the application namespace before unlinking
    // its contents so readers never encounter a partly removed archive.
    fs::rename(directory, &retired)?;
    fs::remove_dir_all(retired)
  }

  fn clean_rotated_directories(&self) -> io::Result<()> {
    if let Some(retired) = self.read_directory(&self.root.join(ROTATION_DIR))? {
      for entry in retired {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(uuid_key)
          && private_fs::is_directory(&fs::symlink_metadata(entry.path())?)
        {
          fs::remove_dir_all(entry.path())?;
        }
      }
    }
    Ok(())
  }
}

#[derive(Clone, Copy)]
struct Usage {
  bytes: u64,
  measured_at: u64,
}

impl Usage {
  fn recent(self) -> bool {
    seconds_since_epoch()
      .checked_sub(self.measured_at)
      .is_some_and(|elapsed| elapsed < SWEEP_INTERVAL.as_secs())
  }
}

fn seconds_since_epoch() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs()
}

fn total_bytes(records: &[Record]) -> u64 {
  records
    .iter()
    .fold(0, |bytes, record| bytes.saturating_add(record.stats.bytes))
}

#[derive(Clone, Copy, Default)]
struct FileStats {
  bytes: u64,
  modified: Option<SystemTime>,
}

impl FileStats {
  fn from(metadata: &Metadata) -> io::Result<Self> {
    Ok(Self {
      bytes: metadata.len(),
      modified: Some(metadata.modified()?),
    })
  }

  fn extend(&mut self, files: Self) {
    self.bytes = self.bytes.saturating_add(files.bytes);
    self.modified = self.modified.max(files.modified);
  }
}

struct Record {
  key: PathBuf,
  kind: RecordKind,
  artifacts: Vec<Artifact>,
  stats: FileStats,
}

impl Record {
  fn new(key: PathBuf) -> Self {
    Self {
      key,
      kind: RecordKind::Saved,
      artifacts: Vec::new(),
      stats: FileStats::default(),
    }
  }

  fn add(&mut self, artifact: Artifact, stats: FileStats) {
    self.stats.extend(stats);
    self.artifacts.push(artifact);
  }
}

#[derive(Clone, Copy)]
enum RecordKind {
  Saved,
  LegacyCheckpoint,
  LiveDesktop,
  LiveTui,
}

enum Artifact {
  Directory(PathBuf),
  File(PathBuf),
}

impl Artifact {
  fn primary(&self) -> bool {
    match self {
      Self::Directory(path) => path.extension().is_none(),
      Self::File(path) => path.extension().is_some_and(|ext| ext == "zst"),
    }
  }

  fn tui_presentation(&self) -> bool {
    matches!(self, Self::File(path) if path.file_name()
      .and_then(|name| name.to_str())
      .is_some_and(|name| name.ends_with(".presentation.jsonl")))
  }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectoryKind {
  Archive,
  Pane,
}

impl DirectoryKind {
  fn owns_file(self, name: &str) -> bool {
    match self {
      Self::Archive => {
        matches!(name, "listing.json" | "archive.jsonl.zst")
          || name.strip_prefix(".archive-").is_some_and(uuid_key)
          || atomic_json_temporary(name, "listing.")
      }
      Self::Pane => {
        matches!(name, "current.json" | "history.jsonl")
          || atomic_json_temporary(name, "current.")
          || name
            .strip_suffix(".jsonl")
            .and_then(|stem| {
              stem
                .strip_prefix("history-")
                .or_else(|| stem.strip_prefix("rows-"))
            })
            .is_some_and(uuid_key)
      }
    }
  }
}

fn atomic_json_temporary(name: &str, prefix: &str) -> bool {
  name
    .strip_prefix(prefix)
    .and_then(|name| name.strip_suffix(".tmp"))
    .is_some_and(uuid_key)
}

fn regular_file(entry: &DirEntry) -> io::Result<Option<Metadata>> {
  match fs::symlink_metadata(entry.path()) {
    Ok(metadata) => Ok(private_fs::is_owned_file(&metadata).then_some(metadata)),
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error),
  }
}

fn digest_key(name: &str) -> bool {
  name.len() == 64
    && name
      .bytes()
      .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn uuid_key(name: &str) -> bool {
  name.len() == 36 && uuid::Uuid::parse_str(name).is_ok()
}

#[derive(Clone, Copy)]
enum FileKind {
  History,
  Archive,
}

impl FileKind {
  fn key(self, name: &str) -> Option<&str> {
    let suffixes = match self {
      Self::History => [".snapshot.jsonl", ".presentation.jsonl"],
      Self::Archive => [".jsonl.zst", ".json"],
    };
    suffixes
      .into_iter()
      .find_map(|suffix| name.strip_suffix(suffix))
      .filter(|key| digest_key(key))
  }

  fn staging(self, name: &str) -> bool {
    let prefix = match self {
      Self::History => ".next-",
      Self::Archive => ".archive-",
    };
    name.strip_prefix(prefix).is_some_and(uuid_key)
  }
}

fn stale(metadata: &Metadata) -> io::Result<bool> {
  Ok(
    metadata
      .modified()?
      .elapsed()
      .is_ok_and(|age| age >= STAGING_GRACE),
  )
}

fn archive_directory_key(name: &str) -> Option<&str> {
  if digest_key(name) {
    return Some(name);
  }
  name.strip_suffix(".previous").filter(|key| digest_key(key))
}

fn archive_staging_directory(name: &str) -> bool {
  name
    .strip_suffix(".tmp")
    .and_then(|stem| stem.split_once('.'))
    .is_some_and(|(key, suffix)| digest_key(key) && uuid_key(suffix))
}

#[cfg(test)]
mod tests {
  use super::*;

  struct Fixture(PathBuf);

  impl Fixture {
    fn new() -> Self {
      Self(
        Path::new(env!("CARGO_MANIFEST_DIR"))
          .join("../../target/client-history-retention-tests")
          .join(uuid::Uuid::new_v4().to_string()),
      )
    }

    fn put(&self, relative: impl AsRef<Path>, bytes: usize, time: u64) -> io::Result<PathBuf> {
      let path = self.0.join(relative);
      fs::create_dir_all(path.parent().expect("fixture file has a parent"))?;
      let mut file = private_fs::options()
        .write(true)
        .create_new(true)
        .open(&path)?;
      file.write_all(&vec![0; bytes])?;
      file.set_modified(UNIX_EPOCH + Duration::from_secs(time))?;
      Ok(path)
    }

    fn policy(&self, session_bytes: u64, total_bytes: u64) -> HistoryRetention {
      HistoryRetention::with_limits(self.0.clone(), session_bytes, total_bytes)
    }
  }

  impl Drop for Fixture {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  #[test]
  fn history_limits_are_independent_and_optional() -> serde_json::Result<()> {
    assert!(
      !serde_json::from_str::<HistorySettings>("{}")?
        .history
        .enabled()
    );

    let limits = serde_json::from_str::<HistorySettings>(
      r#"{"selection":{"mouse_release":"copy"},"history":{"session_limit_bytes":512}}"#,
    )?
    .history;
    assert_eq!(limits.session_limit_bytes.map(NonZeroU64::get), Some(512));
    assert_eq!(limits.total_limit_bytes, None);

    let limits = serde_json::from_str::<HistorySettings>(
      r#"{"future":true,"history":{"session_limit_bytes":null,"total_limit_bytes":1024,"future_limit":8}}"#,
    )?.history;
    assert_eq!(limits.session_limit_bytes, None);
    assert_eq!(limits.total_limit_bytes.map(NonZeroU64::get), Some(1024));

    for invalid in [
      r#"{"history":{"total_limit_bytes":0}}"#,
      r#"{"history":{"total_limit_bytes":-1}}"#,
    ] {
      assert!(serde_json::from_str::<HistorySettings>(invalid).is_err());
    }
    Ok(())
  }

  #[test]
  fn archive_rotation_follows_current_config_and_defaults_to_unlimited() -> io::Result<()> {
    let fixture = Fixture::new();
    let root = fixture.0.join("ctmux");
    fs::create_dir_all(&root)?;
    let path = root.join("config.json");
    let policy = HistoryRetention::with_config(root, SettingsFile::in_directory(&fixture.0));
    let old_key = "a".repeat(64);
    let new_key = "b".repeat(64);
    let oldest = fixture.put(format!("ctmux/desktop/archives/{old_key}.json"), 16, 1)?;
    let newest = fixture.put(format!("ctmux/tui/archives/{new_key}.json"), 8, 2)?;

    policy.lock()?.after_archive_write()?;
    assert!(oldest.exists());
    fs::write(&path, r#"{"history":{"session_limit_bytes":1}}"#)?;
    policy.lock()?.maintain()?;
    assert!(oldest.exists());

    fs::write(&path, r#"{"history":{"total_limit_bytes":100}}"#)?;
    policy.lock()?.maintain()?;
    assert!(oldest.exists());
    fs::write(&path, r#"{"history":{"total_limit_bytes":20}}"#)?;
    policy.lock()?.maintain()?;
    assert!(!oldest.exists());
    assert!(newest.exists());

    // A writer with a missing or invalid configuration saves normally. A
    // process sharing its data root must reconcile before applying limits.
    fs::write(&path, r#"{"history":{"total_limit_bytes":0}}"#)?;
    let guard = policy.lock()?;
    guard.before_archive_write()?;
    let restored = fixture.put(format!("ctmux/desktop/archives/{old_key}.json"), 16, 1)?;
    guard.after_archive_write()?;
    assert!(restored.exists());
    assert!(guard.read_usage()?.is_none());
    drop(guard);

    let settings = r#"{"history":{"total_limit_bytes":20}}"#;
    fs::write(&path, settings)?;
    policy.lock()?.maintain()?;
    assert!(!restored.exists());
    assert!(newest.exists());
    assert_eq!(fs::read_to_string(path)?, settings);
    Ok(())
  }

  #[test]
  fn live_limits_trim_oldest_rows_and_keep_live_checkpoints() -> io::Result<()> {
    use crate::history_cache::{CachedScrollback, HistoryCache};
    use ctmux_proto::{
      TERMINAL_CHECKPOINT_FORMAT, TERMINAL_CHECKPOINT_FORMAT_VERSION, TerminalCheckpoint,
      TerminalHistoryRow, TerminalSize,
    };
    use sha2::{Digest as _, Sha256};

    let fixture = Fixture::new();
    let root = fixture.0.join(TUI_LIVE);
    let cache = HistoryCache::new(root.clone(), "test host".to_owned());
    let row = |text: &str| TerminalHistoryRow {
      text: text.repeat(12),
      wrapped: false,
      styles: Vec::new(),
    };
    let preview = CachedScrollback {
      checkpoint: TerminalCheckpoint {
        format: TERMINAL_CHECKPOINT_FORMAT.into(),
        format_version: TERMINAL_CHECKPOINT_FORMAT_VERSION,
        sequence: 4,
        terminal_size: TerminalSize::default(),
        payload: b"screen".to_vec(),
        input_prefix: Vec::new(),
      },
      rows: vec![row("old"), row("new")],
      generation: 2,
      scrollback_limit: 100,
      history_gap: false,
    };
    cache.save_presentation("session", "older pane", &preview)?;
    cache.save_presentation("session", "newer pane", &preview)?;
    let older = hex::encode(Sha256::digest("older pane"));
    let session_dir = fs::read_dir(root)?.next().expect("saved session")?.path();
    let mut bytes = 0;
    for file in fs::read_dir(session_dir)? {
      let file = file?;
      let timestamp = if file.file_name().to_string_lossy().starts_with(&older) {
        10
      } else {
        20
      };
      File::options()
        .write(true)
        .open(file.path())?
        .set_modified(UNIX_EPOCH + Duration::from_secs(timestamp))?;
      bytes += file.metadata()?.len();
    }
    {
      fixture.policy(bytes - 25, 0).lock()?.maintain()?;
      let trimmed = cache.load_presentation("session", "older pane")?.unwrap();
      assert_eq!(trimmed.checkpoint, preview.checkpoint);
      assert_eq!(trimmed.rows, vec![row("new")]);
      assert!(trimmed.history_gap);
      assert_eq!(
        cache.load_presentation("session", "newer pane")?,
        Some(preview)
      );
    }

    // Step through an overage that cannot be reclaimed, leaving both screens.
    let guard = fixture.policy(1, 1).lock()?;
    guard.after_archive_write()?;
    for pane in ["older pane", "newer pane"] {
      let saved = cache.load_presentation("session", pane)?.unwrap();
      assert_eq!(saved.rows, [] as [TerminalHistoryRow; 0]);
      assert_eq!(saved.checkpoint.payload, b"screen");
    }
    assert!(guard.read_usage()?.unwrap().bytes > 1);
    Ok(())
  }

  #[test]
  fn sweep_only_cleans_stale_known_staging_files() -> io::Result<()> {
    let fixture = Fixture::new();
    let id = uuid::Uuid::new_v4();
    let pane = "a".repeat(64);
    let old_history = fixture.put(format!("{TUI_LIVE}/{pane}/.next-{id}"), 16, 1)?;
    let old_desktop_archive = fixture.put(format!("desktop/archives/.archive-{id}"), 16, 1)?;
    let fresh_tui_archive = fixture.put(
      format!("tui/archives/.archive-{id}"),
      16,
      seconds_since_epoch(),
    )?;
    let unrelated = fixture.put(format!("tui/archives/.other-{id}"), 16, 1)?;
    fixture.policy(64, 64).lock()?.maintain()?;
    assert!(!old_history.exists());
    assert!(!old_desktop_archive.exists());
    assert!(fresh_tui_archive.exists());
    assert!(unrelated.exists());
    Ok(())
  }

  #[test]
  fn profile_limit_counts_legacy_and_current_archive_formats() -> io::Result<()> {
    let fixture = Fixture::new();
    let earliest = "a".repeat(64);
    let old_pane = "b".repeat(64);
    let newest = "c".repeat(64);
    let oldest_legacy_archive = fixture.put(format!("desktop/archives/{earliest}.json"), 5, 10)?;
    let oldest_archive = fixture.put(format!("desktop/archives/{earliest}.jsonl.zst"), 8, 11)?;
    let archive_directory = fixture.put(
      format!("{DESKTOP_ARCHIVES}/{earliest}/archive.jsonl.zst"),
      5,
      12,
    )?;
    let recovery_copy = fixture.put(
      format!("{DESKTOP_ARCHIVES}/{earliest}.previous/archive.jsonl.zst"),
      4,
      9,
    )?;
    let old_flat_tui = fixture.put(format!("{TUI_LIVE}/{old_pane}.snapshot.jsonl"), 10, 20)?;
    let old_checkpoint = fixture.put(format!("{TUI_LIVE}/{earliest}.presentation.jsonl"), 15, 8)?;
    let new_live_tui = fixture.put(
      format!("{TUI_LIVE}/{newest}/{newest}.presentation.jsonl"),
      12,
      30,
    )?;
    let new_archive = fixture.put(format!("tui/archives/{newest}.jsonl.zst"), 10, 40)?;
    let unrelated = fixture.put("tui/archives/notes.txt", 80, 0)?;
    let server_history = fixture.put("workspaces/default.history/journal.sqlite3", 100, 0)?;

    let guard = fixture.policy(64, 39).lock()?;
    guard.after_archive_write()?;

    assert!(!oldest_legacy_archive.exists());
    assert!(!oldest_archive.exists());
    assert!(!archive_directory.exists());
    assert!(!recovery_copy.exists());
    assert!(!old_flat_tui.exists());
    assert!(old_checkpoint.exists());
    assert!(new_live_tui.exists());
    assert!(new_archive.exists());
    assert!(unrelated.exists());
    assert!(server_history.exists());
    assert_eq!(
      guard.read_usage()?.expect("sweep published estimate").bytes,
      37
    );
    Ok(())
  }

  #[test]
  fn profile_growth_enforces_total_before_periodic_sweep() -> io::Result<()> {
    let fixture = Fixture::new();
    let pane = "a".repeat(64);
    let session = Path::new(TUI_LIVE).join(&pane);
    let old_archive = fixture.put(format!("tui/archives/{pane}.jsonl.zst"), 8, 10)?;
    let policy = fixture.policy(15, 16);
    {
      let guard = policy.lock()?;
      guard.maintain()?;
    }
    let guard = policy.lock()?;
    assert!(guard.read_usage()?.is_some_and(Usage::recent));
    let before = guard.before_live_write(&fixture.0.join(&session))?;
    let live = fixture.put(session.join(format!("{pane}.presentation.jsonl")), 11, 20)?;
    guard.after_live_write(&fixture.0.join(session), before)?;
    assert!(!old_archive.exists());
    assert!(live.exists());
    assert_eq!(
      guard.read_usage()?.expect("sweep published estimate").bytes,
      11
    );
    Ok(())
  }

  #[test]
  fn malformed_live_history_does_not_prevent_other_rotation() -> io::Result<()> {
    let fixture = Fixture::new();
    let pane = "a".repeat(64);
    let malformed = fixture.put(format!("{TUI_LIVE}/{pane}/{pane}.snapshot.jsonl"), 8, 10)?;
    let archive = fixture.put(format!("tui/archives/{pane}.jsonl.zst"), 8, 20)?;
    let guard = fixture.policy(15, 9).lock()?;
    guard.maintain()?;
    assert!(malformed.exists());
    assert!(!archive.exists());
    assert_eq!(guard.read_usage()?.unwrap().bytes, 8);
    Ok(())
  }

  #[test]
  fn failed_write_forces_the_next_process_to_reconcile_actual_usage() -> io::Result<()> {
    let fixture = Fixture::new();
    let old = "a".repeat(64);
    let new = "b".repeat(64);
    let old = fixture.put(format!("tui/archives/{old}.jsonl.zst"), 6, 10)?;
    let policy = fixture.policy(10, 10);
    let unfinished = {
      let guard = policy.lock()?;
      guard.maintain()?;
      guard.before_archive_write()?;
      fixture.put(format!("desktop/archives/{new}.jsonl.zst"), 7, 20)?
    };

    let guard = policy.lock()?;
    assert!(guard.read_usage()?.is_none());
    guard.maintain()?;
    assert!(!old.exists());
    assert!(unfinished.exists());
    assert_eq!(
      guard.read_usage()?.expect("sweep published estimate").bytes,
      7
    );
    Ok(())
  }

  #[test]
  fn profile_lock_holds_the_legacy_desktop_lock() -> io::Result<()> {
    let fixture = Fixture::new();
    let guard = fixture.policy(1, 1).lock()?;
    let file = private_fs::options()
      .read(true)
      .write(true)
      .open(fixture.0.join(DESKTOP_STORE).join("store.lock"))?;
    file
      .try_lock()
      .expect_err("profile guard holds the desktop lock");
    drop(guard);
    file
      .try_lock()
      .expect("profile guard released desktop lock");
    file.unlock()
  }

  #[cfg(unix)]
  #[test]
  fn rotation_leaves_directory_and_file_links_untouched() -> io::Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let key = "a".repeat(64);
    let outside = fixture.put("unmanaged/foreign", 50, 10)?;
    symlink(fixture.0.join("unmanaged"), fixture.0.join("desktop"))?;
    let safe = fixture.put(format!("tui/archives/{key}.jsonl.zst"), 5, 30)?;
    let linked = fixture.0.join("tui/archives").join(format!("{key}.json"));
    symlink(&outside, &linked)?;
    let guard = fixture.policy(1, 1).lock()?;
    guard.maintain()?;
    assert!(!safe.exists());
    assert!(linked.is_symlink());
    assert!(outside.exists());
    Ok(())
  }
}
