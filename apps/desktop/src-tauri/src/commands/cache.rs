use crate::{
  dto::{ConnectionTargetDto, TerminalCheckpointDto},
  error::{CommandErrorDto, CommandResult},
  state::AppState,
};
use ctmux_client::{
  AttachmentEvent,
  cache::{CacheIdentity, CacheStore, CacheWriteScope},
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
  history_gap: bool,
}
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CacheResponse {
  Loaded {
    cache: Option<CachedPresentationDto>,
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
      } => {
        let cache = store
          .load(&host_key, &session_id, terminal_id.as_deref())?
          .map(|cache| CachedPresentationDto {
            terminal_id: cache.terminal_id,
            checkpoint: cache.checkpoint.into(),
            history: cache.history,
            history_gap: cache.history_gap,
          });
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
