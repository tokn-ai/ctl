use super::{App, LocalTransport, Overlay};
use crate::{Result, deadline, prompt::PaneCommand};
use ctmux_proto::{LeaseKind, PaneAction, PaneEdit, PaneGuard, PaneReceipt, ViewInfo};
use std::time::Duration;
use tokio::time::Instant;

#[derive(Default)]
pub(super) struct UndoStack(Vec<(Instant, PaneReceipt)>);

impl UndoStack {
  pub(super) fn available(&self) -> bool {
    self
      .0
      .last()
      .is_some_and(|(deadline, _)| *deadline > Instant::now())
  }

  fn remember(&mut self, receipt: PaneReceipt) {
    self.0.retain(|(deadline, _)| *deadline > Instant::now());
    self
      .0
      .push((Instant::now() + Duration::from_mins(1), receipt));
  }

  fn last(&self) -> Result<&PaneReceipt> {
    self
      .0
      .last()
      .filter(|(deadline, _)| *deadline > Instant::now())
      .map(|(_, receipt)| receipt)
      .ok_or_else(|| "No recently closed pane to restore".into())
  }
}

fn member(view: &ViewInfo, selector: &str) -> Result<String> {
  let index = selector
    .parse::<usize>()
    .ok()
    .and_then(|n| n.checked_sub(1));
  view
    .terminals
    .iter()
    .enumerate()
    .find(|(i, terminal)| Some(*i) == index || terminal.terminal_id == selector)
    .map(|(_, terminal)| terminal.terminal_id.clone())
    .ok_or_else(|| "No matching pane. Use list-panes for numbers and IDs".into())
}

impl App<'_> {
  pub(super) fn pane_list(&self) -> Vec<String> {
    let mut lines = vec!["Panes · dock-pane NUMBER restores a detached or floating pane".into()];
    if let Some(view) = &self.view {
      for (i, terminal) in view.terminals.iter().enumerate() {
        let id = &terminal.terminal_id;
        let kind = if view.layout.detached().contains(id) {
          "detached"
        } else if view
          .layout
          .floating()
          .iter()
          .any(|pane| &pane.terminal_id == id)
        {
          "floating"
        } else {
          "tiled"
        };
        let marker = if *id == self.focused { '*' } else { ' ' };
        lines.push(format!(
          "{marker}{}  {kind:<8}  {id}  {}",
          i + 1,
          terminal.name
        ));
      }
    }
    lines
  }

  fn pane_guard(&self, view: &ViewInfo) -> PaneGuard {
    let attachment_token = self
      .panes
      .iter()
      .find(|(id, pane)| {
        view.layout.contains_terminal(id)
          && pane.connected
          && pane.control.state().leases().layout.owned_by_client
      })
      .map(|(_, pane)| pane.token.clone());
    PaneGuard {
      view_id: view.view_id.clone(),
      expected_revision: view.revision,
      attachment_token,
    }
  }

  async fn pane_request(&self, command: PaneCommand) -> Result<PaneEdit> {
    if command == PaneCommand::Undo {
      let receipt = self.pane_undo.last()?;
      let ticket = receipt
        .undo
        .as_ref()
        .ok_or("No undo ticket")?
        .ticket
        .clone();
      return Ok(PaneEdit {
        terminal_id: receipt.terminal_id.clone(),
        action: PaneAction::Undo { ticket },
        source: self
          .view
          .as_ref()
          .filter(|view| view.view_id == receipt.view_id)
          .map(|view| self.pane_guard(view)),
        destination: None,
      });
    }
    let view = self.view.as_ref().ok_or("No selected session")?;
    let mut terminal_id = self.focused.clone();
    let mut destination = None;
    let action = match command {
      PaneCommand::Move(side, target) => {
        let anchor_id = if let Some((session, selector)) = target.rsplit_once(':') {
          let anchor_view = self.get_view(session).await?;
          let id = member(&anchor_view, selector)?;
          destination = Some(self.pane_guard(&anchor_view));
          id
        } else {
          member(view, &target)?
        };
        PaneAction::Move {
          anchor_id,
          side,
          percent: 50,
        }
      }
      PaneCommand::Float(bounds) => PaneAction::Float { bounds },
      PaneCommand::Detach => PaneAction::Detach,
      PaneCommand::Close => PaneAction::Close,
      PaneCommand::Dock(selector) => {
        if let Some(selector) = selector {
          terminal_id = member(view, &selector)?;
        } else if !view
          .layout
          .floating()
          .iter()
          .any(|pane| pane.terminal_id == terminal_id)
        {
          terminal_id = view
            .layout
            .detached()
            .first()
            .ok_or("No detached pane to dock")?
            .clone();
        }
        PaneAction::Dock
      }
      PaneCommand::Undo => unreachable!(),
    };
    if terminal_id.is_empty() {
      return Err("No visible pane. Use dock-pane to restore a detached pane".into());
    }
    Ok(PaneEdit {
      terminal_id,
      action,
      source: Some(self.pane_guard(view)),
      destination,
    })
  }

  pub(super) async fn edit_pane(&mut self, command: PaneCommand) -> Result<()> {
    if self.pane_move.is_some() {
      return Err("Waiting for the previous pane move".into());
    }
    let undoing = command == PaneCommand::Undo;
    let edit = self.pane_request(command).await?;
    self.release_mouse().await?;
    let client = self.view_client("edit pane").await?;
    let local = LocalTransport(self.socket.clone());
    let receipt = deadline::request(self.transport.unwrap_or(&local), "edit pane", async {
      Ok(client.edit_pane(edit).await?)
    })
    .await
    .inspect_err(|error| {
      // A process can exit before the undo deadline. Keep earlier tickets
      // accessible, and preserve the current ticket on transport failure.
      if undoing && super::session_not_found(error) {
        self.pane_undo.0.pop();
      }
    })?;
    let closing = receipt.undo.is_some();
    if closing {
      self.pane_undo.remember(receipt.clone());
    } else if undoing {
      self.pane_undo.0.pop();
    }

    self.maintenance.cancel();
    self.divider_drag = None;
    self.pane_labels = None;
    self.overlay = Overlay::None;
    let view = match self.get_view(&receipt.session_id).await {
      Ok(view) => view,
      Err(error) if closing && super::session_not_found(&error) => {
        self.detach().await;
        self.view = None;
        self.copies.clear();
        self.focused.clear();
        self.selected_id.clear();
        self.ended = None;
        self.list().await?;
        return Ok(());
      }
      Err(error) => return Err(error),
    };
    if view.session_id != self.selected_id {
      self.remember_session_switch(&view.session_id);
      self.migrated_panes.clear();
      self.selected_id.clone_from(&view.session_id);
      self.archived_panes.clear();
      self.ended = None;
      self.list().await?;
    }
    if view
      .panes
      .iter()
      .any(|pane| pane.terminal_id == receipt.terminal_id)
    {
      self.focused.clone_from(&receipt.terminal_id);
    }
    self.view = Some(view);
    self.reconcile().await?;
    self.renderer.invalidate();
    if !self
      .panes
      .values()
      .any(|pane| pane.connected && pane.control.state().leases().layout.owned_by_client)
      && let Some(pane) = self
        .panes
        .get_mut(&self.focused)
        .filter(|pane| pane.connected)
    {
      pane.request_lease(LeaseKind::Layout, true);
      pane.control.request_lease(LeaseKind::Layout).await?;
    }
    if closing {
      self.notice("Pane closed · undo-close within 60 seconds".into());
    } else if undoing
      && self
        .view
        .as_ref()
        .is_some_and(|view| view.layout.detached().contains(&receipt.terminal_id))
    {
      self.notice("Restored detached · use dock-pane to place it".into());
    }
    Ok(())
  }
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;
  use crate::{input, prompt, test_daemon::TestDaemon};
  use ctmux_proto::TerminalSize;

  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn a_terminated_pane_does_not_block_undoing_an_earlier_close() -> Result<()> {
    let mut daemon = TestDaemon::start().await?;
    let session = daemon
      .create_echo_session("work", "original", TerminalSize::default())
      .await?;
    let mut app = App::new(daemon.socket.clone(), false, input::parse_prefix("Ctrl+b")?);
    app.start(Some(session)).await?;
    let last = app.focused.clone();
    app.split(ctmux_proto::SplitAxis::Horizontal).await?;
    let first = app.focused.clone();
    app.edit_pane(PaneCommand::Close).await?;
    app.edit_pane(PaneCommand::Close).await?;
    app
      .view_client("kill")
      .await?
      .terminate_terminal(super::super::TerminalId(last))
      .await?;
    let error = app.edit_pane(PaneCommand::Undo).await.unwrap_err();
    assert!(super::super::session_not_found(&error));
    app.edit_pane(PaneCommand::Undo).await?;
    assert_eq!(app.focused, first);
    assert!(!app.pane_undo.available());
    app.detach().await;
    drop(app);
    daemon.shutdown().await?;
    Ok(())
  }

  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn an_observer_releases_a_closed_pane_and_rejoins_it_on_undo() -> Result<()> {
    let mut daemon = TestDaemon::start().await?;
    let root = daemon
      .create_echo_session("work", "echo", TerminalSize::default())
      .await?;
    let mut owner = App::new(daemon.socket.clone(), false, input::parse_prefix("Ctrl+b")?);
    owner.start(Some(root.clone())).await?;
    owner.split(ctmux_proto::SplitAxis::Horizontal).await?;
    let id = owner.focused.clone();
    let mut observer = App::new(daemon.socket.clone(), true, input::parse_prefix("Ctrl+b")?);
    observer.start(Some(root)).await?;
    let old = observer.panes[&id].token.clone();
    owner.edit_pane(PaneCommand::Close).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
      while observer.panes.contains_key(&id) {
        observer.drain().await;
        observer.refresh().await?;
        tokio::time::sleep(Duration::from_millis(15)).await;
      }
      Ok::<(), crate::Error>(())
    })
    .await??;
    assert_eq!(observer.panes.len(), 1);
    assert!(observer.ended.is_none());
    owner.edit_pane(PaneCommand::Undo).await?;
    observer.refresh().await?;
    assert_ne!(observer.panes[&id].token, old);
    assert!(
      !observer.panes[&id]
        .control
        .state()
        .leases()
        .input
        .owned_by_client
    );
    observer.detach().await;
    owner.detach().await;
    drop((observer, owner));
    daemon.shutdown().await?;
    Ok(())
  }

  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn commands_restore_the_last_detached_and_closed_pane_then_move_it_to_an_anchor()
  -> Result<()> {
    let mut daemon = TestDaemon::start().await?;
    let session = daemon
      .create_echo_session("work", "original", TerminalSize::default())
      .await?;
    let mut app = App::new(daemon.socket.clone(), false, input::parse_prefix("Ctrl+b")?);
    app.start(Some(session.clone())).await?;
    let original = app.focused.clone();
    let initial_token = app.panes[&original].token.clone();
    app
      .execute_command(prompt::parse("float-pane 10 20 40 60")?)
      .await?;
    assert_eq!(app.panes[&original].token, initial_token);
    let view = app.view.as_ref().unwrap();
    assert_eq!(view.layout.floating()[0].bounds.top, 20);
    let rect = view.panes[0].clone();
    assert_eq!(
      crate::render::pane_at(
        view,
        &app.panes,
        &app.copies,
        &original,
        app.size,
        (rect.left, rect.top)
      ),
      Some(original.as_str())
    );
    app.execute_command(prompt::parse("detach-pane")?).await?;
    assert_eq!(app.focused, "");
    assert_eq!(app.panes.len(), 0);
    assert!(app.frame().text_rows()[0].contains("dock-pane"));
    assert!(app.pane_list()[1].contains(&original));
    app.execute_command(prompt::parse("dock-pane 1")?).await?;
    assert_eq!(app.focused, original);
    app.execute_command(prompt::parse("close-pane")?).await?;
    assert!(app.view.is_none());
    assert!(app.frame().text_rows()[0].contains("undo-close"));
    app.execute_command(prompt::parse("undo-close")?).await?;
    assert_eq!(app.focused, original);
    assert_eq!(app.selected_id, session);
    assert!(app.pane_request(PaneCommand::Undo).await.is_err());
    let dest = daemon
      .create_echo_session("logs", "other", TerminalSize::default())
      .await?;
    let restored_token = app.panes[&original].token.clone();
    app
      .execute_command(prompt::parse("move-pane -D logs:1")?)
      .await?;
    assert_eq!(app.selected_id, dest);
    assert_eq!(app.focused, original);
    assert_eq!(app.panes[&original].token, restored_token);
    let view = app.view.as_ref().unwrap();
    assert_eq!(view.panes[1].terminal_id, original);
    assert!(view.panes[1].top > 0);
    app.panes[&original]
      .control
      .input(b"same-process\n".to_vec())
      .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
      loop {
        app.drain().await;
        if app.panes[&original]
          .model
          .vt
          .text()
          .iter()
          .any(|line| line.contains("original:same-process"))
        {
          break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    })
    .await?;
    app.detach().await;
    drop(app);
    daemon.shutdown().await?;
    Ok(())
  }
}
