//! Schedules durable workspace writes separately from terminal delivery.

use crate::{
  session::{SessionManager, workspace::SavedWorkspace},
  workspace_store::Store,
};
use sha2::{Digest as _, Sha256};
use std::{
  io,
  path::{Path, PathBuf},
  sync::{Arc, Mutex, MutexGuard, PoisonError},
  time::Duration,
};

const SAVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
struct State {
  saved_revision: u64,
  frozen: bool,
}

pub(crate) struct Workspace {
  store: Store,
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
      store: Store::new(path),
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
      if let Some(saved) = workspace.store.load::<SavedWorkspace>()? {
        sessions.restore_workspace(saved)?;
      }
      Ok(())
    })
    .await
    .map_err(io::Error::other)?
  }

  pub(crate) async fn maintain(self: &Arc<Self>, sessions: &SessionManager) {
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
      self.store.save(&sessions.capture_workspace()?)?;
      // Concurrent changes may have made it into the snapshot. Recording
      // the revision from before capture keeps any later change pending.
      state.saved_revision = revision;
    }
    Ok(())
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
