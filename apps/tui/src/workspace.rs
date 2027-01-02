//! Multi-host navigation is a client concern. Only the focused session creates
//! attachments. The overview holds a read-only event subscription per open host.
mod feed;
mod model;
mod overview;
mod view;

use self::{
  feed::{Host, Inspections, State, next_update},
  overview::{Action, Overview, Target},
};
use crate::{
  Result, Settings, TerminalInteraction, Transport,
  app::{App, SessionEdit, SessionTarget},
  deadline::ConnectionMode,
  input::parse_prefix,
  render::Renderer,
  run_terminal, shutdown_signal,
  terminal::Terminal,
};
pub(crate) use model::pane_details;
use std::{
  future::{Future, pending},
  path::PathBuf,
  pin::Pin,
  time::Duration,
};
use tokio::time::{Instant, sleep_until};
pub(crate) use view::{directory, focus_line};

type Endpoint<'a> = Box<dyn Transport + Send + 'a>;
type Resolve<'a> = Pin<Box<dyn Future<Output = Result<Endpoint<'a>>> + Send + 'a>>;
type EditResult = (usize, SessionTarget, SessionEdit, Result<()>);
type PendingEdit<'a> = Pin<Box<dyn Future<Output = EditResult> + 'a>>;

/// A display name and a lazy route to a host. Resolve saved routes only on
/// explicit selection, before starting the raw terminal input reader.
pub struct WorkspaceHost<'a> {
  name: String,
  resolve: Box<dyn Fn() -> Resolve<'a> + Send + Sync + 'a>,
}

impl<'a> WorkspaceHost<'a> {
  pub fn new<T, F, Fut>(name: String, resolve: F) -> Self
  where
    T: Transport + Send + 'a,
    F: Fn() -> Fut + Send + Sync + 'a,
    Fut: Future<Output = Result<T>> + Send + 'a,
  {
    Self {
      name,
      resolve: Box::new(move || {
        let future = resolve();
        Box::pin(async move { Ok(Box::new(future.await?) as Endpoint<'a>) })
      }),
    }
  }
}

/// Browse and open sessions across endpoints. The first endpoint is opened on
/// launch. Every other endpoint waits for the user to request a connection.
///
/// # Errors
/// Returns terminal or configuration errors. Connection errors stay on the
/// affected host row so the rest of the workspace remains usable.
pub async fn run_workspace(sources: Vec<WorkspaceHost<'_>>, prefix: &str) -> Result<()> {
  crate::ensure_terminal()?;
  if sources.is_empty() {
    return Err("the workspace requires a host".into());
  }
  let mut workspace = Workspace {
    hosts: sources
      .iter()
      .map(|source| Host {
        name: source.name.clone(),
        ..Host::default()
      })
      .collect(),
    transports: sources.iter().map(|_| None).collect(),
    sources,
    settings: Settings::load()?,
    overview: Overview::new(parse_prefix(prefix)?),
    next: 0,
  };
  Box::pin(workspace.run()).await
}

struct Workspace<'a> {
  sources: Vec<WorkspaceHost<'a>>,
  transports: Vec<Option<Endpoint<'a>>>,
  hosts: Vec<Host>,
  overview: Overview,
  next: usize,
  settings: Settings,
}

impl Workspace<'_> {
  async fn run(&mut self) -> Result<()> {
    let mut action = Action::Connect(0);
    loop {
      let index = match &action {
        Action::Connect(i) | Action::New(i, _) | Action::Open(i, _) | Action::Split(i, ..) => *i,
        Action::Edit(..) => unreachable!("edits stay in the overview"),
        Action::Quit => return Ok(()),
      };
      if matches!(action, Action::Connect(_)) || !self.hosts[index].ready() {
        tokio::select! {
          () = self.connect(index) => {}
          result = shutdown_signal() => return result,
        }
      }
      if !matches!(action, Action::Connect(_)) && self.hosts[index].ready() {
        match Box::pin(self.focus(index, action)).await {
          Ok(true) => return Ok(()),
          Ok(false) => {}
          Err(error) => {
            self.overview.notice = Some(format!(" {} · {error}", self.hosts[index].name));
          }
        }
      }
      action = tokio::select! {
        result = self.browse() => result?,
        result = shutdown_signal() => return result,
      };
    }
  }

  async fn connect(&mut self, index: usize) {
    let result = async {
      let transport = (self.sources[index].resolve)().await?;
      #[cfg(unix)]
      let _mode = if transport.is_local() {
        None
      } else {
        Some(crate::terminal::PromptMode::capture()?)
      };
      self.hosts[index]
        .observe(&*transport, ConnectionMode::Startup)
        .await?;
      self.transports[index] = Some(transport);
      Ok(())
    }
    .await;
    self.overview.select_host(index);
    match result {
      Ok(()) => {
        let rows = self.overview.rows(&self.hosts);
        if let Some(row) = rows
          .iter()
          .find(|row| row.target.host == index && row.target.session.is_some())
        {
          self.overview.selected = Some(row.target.clone());
        }
      }
      Err(error) => {
        self.transports[index] = None;
        self.hosts[index].failed(&error);
      }
    }
  }

  async fn browse(&mut self) -> Result<Action> {
    let _guards: Vec<_> = self
      .transports
      .iter()
      .zip(&self.hosts)
      .filter(|(_, host)| host.ready())
      .filter_map(|(transport, _)| transport.as_ref())
      .map(|transport| TerminalInteraction::new(Some(&**transport)))
      .collect();
    let mut terminal = Terminal::enter()?;
    let mut events = terminal.events();
    let mut renderer = Renderer::default();
    let mut inspections = Inspections::default();
    self.overview.size = crossterm::terminal::size().unwrap_or((80, 24));
    let mut rows = Vec::new();
    let mut dirty = true;
    let mut draw_at = Instant::now();
    let mut check_at = draw_at;
    let mut edit: PendingEdit<'_> = Box::pin(pending());
    let action = loop {
      tokio::select! {
        event = events.recv() => {
          let Some(event) = event else { break Action::Quit };
          match self.overview.event(&mut self.hosts, event?) {
            Some(Action::Edit(index, target, change)) => {
              let transport = self.transports[index].as_deref().expect("connected host");
              let mut app = App::new(PathBuf::new(), false, self.overview.prefix.clone());
              app.transport = Some(transport);
              // Keep the terminal reader, subscriptions and resize handling
              // alive. The dialog consumes input until this one request ends.
              edit = Box::pin(async move {
                let result = app.edit_workspace_session(&target, &change).await;
                (index, target, change, result)
              });
            }
            Some(action) => break action,
            None => {}
          }
          dirty = true;
        }
        result = &mut edit => {
          edit = Box::pin(pending());
          self.overview.finish_edit(&mut self.hosts, result);
          dirty = true;
        }
        () = next_update(&mut self.hosts, &mut self.next) => dirty = true,
        (host, id, details) = inspections.next() => {
          if let Some(session) = self.hosts[host].inventory.sessions.get_mut(&id) {
            session.checked = Some(Instant::now());
            if let Some(details) = details {
              session.details = details;
            }
          }
          dirty = true;
        }
        () = sleep_until(if dirty { draw_at } else { check_at }) => {
          // Coalesce status bursts. An idle overview wakes only to check
          // whether visible local directories need refreshing.
          if dirty {
            rows = self.overview.rows(&self.hosts);
            self.overview.sync(&rows);
            renderer.draw(self.overview.frame(&self.hosts, &rows))?;
            dirty = false;
            draw_at = Instant::now() + Duration::from_millis(33);
          }
          for row in rows.iter().skip(self.overview.offset).take(self.overview.page_size()) {
            let Target { host, session: Some(id) } = &row.target else { continue };
            if let Some(transport) = &self.transports[*host] {
              let checked = self.hosts[*host].inventory.sessions[id].checked;
              inspections.schedule(*host, id, &**transport, checked);
            }
          }
          check_at = Instant::now() + Duration::from_secs(1);
        }
      }
    };
    // Cancel quiet work and prove the reader exited before any interactive
    // SSH/VPN preparation can take over the terminal.
    drop(inspections);
    terminal.suspend()?;
    Ok(action)
  }

  async fn focus(&mut self, index: usize, action: Action) -> Result<bool> {
    let transport = self.transports[index]
      .as_deref()
      .ok_or("host is disconnected")?;
    let mut app = App::new(PathBuf::new(), false, self.overview.prefix.clone());
    app.transport = Some(transport);
    app.workspace_host = Some(self.hosts[index].name.clone());
    app.selection_settings = self.settings.selection;
    let preferred = match &action {
      Action::Open(_, id) | Action::Split(_, id, _) => self.hosts[index]
        .inventory
        .sessions
        .get(id)
        .and_then(model::Session::preferred_pane)
        .map(str::to_owned),
      _ => None,
    };
    let result = {
      let session = async {
        match &action {
          Action::Open(_, id) | Action::Split(_, id, _) => {
            app.open_workspace_session(id, preferred.as_deref()).await?;
            if let Action::Split(_, _, axis) = action {
              app.split(axis).await?;
            }
          }
          Action::New(_, name) => app.create_named(name.clone()).await?,
          _ => unreachable!("focus requires a session"),
        }
        run_terminal(&mut app).await
      };
      tokio::pin!(session);
      let signal = shutdown_signal();
      tokio::pin!(signal);
      loop {
        tokio::select! {
          result = &mut session => break result.map(|()| false),
          result = &mut signal => break result.map(|()| true),
          () = next_update(&mut self.hosts, &mut self.next) => {}
        }
      }
    };
    app.detach().await;
    if !matches!(result, Ok(false)) {
      return result;
    }
    if let Some((id, pane)) = app.workspace_session() {
      if let Some(session) = self.hosts[index].inventory.sessions.get_mut(id) {
        session.last_focus = Some(pane.into());
        session.checked = None;
      }
      self.overview.collapsed.remove(&index);
      self.overview.selected = Some(Target {
        host: index,
        session: Some(id.into()),
      });
    }
    let host = &mut self.hosts[index];
    if matches!(host.state, State::Snapshot) {
      // Returning to the overview is never an authentication request.
      let _quiet = TerminalInteraction::new(Some(transport));
      tokio::select! {
        refreshed = host.observe(transport, ConnectionMode::Runtime) => {
          if let Err(error) = refreshed {
            host.failed(&error);
          }
        }
        signal = shutdown_signal() => return signal.map(|()| true),
      }
    }
    result
  }
}

#[cfg(test)]
mod tests;
