//! Client-owned, read-only session records. No daemon connection is involved.
use crate::history_retention::{HistoryRetention, RetentionGuard};
use ctmux_core::history_archive::{Archive, ArchiveInfo, ArchivePane, read_archive, save_archive};
use ctmux_proto::TerminalHistoryRow;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
  fs, io,
  path::{Path, PathBuf},
  time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivedPane {
  pub terminal_id: String,
  pub reason: String,
  pub lines: Vec<String>,
  #[serde(default)]
  pub history_gap: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionArchive {
  pub session_id: String,
  pub name: String,
  pub host_key: String,
  pub archived_at_ms: u64,
  pub expires_at_ms: u64,
  pub terminals: Vec<ArchivedPane>,
}

fn now_ms() -> u64 {
  u64::try_from(
    SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default()
      .as_millis(),
  )
  .unwrap_or(u64::MAX)
}

pub struct ArchiveStore {
  directory: PathBuf,
  retention: Option<HistoryRetention>,
}

impl ArchiveStore {
  /// Opens a client-specific local store, without contacting a daemon.
  /// # Errors
  /// Returns an error when the current user's home directory is unavailable.
  pub fn for_client(client: &str) -> io::Result<Self> {
    let profile = ctl_core::paths::directory()?;
    Ok(Self {
      directory: profile.join("ctmux").join(client).join("archives"),
      retention: Some(HistoryRetention::for_profile(&profile)),
    })
  }

  #[must_use]
  pub fn new(directory: PathBuf) -> Self {
    Self {
      directory,
      retention: None,
    }
  }

  fn lock(&self) -> io::Result<Option<RetentionGuard>> {
    self
      .retention
      .as_ref()
      .map(HistoryRetention::lock)
      .transpose()
  }

  /// Retains terminal output saved by a client using the legacy record type.
  /// # Errors
  /// Returns filesystem or serialization errors.
  pub fn save(&self, archive: SessionArchive) -> io::Result<()> {
    let retention = self.lock()?;
    let mut compact = Archive::from(archive);
    let host = compact.info.host_key.as_deref().unwrap_or_default();
    if let Some(mut previous) = self.open(host, &compact.info.session_id)? {
      if previous.info.layout.is_some() {
        // An attachment can observe session termination after another client
        // saved the daemon's complete pane set. Keep the already finalized panes.
        let pane_count = previous.panes.len();
        for pane in compact.panes {
          if !previous
            .panes
            .iter()
            .any(|saved| saved.terminal_id == pane.terminal_id)
          {
            previous.panes.push(pane);
          }
        }
        return if previous.panes.len() == pane_count {
          Ok(())
        } else {
          self.publish_compact(previous, retention.as_ref())
        };
      }
      for old in previous.panes {
        if let Some(pane) = compact
          .panes
          .iter_mut()
          .find(|pane| pane.terminal_id == old.terminal_id)
        {
          if pane.rows.is_empty() {
            pane.rows = old.rows;
            pane.history_gap = old.history_gap;
          }
        } else {
          compact.panes.push(old);
        }
      }
    }
    self.publish_compact(compact, retention.as_ref())
  }

  /// Publishes a complete daemon archive at the host-scoped key.
  /// # Errors
  /// Returns filesystem, validation, or serialization errors.
  pub fn save_compact(&self, archive: Archive) -> io::Result<()> {
    let retention = self.lock()?;
    self.publish_compact(archive, retention.as_ref())
  }

  fn publish_compact(
    &self,
    mut archive: Archive,
    retention: Option<&RetentionGuard>,
  ) -> io::Result<()> {
    if let Some(retention) = retention {
      let _ = retention.before_archive_write();
    }
    fs::create_dir_all(&self.directory)?;
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))?;
    }
    if archive.info.archived_at_ms == 0 {
      archive.info.archived_at_ms = now_ms();
    }
    archive.info.expires_at_ms = Some(0);
    let key = archive_key(
      archive.info.host_key.as_deref().unwrap_or_default(),
      &archive.info.session_id,
    );
    save_archive(&self.directory.join(format!("{key}.jsonl.zst")), &archive)?;
    remove_if_present(self.directory.join(format!("{key}.json")))?;
    if let Some(retention) = retention {
      let _ = retention.after_archive_write();
    }
    Ok(())
  }

  fn open(&self, host_key: &str, session_id: &str) -> io::Result<Option<Archive>> {
    let key = archive_key(host_key, session_id);
    if let Some(file) = open_if_present(&self.directory.join(format!("{key}.jsonl.zst")))? {
      return read_archive(file).map(Some);
    }
    if let Some(file) = open_if_present(&self.directory.join(format!("{key}.json")))? {
      return Ok(Some(
        serde_json::from_reader::<_, SessionArchive>(file)?.into(),
      ));
    }
    Ok(None)
  }

  /// Deletes a client-owned archive in either supported format.
  /// # Errors
  /// Returns a filesystem error.
  pub fn delete(&self, host_key: &str, session_id: &str) -> io::Result<()> {
    let retention = self.lock()?;
    if let Some(retention) = retention.as_ref() {
      let _ = retention.before_archive_write();
    }
    let key = archive_key(host_key, session_id);
    remove_if_present(self.directory.join(format!("{key}.json")))?;
    remove_if_present(self.directory.join(format!("{key}.jsonl.zst")))?;
    if let Some(retention) = retention.as_ref() {
      let _ = retention.after_archive_write();
    }
    Ok(())
  }

  /// Lists records, including legacy records with a former expiry timestamp.
  /// # Errors
  /// Returns filesystem or malformed-record errors.
  pub fn list(&self) -> io::Result<Vec<SessionArchive>> {
    self
      .list_compact()
      .map(|archives| archives.into_iter().map(SessionArchive::from).collect())
  }

  /// Reads compressed and legacy archives as final, styled rows.
  /// # Errors
  /// Returns filesystem or malformed-record errors.
  pub fn list_compact(&self) -> io::Result<Vec<Archive>> {
    if !self.directory.try_exists()? {
      return Ok(Vec::new());
    }
    if let Some(retention) = self.lock()? {
      let _ = retention.maintain();
    }
    // A rotation may unlink an entry while listing. Keep each open file alive
    // while decoding it without holding the shared profile lock.
    let entries = match fs::read_dir(&self.directory) {
      Ok(entries) => entries,
      Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
      Err(error) => return Err(error),
    };
    let mut archives = Vec::new();
    for entry in entries {
      let path = entry?.path();
      let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        continue;
      };
      let archive = if name.ends_with(".jsonl.zst") {
        let Some(file) = open_if_present(&path)? else {
          continue;
        };
        read_archive(file)?
      } else if let Some(key) = name.strip_suffix(".json") {
        if self
          .directory
          .join(format!("{key}.jsonl.zst"))
          .try_exists()?
        {
          continue;
        }
        let Some(file) = open_if_present(&path)? else {
          continue;
        };
        serde_json::from_reader::<_, SessionArchive>(file)?.into()
      } else {
        continue;
      };
      archives.push(archive);
    }
    archives.sort_by_key(|archive| std::cmp::Reverse(archive.info.archived_at_ms));
    Ok(archives)
  }
}

fn open_if_present(path: &Path) -> io::Result<Option<fs::File>> {
  match fs::File::open(path) {
    Ok(file) => Ok(Some(file)),
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error),
  }
}

fn archive_key(host_key: &str, session_id: &str) -> String {
  hex::encode(Sha256::digest(format!("{host_key}\0{session_id}")))
}

fn remove_if_present(path: PathBuf) -> io::Result<()> {
  match fs::remove_file(path) {
    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
    result => result,
  }
}

impl From<SessionArchive> for Archive {
  fn from(archive: SessionArchive) -> Self {
    Self {
      info: ArchiveInfo {
        session_id: archive.session_id,
        name: archive.name,
        archived_at_ms: archive.archived_at_ms,
        layout: None,
        host_key: Some(archive.host_key),
        reason: None,
        expires_at_ms: Some(archive.expires_at_ms),
      },
      panes: archive
        .terminals
        .into_iter()
        .map(ArchivePane::from)
        .collect(),
    }
  }
}

impl From<ArchivedPane> for ArchivePane {
  fn from(pane: ArchivedPane) -> Self {
    Self {
      name: pane.terminal_id.clone(),
      terminal_id: pane.terminal_id,
      size: None,
      cwd: None,
      reason: Some(pane.reason),
      history_gap: pane.history_gap,
      rows: pane
        .lines
        .into_iter()
        .map(|text| TerminalHistoryRow {
          text: text
            .chars()
            .filter(|character| !character.is_control())
            .collect(),
          wrapped: false,
          styles: Vec::new(),
        })
        .collect(),
    }
  }
}

impl From<Archive> for SessionArchive {
  fn from(archive: Archive) -> Self {
    Self {
      session_id: archive.info.session_id,
      name: archive.info.name,
      host_key: archive.info.host_key.unwrap_or_default(),
      archived_at_ms: archive.info.archived_at_ms,
      expires_at_ms: archive.info.expires_at_ms.unwrap_or_default(),
      terminals: archive
        .panes
        .into_iter()
        .map(|pane| ArchivedPane {
          terminal_id: pane.terminal_id,
          reason: pane
            .reason
            .or_else(|| archive.info.reason.clone())
            .unwrap_or_default(),
          history_gap: pane.history_gap,
          lines: pane.rows.into_iter().map(|row| row.text).collect(),
        })
        .collect(),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  struct RotationFixture(PathBuf);

  impl Drop for RotationFixture {
    fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
    }
  }

  #[test]
  fn managed_archive_write_rotates_the_oldest_client_record() -> io::Result<()> {
    let fixture = RotationFixture(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/client-history-archive-tests")
        .join(uuid::Uuid::new_v4().to_string()),
    );
    let record = SessionArchive {
      session_id: "session".into(),
      name: "shell".into(),
      host_key: "fixture".into(),
      archived_at_ms: 0,
      expires_at_ms: 0,
      terminals: vec![ArchivedPane {
        terminal_id: "pane".into(),
        reason: "Exited".into(),
        lines: vec!["terminal history".into()],
        history_gap: false,
      }],
    };
    let key = archive_key(&record.host_key, &record.session_id);
    let old_directory = fixture.0.join("desktop/archives");
    let old_archive = old_directory.join(format!("{key}.json"));
    fs::create_dir_all(&old_directory)?;
    let mut old_record = serde_json::to_vec(&record)?;
    let total_limit = 4_096;
    old_record.resize(total_limit, b' ');
    fs::write(&old_archive, old_record)?;
    fs::File::options()
      .write(true)
      .open(&old_archive)?
      .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1))?;

    let store = ArchiveStore {
      directory: fixture.0.join("tui/archives"),
      retention: Some(HistoryRetention::with_limits(
        fixture.0.clone(),
        2_048,
        4_096,
      )),
    };
    store.save(record)?;
    assert!(!old_archive.exists());
    let saved = store.list()?;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].terminals[0].lines, ["terminal history"]);
    Ok(())
  }

  #[test]
  fn legacy_panes_have_no_synthetic_gap_and_new_gaps_round_trip() {
    let mut pane: ArchivedPane =
      serde_json::from_str(r#"{"terminal_id":"old","reason":"ended","lines":["kept"]}"#).unwrap();
    assert!(!pane.history_gap);
    pane.history_gap = true;
    let decoded: ArchivedPane =
      serde_json::from_value(serde_json::to_value(&pane).unwrap()).unwrap();
    assert!(decoded.history_gap);
    assert_eq!(decoded.lines, ["kept"]);
  }

  #[test]
  fn local_records_survive_restart_are_host_scoped_and_require_deletion() -> io::Result<()> {
    let directory =
      std::env::temp_dir().join(format!("ctmux-client-archives-{}", uuid::Uuid::new_v4()));
    let store = ArchiveStore::new(directory.clone());
    let record = SessionArchive {
      session_id: "missing-session".into(),
      name: "old shell".into(),
      host_key: "offline-host".into(),
      archived_at_ms: 0,
      expires_at_ms: 0,
      terminals: vec![ArchivedPane {
        terminal_id: "pane".into(),
        reason: "Missing".into(),
        lines: vec!["final output".into()],
        history_gap: false,
      }],
    };
    store.save(record.clone())?;
    let mut canonical = Archive::from(record.clone());
    canonical.info.layout = Some(ctmux_proto::ViewLayout::Terminal {
      terminal_id: "pane".into(),
    });
    canonical.panes[0].rows[0]
      .styles
      .push(ctmux_proto::TerminalHistoryStyleSpan {
        start: 0,
        length: 5,
        style: ctmux_proto::TerminalStyle {
          bold: true,
          ..Default::default()
        },
      });
    store.save_compact(canonical.clone())?;
    let mut fallback = record.clone();
    fallback.terminals[0].lines = vec!["short local output".into()];
    fallback.terminals.push(ArchivedPane {
      terminal_id: "ended-pane".into(),
      reason: "Exited".into(),
      lines: vec!["previously ended output".into()],
      history_gap: false,
    });
    store.save(fallback)?;
    let final_record = store.open("offline-host", "missing-session")?.unwrap();
    assert_eq!(final_record.info.layout, canonical.info.layout);
    assert_eq!(final_record.panes[0], canonical.panes[0]);
    assert_eq!(
      final_record.panes[1].rows[0].text,
      "previously ended output"
    );
    store.save(SessionArchive {
      host_key: "another-host".into(),
      ..record
    })?;
    let reopened = ArchiveStore::new(directory.clone());
    let archives = reopened.list()?;
    assert_eq!(archives.len(), 2);
    assert_eq!(archives[0].terminals[0].lines, ["final output"]);
    assert_eq!(archives[0].expires_at_ms, 0);
    let mut legacy = archives[0].clone();
    legacy.host_key = "legacy-host".into();
    legacy.expires_at_ms = 1;
    let key = archive_key(&legacy.host_key, &legacy.session_id);
    fs::write(
      directory.join(format!("{key}.json")),
      serde_json::to_vec(&legacy)?,
    )?;
    assert_eq!(reopened.list()?.len(), 3);
    assert_eq!(
      reopened
        .open("legacy-host", "missing-session")?
        .unwrap()
        .info
        .expires_at_ms,
      Some(1)
    );
    reopened.delete("legacy-host", "missing-session")?;
    assert_eq!(reopened.list()?.len(), 2);
    reopened.delete("offline-host", "missing-session")?;
    assert_eq!(reopened.list()?.len(), 1);
    reopened.delete("another-host", "missing-session")?;
    assert_eq!(
      reopened
        .list()?
        .into_iter()
        .map(|archive| (archive.host_key, archive.session_id))
        .collect::<Vec<_>>(),
      Vec::<(String, String)>::new()
    );
    fs::remove_dir_all(directory)
  }
}
