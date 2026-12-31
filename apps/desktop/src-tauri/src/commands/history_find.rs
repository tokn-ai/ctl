//! Local-only queries. Look up the actor under the caller's window label
//! before touching any saved terminal content.
use crate::{
  error::{CommandErrorDto, CommandResult},
  state::AppState,
};
use ctmux_proto::TerminalHistoryRow;
use serde::{Deserialize, Serialize};
use tauri::{State, WebviewWindow};

#[derive(Deserialize)]
pub struct Request {
  attachment_id: String,
  find_id: u32,
  action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Action {
  Search {
    snapshot_id: String,
    term: String,
    case_sensitive: bool,
    whole_word: bool,
  },
  Page {
    snapshot_id: String,
    first: usize,
    count: usize,
  },
  Release,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Response {
  Matches { ranges: Vec<i32> },
  Page { rows: Vec<TerminalHistoryRow> },
}

#[tauri::command]
pub async fn attachment_history_find(
  window: WebviewWindow,
  state: State<'_, AppState>,
  request: Request,
) -> CommandResult<Option<Response>> {
  dispatch(&state, window.label(), request).await
}

pub(crate) async fn dispatch(
  state: &AppState,
  window_label: &str,
  request: Request,
) -> CommandResult<Option<Response>> {
  let actor = state.actor(window_label, &request.attachment_id)?;
  let history = &actor.history_find;
  let id = request.find_id;
  let snapshot = match &request.action {
    Action::Release => {
      history.release(id);
      return Ok(None);
    }
    Action::Search { snapshot_id, .. } | Action::Page { snapshot_id, .. } => snapshot_id.clone(),
  };
  let Some(view) = history.window(id, &snapshot) else {
    return Ok(None);
  };
  // Search never joins the presentation queue or holds an actor lock.
  let response = tokio::task::spawn_blocking(move || match request.action {
    Action::Search {
      term,
      case_sensitive,
      whole_word,
      ..
    } => view
      .search(&term, case_sensitive, whole_word)
      .map(|ranges| Response::Matches { ranges }),
    Action::Page { first, count, .. } => {
      view.page(first, count).map(|rows| Response::Page { rows })
    }
    Action::Release => unreachable!(),
  })
  .await
  .map_err(CommandErrorDto::backend)?;
  Ok(history.window(id, &snapshot).and(response))
}
