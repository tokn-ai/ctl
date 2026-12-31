//! Schedules durable workspace writes separately from terminal delivery.

use crate::{
  history_store::HistoryStore,
  session::{SessionManager, workspace::SavedWorkspace},
  workspace_store::{MAX_WORKSPACE_BYTES, Store},
};
use ctmux_core::history_archive::{finalize_rows, write_archive};
use sha2::{Digest as _, Sha256};
use std::{
  collections::VecDeque,
  io,
  path::{Path, PathBuf},
  sync::{Arc, Mutex, MutexGuard, PoisonError},
  time::{Duration, SystemTime, UNIX_EPOCH},
};

const SAVE_INTERVAL: Duration = Duration::from_secs(5);
const COMPACT_INTERVAL: Duration = Duration::from_mins(1);
const ARCHIVE_ROWS_BUDGET: usize = 96 * 1024 * 1024;

#[derive(Default)]
struct State {
  saved_revision: u64,
  frozen: bool,
}

pub(crate) struct Workspace {
  legacy: Store,
  history: HistoryStore,
  data_directory: PathBuf,
  default_endpoint: bool,
  state: Mutex<State>,
}

impl Workspace {
  pub(crate) fn for_endpoint(endpoint: &Path) -> io::Result<Arc<Self>> {
    // The profile lives outside the runtime directory, which can be cleared
    // at logout or boot. The default workspace follows the account. Explicit
    // runtime-directory overrides and custom endpoints each get their own file.
    let default_workspace = ctmux_ipc::uses_default_workspace(endpoint);
    let key = if default_workspace {
      "default".to_owned()
    } else {
      let endpoint = endpoint_key_path(endpoint)?;
      hex::encode(Sha256::digest(endpoint.as_os_str().as_encoded_bytes()))
    };
    let data_directory = std::path::absolute(ctl_core::paths::directory()?)?;
    let path = data_directory
      .join("ctmux/workspaces")
      .join(format!("{key}.json"));
    Ok(Arc::new(Self {
      history: HistoryStore::for_workspace(&path)?,
      legacy: Store::new(path),
      data_directory,
      default_endpoint: default_workspace,
      state: Mutex::default(),
    }))
  }

  pub(crate) fn matches_profile(&self, data_directory: &Path, default_workspace: bool) -> bool {
    self.data_directory == data_directory && self.default_endpoint == default_workspace
  }

  pub(crate) async fn restore(self: &Arc<Self>, sessions: &SessionManager) -> io::Result<()> {
    let workspace = Arc::clone(self);
    let sessions = sessions.clone();
    tokio::task::spawn_blocking(move || {
      sessions.enable_workspace_tracking();
      if let Some(metadata) = workspace.history.workspace()? {
        let saved = serde_json::from_slice::<SavedWorkspace>(&metadata)?;
        sessions.restore_workspace(saved, |_, pane| workspace.history.load(pane))?;
        workspace.retire_inline_checkpoint();
      } else if let Some(mut saved) = workspace.legacy.load::<SavedWorkspace>()? {
        let migrated = saved.migrate_inline_history()?;
        if migrated {
          workspace.record(&saved)?;
        }
        sessions.restore_workspace(saved, |_, pane| workspace.history.load(pane))?;
        if migrated {
          workspace.retire_inline_checkpoint();
        }
      }
      Ok(())
    })
    .await
    .map_err(io::Error::other)?
  }

  pub(crate) fn retire_inline_checkpoint(&self) {
    if self.legacy.retire().is_err() {
      report_unavailable("daemon_workspace_migration_cleanup_failed");
    }
  }

  pub(crate) async fn maintain(self: &Arc<Self>, sessions: &SessionManager) {
    tokio::select! {
      () = self.maintain_saves(sessions) => {},
      () = self.maintain_jsonl() => {},
    }
  }

  async fn maintain_saves(self: &Arc<Self>, sessions: &SessionManager) {
    loop {
      sessions.workspace_changed().await;
      let mut logged_failure = false;
      loop {
        tokio::time::sleep(SAVE_INTERVAL).await;
        if self.flush_async(sessions).await.is_ok() {
          break;
        }
        if !logged_failure {
          report_unavailable("daemon_workspace_save_failed");
          logged_failure = true;
        }
      }
    }
  }

  async fn maintain_jsonl(self: &Arc<Self>) {
    let mut logged_failure = false;
    loop {
      let workspace = Arc::clone(self);
      if tokio::task::spawn_blocking(move || workspace.history.compact())
        .await
        .is_ok_and(|result| result.is_ok())
      {
        logged_failure = false;
      } else if !logged_failure {
        report_unavailable("daemon_history_compaction_failed");
        logged_failure = true;
      }
      tokio::time::sleep(COMPACT_INTERVAL).await;
    }
  }

  pub(crate) async fn flush_async(self: &Arc<Self>, sessions: &SessionManager) -> io::Result<()> {
    let workspace = Arc::clone(self);
    let sessions = sessions.clone();
    tokio::task::spawn_blocking(move || workspace.flush(&sessions))
      .await
      .map_err(io::Error::other)?
  }

  pub(crate) fn flush(&self, sessions: &SessionManager) -> io::Result<()> {
    let mut state = self.state();
    self.save_changed(sessions, &mut state)
  }

  pub(crate) async fn freeze(self: &Arc<Self>, sessions: &SessionManager) -> io::Result<Freeze> {
    let workspace = Arc::clone(self);
    let sessions = sessions.clone();
    tokio::task::spawn_blocking(move || {
      let mut state = workspace.state();
      workspace.save_changed(&sessions, &mut state)?;
      state.frozen = true;
      drop(state);
      Ok(Freeze {
        workspace,
        committed: false,
      })
    })
    .await
    .map_err(io::Error::other)?
  }

  fn save_changed(&self, sessions: &SessionManager, state: &mut State) -> io::Result<()> {
    let revision = sessions.workspace_revision();
    if !state.frozen && state.saved_revision != revision {
      let saved = sessions.capture_workspace()?;
      self.record(&saved)?;
      sessions.acknowledge_workspace_history(&saved);
      // Concurrent changes may have made it into the snapshot. Recording
      // the revision from before capture keeps any later change pending.
      state.saved_revision = revision;
    }
    Ok(())
  }

  fn record(&self, saved: &SavedWorkspace) -> io::Result<()> {
    let metadata = serde_json::to_vec(saved)?;
    if metadata.len() as u64 > MAX_WORKSPACE_BYTES {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "workspace metadata exceeds its size limit",
      ));
    }
    self
      .history
      .record_retaining(&metadata, &saved.history_updates(), &saved.held)
  }

  pub(crate) async fn archive(
    self: &Arc<Self>,
    sessions: &SessionManager,
    session_id: String,
    supports_layers: bool,
  ) -> io::Result<Vec<u8>> {
    let workspace = Arc::clone(self);
    let sessions = sessions.clone();
    tokio::task::spawn_blocking(move || {
      workspace.capture_archive(&sessions, &session_id, supports_layers)
    })
    .await
    .map_err(io::Error::other)?
  }

  fn capture_archive(
    &self,
    sessions: &SessionManager,
    session_id: &str,
    supports_layers: bool,
  ) -> io::Result<Vec<u8>> {
    let mut state = self.state();
    if state.frozen {
      return Err(io::Error::other("terminal workspace is restarting"));
    }
    let revision = sessions.workspace_revision();
    let saved = sessions.capture_workspace()?;
    let archived_at_ms = u64::try_from(
      SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis(),
    )
    .unwrap_or(u64::MAX);
    let mut archive = saved
      .archive_session(session_id, archived_at_ms)
      .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "session ended before archiving"))?;
    self.record(&saved)?;
    sessions.acknowledge_workspace_history(&saved);
    state.saved_revision = revision;
    if !supports_layers
      && matches!(
        archive.info.layout,
        Some(ctmux_proto::ViewLayout::Layers { .. })
      )
    {
      // Historical readers can read every pane without a layout.
      archive.info.layout = None;
    }
    let pane_budget = ARCHIVE_ROWS_BUDGET / archive.panes.len().max(1);
    for pane in &mut archive.panes {
      let mut rows = VecDeque::new();
      let mut retained = 0;
      let mut truncated = false;
      let stored_gap = self
        .history
        .visit_pane(session_id, &pane.terminal_id, |row| {
          // Bound row memory and leave room for JSON escaping and field names.
          let bytes = row.text.len() * 2 + row.styles.len() * 512 + 128;
          retained += bytes;
          rows.push_back((bytes, row.clone()));
          while retained > pane_budget {
            if let Some((removed, _)) = rows.pop_front() {
              retained -= removed;
              truncated = true;
            }
          }
          Ok(())
        })?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "archive is missing a pane"))?;
      pane.history_gap = stored_gap || truncated;
      pane.rows = finalize_rows(rows.into_iter().map(|(_, row)| row));
    }
    drop(state);
    write_archive(Vec::new(), &archive)
  }

  fn state(&self) -> MutexGuard<'_, State> {
    self.state.lock().unwrap_or_else(PoisonError::into_inner)
  }
}

pub(crate) fn report_unavailable(code: &'static str) {
  use ctl_core::observability::{Context, Event, Level, Outcome, diagnostic_event};
  diagnostic_event(
    "53150eae-6ffe-4ee8-b043-e5cec8ab5b83",
    Event::DaemonLifecycle,
    Level::Warn,
    Context::default(),
    Outcome::Failed,
    Some(code),
    None,
  );
}

fn endpoint_key_path(endpoint: &Path) -> io::Result<PathBuf> {
  let endpoint = std::path::absolute(endpoint)?;
  #[cfg(unix)]
  {
    // The daemon has already bound the socket. Resolve directory aliases so
    // a later launcher using the same endpoint loads the same workspace.
    if let Some((parent, name)) = endpoint.parent().zip(endpoint.file_name()) {
      return Ok(parent.canonicalize()?.join(name));
    }
  }
  Ok(endpoint)
}

/// Prevents a restart from saving the empty workspace created by stopping jobs.
pub(crate) struct Freeze {
  workspace: Arc<Workspace>,
  committed: bool,
}

impl Freeze {
  pub(crate) fn commit(mut self) {
    self.committed = true;
  }
}

impl Drop for Freeze {
  fn drop(&mut self) {
    if !self.committed {
      self.workspace.state().frozen = false;
    }
  }
}
