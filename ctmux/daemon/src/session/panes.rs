//! Atomic layout edits. A view's grid, stack and unplaced members form a
//! disjoint partition. Only undoable closes leave that partition entirely.
use super::{
  LayoutExt, PaneMoveError, Session, SessionControlError, SessionManager, SessionManagerError,
  SessionRegistry, Terminal, TerminalOwner, View, lock,
  topology::{pane_size, running_movable_terminal, validate_layout},
  unix_time_ms,
};
use ctmux_proto::{
  FloatingPane, LeaseKind, PaneAction, PaneEdit, PaneGuard, PaneReceipt, PaneSide, PaneUndo,
  SplitAxis, TerminalSize, ViewLayout,
};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

const UNDO_PERIOD: Duration = Duration::from_mins(1);

#[derive(Default)]
pub(super) struct Layers {
  pub tiled: Option<ViewLayout>,
  pub floating: Vec<FloatingPane>,
  pub detached: Vec<String>,
}

impl Layers {
  pub(super) fn from_layout(layout: Option<ViewLayout>) -> Self {
    match layout {
      Some(ViewLayout::Layers {
        tiled,
        floating,
        detached,
      }) => Self {
        tiled: tiled.map(|grid| *grid),
        floating,
        detached,
      },
      tiled => Self {
        tiled,
        ..Self::default()
      },
    }
  }

  // Keep the original wire shape for a plain grid. None means no members.
  pub(super) fn layout(self) -> Option<ViewLayout> {
    if self.floating.is_empty() && self.detached.is_empty() {
      self.tiled
    } else {
      Some(ViewLayout::Layers {
        tiled: self.tiled.map(Box::new),
        floating: self.floating,
        detached: self.detached,
      })
    }
  }

  pub(super) fn append(&mut self, other: Self) {
    self.tiled = match (self.tiled.take(), other.tiled) {
      (Some(left), Some(right)) => Some(ViewLayout::Split {
        axis: SplitAxis::Horizontal,
        children: vec![left, right],
        weights: Vec::new(),
      }),
      (left, right) => left.or(right),
    };
    self.floating.extend(other.floating);
    self.detached.extend(other.detached);
  }

  fn place(mut self, id: &str, action: &PaneAction) -> Result<ViewLayout, SessionManagerError> {
    let terminal_id = id.to_owned();
    match action {
      PaneAction::Float { bounds } => {
        self.floating.push(FloatingPane {
          terminal_id,
          bounds: *bounds,
        });
      }
      PaneAction::Detach => self.detached.push(terminal_id),
      PaneAction::Dock => self.append(Self::from_layout(Some(ViewLayout::Terminal {
        terminal_id,
      }))),
      PaneAction::Move {
        anchor_id,
        side,
        percent,
      } => {
        if !(1..100).contains(percent) {
          return Err(invalid("split percentage must be between 1 and 99"));
        }
        let anchor = self
          .tiled
          .as_mut()
          .and_then(|grid| find_leaf(grid, anchor_id))
          .ok_or_else(|| invalid("move requires a different, tiled anchor"))?;
        let mut children = vec![anchor.clone(), ViewLayout::Terminal { terminal_id }];
        let mut weights = if *percent == 50 {
          Vec::new()
        } else {
          vec![100 - u32::from(*percent), u32::from(*percent)]
        };
        if matches!(side, PaneSide::Left | PaneSide::Above) {
          children.reverse();
          weights.reverse();
        }
        let axis = match side {
          PaneSide::Left | PaneSide::Right => SplitAxis::Horizontal,
          PaneSide::Above | PaneSide::Below => SplitAxis::Vertical,
        };
        *anchor = ViewLayout::Split {
          axis,
          children,
          weights,
        };
      }
      PaneAction::Close | PaneAction::Undo { .. } => unreachable!("not a placement"),
    }
    Ok(self.layout().expect("member placed"))
  }
}

fn invalid(message: &str) -> SessionManagerError {
  SessionManagerError::InvalidView(message.into())
}

fn find_leaf<'a>(layout: &'a mut ViewLayout, id: &str) -> Option<&'a mut ViewLayout> {
  match layout {
    ViewLayout::Terminal { terminal_id } if terminal_id == id => Some(layout),
    ViewLayout::Split { children, .. } => {
      children.iter_mut().find_map(|child| find_leaf(child, id))
    }
    _ => None,
  }
}

/// Removed from all public indexes. Keep one previous layout for lossless undo
/// when its surviving members are still arranged as they were at close time.
pub(super) struct HeldPane {
  pub terminal: Arc<Terminal>,
  layout: ViewLayout,
  canvas: TerminalSize,
  revision: u64,
  zoom: Option<String>,
  ticket: String,
  pub deadline: Instant,
}

impl SessionRegistry {
  fn editable_owner(&self, id: &str) -> Result<TerminalOwner, PaneMoveError> {
    let terminal = self
      .terminals
      .get(id)
      .ok_or_else(|| SessionManagerError::NotFound {
        selector: id.into(),
      })?;
    running_movable_terminal(self, id)?;
    let owner = lock(&terminal.owner).clone();
    if self.sessions[&owner.session_id].closing {
      return Err(invalid("session is terminating").into());
    }
    Ok(owner)
  }

  fn check_guard(
    &self,
    session: &Session,
    guard: Option<&PaneGuard>,
  ) -> Result<(), SessionControlError> {
    let view = &session.view;
    if let Some(guard) = guard
      && (view.id != guard.view_id || view.revision != guard.expected_revision)
    {
      return Err(SessionControlError::InvalidView(
        "view changed; reload before editing panes".into(),
      ));
    }
    let Some(owner) = view.leases.lease_owner(LeaseKind::Layout) else {
      return Ok(());
    };
    let token = guard
      .and_then(|guard| guard.attachment_token.as_ref())
      .ok_or(SessionControlError::LayoutLeaseRequired)?;
    if !view.layout.terminal_ids().iter().any(|id| {
      lock(&self.terminals[id].attachments)
        .get(token)
        .is_some_and(|record| record.attachment_id == owner && record.reconnect_deadline.is_none())
    }) {
      return Err(SessionControlError::LayoutLeaseRequired);
    }
    Ok(())
  }

  /// A later undo can recreate this same view ID. Carry the last revision
  /// and name forward even if an older ticket is redeemed first.
  pub(super) fn retire_session(&mut self, id: &str) -> Session {
    let root = self.sessions.remove(id).expect("validated root");
    for held in self.held.values_mut() {
      let mut owner = lock(&held.terminal.owner);
      if owner.view_id == root.view.id {
        held.revision = root.view.revision + 1;
        owner.name.clone_from(&root.name);
      }
    }
    root
  }

  fn commit_layout(&mut self, id: &str, layout: Option<ViewLayout>) {
    if let Some(layout) = layout {
      let view = &mut self.sessions.get_mut(id).expect("validated view").view;
      view.layout = layout;
      view.zoomed_terminal_id = None;
      view.revision += 1;
    } else {
      self.retire_session(id);
    }
  }

  fn release_moved_leases(&mut self, source: &str, terminal: &Terminal) {
    let view = &mut self.sessions.get_mut(source).expect("source session").view;
    for record in lock(&terminal.attachments).values() {
      view.leases.release_attachment(&record.attachment_id);
    }
  }

  fn place_pane(
    &mut self,
    edit: &PaneEdit,
    source: &TerminalOwner,
  ) -> Result<PaneReceipt, PaneMoveError> {
    let id = &edit.terminal_id;
    let destination = if let PaneAction::Move { anchor_id, .. } = &edit.action {
      let owner = self.editable_owner(anchor_id)?;
      if source.session_id != owner.session_id || edit.destination.is_some() {
        self.check_guard(&self.sessions[&owner.session_id], edit.destination.as_ref())?;
      }
      owner
    } else {
      source.clone()
    };
    let root = &self.sessions[&source.session_id];
    let current = &root.view.layout;
    let target = &self.sessions[&destination.session_id];
    let moving = source.session_id != destination.session_id;
    if (edit.action == PaneAction::Detach && current.detached().contains(id))
      || (edit.action == PaneAction::Dock
        && current
          .tiled()
          .is_some_and(|grid| grid.contains_terminal(id)))
    {
      return Ok(receipt(root, id));
    }
    let remaining = current.clone().remove_terminal(id);
    let base = if moving {
      Some(target.view.layout.clone())
    } else {
      remaining.clone()
    };
    let placed = Layers::from_layout(base).place(id, &edit.action)?;
    if !moving && placed == *current {
      return Ok(receipt(root, id));
    }

    let mut plan = Reflow::default();
    if moving && let Some(grid) = &remaining {
      plan.add(self, grid, &root.view.canvas_size, None)?;
    }
    plan.add(self, &placed, &target.view.canvas_size, None)?;
    plan.apply()?;

    if moving {
      let terminal = Arc::clone(&self.terminals[id]);
      self.release_moved_leases(&source.session_id, &terminal);
      self.commit_layout(&source.session_id, remaining);
      *lock(&terminal.owner) = destination.clone();
    }
    self.commit_layout(&destination.session_id, Some(placed));
    // Publish after both commits so no observer sees a staging session.
    self.publish_view(&destination.session_id);
    if moving {
      self.publish_view(&source.session_id);
    }
    Ok(receipt(&self.sessions[&destination.session_id], id))
  }
}

fn receipt(root: &Session, id: &str) -> PaneReceipt {
  PaneReceipt {
    terminal_id: id.into(),
    session_id: root.id.clone(),
    view_id: root.view.id.clone(),
    revision: root.view.revision,
    undo: None,
  }
}

/// Validate both layouts before the first ioctl. Do not publish a tentative
/// view revision, including when restoring a partially applied geometry.
#[derive(Default)]
struct Reflow(Vec<(Arc<Terminal>, TerminalSize, TerminalSize)>);

impl Reflow {
  fn add(
    &mut self,
    registry: &SessionRegistry,
    layout: &ViewLayout,
    canvas: &TerminalSize,
    zoom: Option<&str>,
  ) -> Result<(), SessionManagerError> {
    validate_layout(layout, 0)?;
    for pane in layout
      .pane_geometry(canvas)
      .map_err(SessionManagerError::InvalidView)?
    {
      if zoom.is_some_and(|id| id != pane.terminal_id) {
        continue;
      }
      let terminal = registry
        .terminals
        .get(&pane.terminal_id)
        .or_else(|| {
          registry
            .held
            .get(&pane.terminal_id)
            .map(|held| &held.terminal)
        })
        .ok_or_else(|| invalid("pane no longer exists"))?;
      let previous = terminal.info().terminal_size;
      let next = if zoom.is_some() {
        canvas.clone()
      } else {
        pane_size(canvas, &pane)
      };
      if previous != next {
        self.0.push((Arc::clone(terminal), previous, next));
      }
    }
    Ok(())
  }

  fn apply(self) -> Result<(), SessionControlError> {
    for (index, (terminal, _, next)) in self.0.iter().enumerate() {
      if let Err(error) = terminal.resize_pty(next.clone()) {
        for (changed, previous, _) in self.0[..index].iter().rev() {
          let _ = changed.resize_pty(previous.clone());
        }
        return Err(error);
      }
    }
    Ok(())
  }
}

impl SessionManager {
  /// A terminal ID remains a valid explicit termination target while it is
  /// pending undo. Do not expose that terminal to normal resolve or attach.
  pub(crate) fn resolve_for_kill(&self, id: &str) -> Result<Arc<Terminal>, SessionManagerError> {
    if let Some(held) = lock(&self.inner.registry).held.get_mut(id) {
      held.deadline = Instant::now();
      return Ok(Arc::clone(&held.terminal));
    }
    self.resolve(id)
  }

  /// Keep admission through the workspace commit. In particular, never
  /// leave a process waiting for a ticket we withheld on a save failure.
  pub(crate) fn edit_pane_and_save(
    &self,
    edit: PaneEdit,
    save: impl FnOnce() -> std::io::Result<()>,
  ) -> Result<PaneReceipt, PaneMoveError> {
    let receipt = self.edit_pane(&edit)?;
    if let Err(error) = save() {
      if let Some(undo) = receipt.undo {
        let rollback = PaneEdit {
          terminal_id: receipt.terminal_id,
          action: PaneAction::Undo {
            ticket: undo.ticket,
          },
          source: edit.source.map(|mut guard| {
            guard.expected_revision = receipt.revision;
            guard
          }),
          destination: None,
        };
        // The same one-shot ticket prevents rolling back a different close.
        // If the view has changed, the usual detached fallback still applies.
        self.edit_pane(&rollback)?;
      }
      return Err(
        SessionControlError::Io(std::io::Error::other(format!(
          "terminal workspace could not be saved: {error}"
        )))
        .into(),
      );
    }
    Ok(receipt)
  }

  pub(crate) fn edit_pane(&self, edit: &PaneEdit) -> Result<PaneReceipt, PaneMoveError> {
    self.edit_pane_with_timeout(edit, UNDO_PERIOD)
  }

  pub(super) fn edit_pane_with_timeout(
    &self,
    edit: &PaneEdit,
    timeout: Duration,
  ) -> Result<PaneReceipt, PaneMoveError> {
    let mut registry = lock(&self.inner.registry);
    let id = &edit.terminal_id;
    let result = if let PaneAction::Undo { ticket } = &edit.action {
      registry.restore_pane(id, ticket, edit.source.as_ref())?
    } else {
      let owner = registry.editable_owner(id)?;
      let root = &registry.sessions[&owner.session_id];
      registry.check_guard(root, edit.source.as_ref())?;
      if edit.action == PaneAction::Close {
        let deadline = Instant::now() + timeout;
        let (mut reply, revoked) = registry.hold_pane(id, &owner.session_id, deadline)?;
        let held = &registry.held[id];
        let terminal = Arc::clone(&held.terminal);
        reply.undo = Some(PaneUndo {
          ticket: held.ticket.clone(),
          expires_at_ms: unix_time_ms()
            .saturating_add(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX)),
        });
        self.arm_pane_expiry(id.clone(), held.ticket.clone(), deadline);
        if let Some(hub) = lock(&self.inner.events).upgrade() {
          hub.removed(id, ctmux_proto::TerminalRemoval::Closed, None);
        }
        registry.publish_view(&owner.session_id);
        drop(registry);
        // A slow writer can hold this lock. Never wait for it under the registry.
        // Detach the whole group in one turn so a loan cannot return to a
        // revoked lender and an outstanding request cannot survive undo.
        terminal.change_input(|input, _| {
          for attachment in revoked {
            input.detach(&attachment);
          }
        });
        reply
      } else {
        registry.place_pane(edit, &owner)?
      }
    };
    self.inner.changed.notify_one();
    self.inner.mark_workspace_dirty();
    Ok(result)
  }

  fn arm_pane_expiry(&self, id: String, ticket: String, deadline: Instant) {
    let manager = Arc::downgrade(&self.inner);
    tokio::spawn(async move {
      tokio::time::sleep_until(deadline).await;
      let Some(manager) = manager.upgrade() else {
        return;
      };
      let terminal = {
        let registry = lock(&manager.registry);
        let Some(held) = registry.held.get(&id) else {
          return;
        };
        // An earlier timer must never kill a restored or re-closed terminal.
        if held.ticket != ticket {
          return;
        }
        Arc::clone(&held.terminal)
      };
      let _ = terminal.kill();
      #[cfg(unix)]
      {
        // Even children that ignore SIGHUP may not live on invisibly.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = terminal.child.force_kill();
      }
    });
  }
}

impl SessionRegistry {
  fn hold_pane(
    &mut self,
    id: &str,
    source: &str,
    deadline: Instant,
  ) -> Result<(PaneReceipt, Vec<String>), PaneMoveError> {
    if self.held.len() >= 64 {
      return Err(invalid("too many pending pane closes").into());
    }
    let root = &self.sessions[source];
    let mut reply = receipt(root, id);
    reply.revision += 1;
    let held = HeldPane {
      terminal: Arc::clone(&self.terminals[id]),
      layout: root.view.layout.clone(),
      revision: reply.revision,
      canvas: root.view.canvas_size.clone(),
      zoom: root.view.zoomed_terminal_id.clone(),
      ticket: Uuid::new_v4().simple().to_string(),
      deadline,
    };
    let remaining = held.layout.clone().remove_terminal(id);
    if let Some(layout) = &remaining {
      let mut plan = Reflow::default();
      plan.add(self, layout, &held.canvas, None)?;
      plan.apply()?;
    }
    self.release_moved_leases(source, &held.terminal);
    let revoked = lock(&held.terminal.attachments)
      .drain()
      .map(|(_, record)| record.attachment_id)
      .collect();
    self.commit_layout(source, remaining);
    self.terminals.remove(id);
    self.held.insert(id.into(), held);
    Ok((reply, revoked))
  }

  fn restore_pane(
    &mut self,
    id: &str,
    ticket: &str,
    guard: Option<&PaneGuard>,
  ) -> Result<PaneReceipt, PaneMoveError> {
    let held = self
      .held
      .get(id)
      .filter(|held| {
        held.ticket == ticket && Instant::now() < held.deadline && held.terminal.is_running()
      })
      .ok_or(SessionManagerError::PaneUndoUnavailable)?;
    let mut owner = lock(&held.terminal.owner).clone();
    let session_id = owner.session_id.clone();
    let root = self.sessions.get(&session_id);
    if root.is_some_and(|root| root.closing) {
      return Err(invalid("session is terminating").into());
    }
    let canvas = root.map_or(&held.canvas, |root| &root.view.canvas_size);
    let current = root.map(|root| &root.view.layout);
    let mut zoom = root.and_then(|root| root.view.zoomed_terminal_id.clone());
    let can_reflow = root.is_none_or(|root| self.check_guard(root, guard).is_ok());
    // Never overwrite a subsequent edit. A detached fallback also works on
    // a smaller canvas or when another client now owns the layout.
    let layout = if can_reflow
      && held.layout.clone().remove_terminal(id).as_ref() == current
      && held.layout.pane_geometry(canvas).is_ok()
    {
      if root.is_none_or(|root| root.view.revision == held.revision) {
        zoom.clone_from(&held.zoom);
      }
      held.layout.clone()
    } else {
      let action = if !can_reflow
        || held.layout.detached().iter().any(|member| member == id)
        || root.is_some()
      {
        PaneAction::Detach
      } else if let Some(pane) = held
        .layout
        .floating()
        .iter()
        .find(|pane| pane.terminal_id == id)
      {
        PaneAction::Float {
          bounds: pane.bounds,
        }
      } else {
        PaneAction::Dock
      };
      Layers::from_layout(current.cloned()).place(id, &action)?
    };
    let mut plan = Reflow::default();
    plan.add(self, &layout, canvas, zoom.as_deref())?;
    plan.apply()?;
    let held = self.held.remove(id).expect("validated undo");
    if let Some(root) = self.sessions.get_mut(&session_id) {
      owner.name.clone_from(&root.name);
      root.view.layout = layout;
      root.view.zoomed_terminal_id = zoom;
      root.view.revision += 1;
    } else {
      if self.name_in_use(&owner.name) {
        owner.name = self.next_available_name();
      }
      self.sessions.insert(
        session_id.clone(),
        Session {
          closing: false,
          id: session_id.clone(),
          name: owner.name.clone(),
          view: View {
            id: owner.view_id.clone(),
            revision: held.revision + 1,
            layout,
            zoomed_terminal_id: zoom,
            canvas_size: held.canvas,
            leases: ctmux_core::AttachmentLeaseRegistry::default(),
          },
        },
      );
    }
    *lock(&held.terminal.owner) = owner;
    self.terminals.insert(id.into(), held.terminal);
    self.publish_view(&session_id);
    Ok(receipt(&self.sessions[&session_id], id))
  }
}
