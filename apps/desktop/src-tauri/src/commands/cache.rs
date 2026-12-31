use crate::{
  dto::{ConnectionTargetDto, TerminalCheckpointDto},
  error::{CommandErrorDto, CommandResult},
  state::AppState,
};
use ctmux_client::{
  AttachmentEvent,
  cache::{CacheIdentity, CacheStore, CacheView, CacheWriteScope, CachedPresentation},
  session::{SessionClient, SessionId},
};
use ctmux_proto::ViewLayout;
use serde::{Deserialize, Serialize};
use std::{
  sync::{Arc, Mutex, PoisonError},
  time::Duration,
};
use tauri::{State, WebviewWindow};

#[derive(Deserialize)]
pub struct CacheRequest {
  action: CacheAction,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CacheAction {
  Load {
    host_key: String,
    session_id: String,
    terminal_id: Option<String>,
    #[serde(default)]
    full_history: bool,
  },
  Archive {
    host_key: String,
    session_id: String,
    reason: String,
    layout: Option<ViewLayout>,
    target: Option<Box<ConnectionTargetDto>>,
    #[serde(default)]
    mode: ArchiveMode,
  },
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveMode {
  #[default]
  CloseTab,
  BeforeTerminate,
  Finish,
  UseSaved,
}

#[derive(Serialize)]
pub struct CachedPresentationDto {
  terminal_id: String,
  checkpoint: TerminalCheckpointDto,
  history: Vec<String>,
  history_deferred: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  rows: Option<Vec<ctmux_proto::TerminalHistoryRow>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  history_generation: Option<String>,
  history_gap: bool,
  history_limited: bool,
}

impl From<CachedPresentation> for CachedPresentationDto {
  fn from(cache: CachedPresentation) -> Self {
    Self {
      terminal_id: cache.terminal_id,
      checkpoint: cache.checkpoint.into(),
      history: cache.history,
      history_deferred: cache.history_deferred,
      rows: cache.rows,
      history_generation: cache.history_generation.map(|value| value.to_string()),
      history_gap: cache.history_gap,
      history_limited: cache.history_limited,
    }
  }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CacheResponse {
  Loaded {
    cache: Option<Box<CachedPresentationDto>>,
  },
  Archived {
    #[serde(skip_serializing_if = "Option::is_none")]
    daemon_snapshot: Option<bool>,
  },
}

#[tauri::command]
pub async fn session_cache(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: CacheRequest,
) -> CommandResult<CacheResponse> {
  let transition = if matches!(&request.action, CacheAction::Archive { .. }) {
    Some(state.window_transition(window.label()))
  } else {
    None
  };
  let _transition_guard = match &transition {
    Some(transition) => Some(transition.lock().await),
    None => None,
  };
  let received = if let CacheAction::Archive {
    host_key,
    session_id,
    target,
    mode,
    ..
  } = &request.action
  {
    if *mode != ArchiveMode::BeforeTerminate {
      state
        .detach_session(window.label(), host_key, session_id)
        .await?;
    }
    match target {
      Some(target) => tokio::time::timeout(Duration::from_secs(2), async {
        let stream = crate::transport::connect_existing(target).await?;
        SessionClient::new(stream, super::client_identity())
          .archive(SessionId(session_id.clone()))
          .await
          .map_err(CommandErrorDto::client)
      })
      .await
      .ok()
      .and_then(Result::ok)
      .flatten(),
      None => None,
    }
  } else {
    None
  };
  tokio::task::spawn_blocking(move || {
    let store = CacheStore::for_client("desktop")?;
    match request.action {
      CacheAction::Load {
        host_key,
        session_id,
        terminal_id,
        full_history,
      } => {
        let view = if full_history {
          CacheView::Scrollback
        } else {
          CacheView::Preview
        };
        let cache = store
          .load_view(&host_key, &session_id, terminal_id.as_deref(), view)?
          .map(|cached| Box::new(CachedPresentationDto::from(cached)));
        Ok(CacheResponse::Loaded { cache })
      }
      CacheAction::Archive {
        host_key,
        session_id,
        reason,
        layout,
        mode,
        ..
      } => {
        let discard_live = matches!(mode, ArchiveMode::Finish | ArchiveMode::UseSaved);
        let daemon_snapshot = received.is_some();
        if let Some(archive) = received {
          store.save_received_archive(&host_key, &session_id, &reason, archive, discard_live)?;
        } else if mode != ArchiveMode::UseSaved
          || !store.retire_live_after_archive(&host_key, &session_id)?
        {
          store.archive_cached(&host_key, &session_id, &reason, layout, discard_live)?;
        }
        Ok(CacheResponse::Archived {
          daemon_snapshot: daemon_snapshot.then_some(true),
        })
      }
    }
  })
  .await
  .map_err(CommandErrorDto::backend)?
  .map_err(|error: std::io::Error| CommandErrorDto::new("local_cache_failed", error.to_string()))
}

pub async fn persist_events(
  identity: CacheIdentity,
  events: Vec<AttachmentEvent>,
  scope: Arc<Mutex<CacheWriteScope>>,
) -> CommandResult<()> {
  tokio::task::spawn_blocking(move || {
    let mut scope = scope.lock().unwrap_or_else(PoisonError::into_inner);
    CacheStore::for_client("desktop")?.apply_from_attachment_batch(&identity, &events, &mut scope)
  })
  .await
  .map_err(CommandErrorDto::backend)?
  .map_err(|error: std::io::Error| CommandErrorDto::new("local_cache_failed", error.to_string()))
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctmux_proto::{TerminalCheckpoint, TerminalSize};

  #[test]
  fn preview_preserves_generation_and_distinguishes_retention_from_a_gap() {
    let preview = |history_generation, history_gap, history_limited| {
      let cache = CachedPresentation {
        terminal_id: "pane".into(),
        checkpoint: TerminalCheckpoint {
          format: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT.into(),
          format_version: ctmux_proto::TERMINAL_CHECKPOINT_FORMAT_VERSION,
          sequence: 10,
          terminal_size: TerminalSize::default(),
          payload: Vec::new(),
          input_prefix: Vec::new(),
        },
        history: vec!["line".into()],
        rows: None,
        history_deferred: true,
        history_generation,
        history_gap,
        history_limited,
      };
      serde_json::to_value(CachedPresentationDto::from(cache)).unwrap()
    };
    let limited = preview(Some(u64::MAX), false, true);
    assert_eq!(limited["history_deferred"], true);
    assert!(limited.get("rows").is_none());
    assert_eq!(limited["history_generation"], u64::MAX.to_string());
    assert_eq!(limited["history_gap"], false);
    assert_eq!(limited["history_limited"], true);
    let incomplete = preview(None, true, false);
    assert!(incomplete.get("history_generation").is_none());
    assert_eq!(incomplete["history_gap"], true);
    assert_eq!(incomplete["history_limited"], false);
  }
}
