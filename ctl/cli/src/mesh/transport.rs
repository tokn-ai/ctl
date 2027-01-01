//! A single request over an existing, user-configured SSH route. This
//! transport has no listener, relay daemon, remote shell input or automatic retry.

use std::io::{self, IsTerminal as _};
use std::process::{Command, Stdio};
use std::time::Duration;

use ctl_client::cli::connection;
use ctl_client::hosts::ConnectionTargetDto;
use ctl_core::protocol::ProtocolVersion;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::{ChildStdin, ChildStdout};
use uuid::Uuid;

use super::{
  Directory, Error, MANAGED, Request, State, VERSION,
  keys::Change,
  policy::{Session, Update},
  routes::Route,
  store,
};

mod bootstrap;
mod managed;
pub(crate) use bootstrap::Bootstrap;
pub(super) use bootstrap::serve as bootstrap;

#[derive(Debug, clap::Args)]
pub(crate) struct Selection {
  #[arg(long)]
  protocol: ProtocolVersion,
  #[arg(long)]
  expect: Uuid,
  #[arg(long)]
  account: Option<Uuid>,
  #[arg(long)]
  ticket: Option<Uuid>,
}

impl Selection {
  fn verify(&self) -> Result<State, Error> {
    if self.protocol != VERSION && self.protocol != super::MANAGED {
      return Err(Error::Protocol);
    }
    let state = store::load()?;
    if (self.protocol == VERSION) != state.trust.is_none() {
      return Err(Error::Protocol);
    }
    if state.local.machine_id != self.expect {
      return Err(Error::Identity);
    }
    if let Some(account) = self.account {
      store::verify_account(account)?;
    }
    Ok(state)
  }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
  protocol_version: ProtocolVersion,
  machine_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
  Directory { offer: Option<Directory> },
  Submit { request: Request },
  Key { change: Change },
  Pair,
  Pull,
  Push { update: Box<Update> },
  Shell,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
  Directory { directory: Directory },
  Queued,
  Key { changed: bool },
  Accepted,
  Scoped { update: Box<Update> },
  Ticket { ticket: Uuid },
}

async fn receive<T: DeserializeOwned>(input: &mut (impl AsyncRead + Unpin)) -> Result<T, Error> {
  ctl_ipc::read_frame(input)
    .await
    .map_err(|_| Error::Protocol)?
    .ok_or(Error::Closed)
}

async fn send<T: Serialize>(
  output: &mut (impl AsyncWrite + Unpin),
  value: &T,
) -> Result<(), Error> {
  ctl_ipc::write_frame(output, value)
    .await
    .map_err(|_| Error::Protocol)
}

pub(super) async fn serve(selection: Selection) -> Result<(), Error> {
  let mut stdout = tokio::io::stdout();
  let state = selection.verify()?;
  if selection.ticket.is_some() {
    return Err(Error::Protocol);
  }
  if state.trust.is_some() {
    return managed::serve(&selection, &state, &mut stdout).await;
  }
  send(
    &mut stdout,
    &Hello {
      protocol_version: VERSION,
      machine_id: state.local.machine_id,
    },
  )
  .await?;
  let operation = receive(&mut tokio::io::stdin()).await?;
  let state = selection.verify()?;
  let reply = match operation {
    Operation::Directory { offer } => {
      if let Some(directory) = offer {
        let mut next = state.clone();
        next.merge(directory, None)?;
        store::save(Some(&state), &next)?;
      }
      Reply::Directory {
        directory: state.directory(),
      }
    }
    Operation::Submit { request } => {
      let mut next = state.clone();
      next.enqueue(request)?;
      store::save(Some(&state), &next)?;
      Reply::Queued
    }
    Operation::Key { change } => Reply::Key {
      changed: change.apply(&state, None)?,
    },
    _ => return Err(Error::Protocol),
  };
  send(&mut stdout, &reply).await
}

pub(super) async fn enter(selection: Selection) -> Result<i32, Error> {
  let state = selection.verify()?;
  if state.trust.is_some() {
    managed::consume(&state, selection.ticket.ok_or(Error::Permission)?)?;
  } else if selection.ticket.is_some() {
    return Err(Error::Protocol);
  }
  Ok(crate::connection::plain_shell(&ConnectionTargetDto::Local, None).await?)
}

enum Remote {
  Peer {
    protocol: ProtocolVersion,
    expect: Uuid,
  },
  Enter {
    protocol: ProtocolVersion,
    expect: Uuid,
    ticket: Option<Uuid>,
  },
  Bootstrap,
}

impl Route {
  async fn ssh(&self, remote: Remote) -> Result<Command, Error> {
    let shell = matches!(remote, Remote::Enter { .. });
    let target = self.target.to_ssh_target()?;
    let mut ssh = if shell {
      Command::new("ssh")
    } else {
      let mut command = ctl_core::process::background_std_command("ssh");
      command
        .args(["-o", "BatchMode=yes"])
        .env("SSH_ASKPASS_REQUIRE", "never");
      command
    };
    for option in [
      "StrictHostKeyChecking=yes",
      "UpdateHostKeys=no",
      "ControlMaster=no",
      "ControlPath=none",
      "ClearAllForwardings=yes",
      "ForwardAgent=no",
      "ForwardX11=no",
      "PermitLocalCommand=no",
      "ConnectTimeout=10",
    ] {
      ssh.args(["-o", option]);
    }
    let destination = target
      .ssh_config_alias
      .as_deref()
      .or(target.hostname.as_deref())
      .unwrap_or(&target.destination);
    let terminal = shell && io::stdin().is_terminal();
    ssh
      .args(connection::prepared_target_arguments(&target).await?)
      .arg(if terminal { "-t" } else { "-T" })
      .arg("--")
      .arg(destination);
    // Only constants, canonical version numbers and UUIDs enter shell text.
    let binary = match self.target.remote_platform() {
      ctl_client::RemotePlatform::Unix => {
        r#"PATH="$HOME/.tokn/ctl/bin:$HOME/.tokn/ctl/current:$PATH"; export PATH; exec ctl"#
      }
      ctl_client::RemotePlatform::Windows => "ctl.exe",
    };
    let action = match remote {
      Remote::Peer { protocol, expect } => format!("peer --protocol {protocol} --expect {expect}"),
      Remote::Enter {
        protocol,
        expect,
        ticket,
      } => {
        let ticket = ticket.map_or_else(String::new, |id| format!(" --ticket {id}"));
        format!("enter --protocol {protocol} --expect {expect}{ticket}")
      }
      Remote::Bootstrap => format!("bootstrap --protocol {}", super::SETUP),
    };
    let account = self
      .account()?
      .map_or_else(String::new, |id| format!(" --account {id}"));
    ssh.arg(format!("{binary} mesh {action}{account}"));
    Ok(ssh)
  }

  pub async fn shell(&self, id: Uuid, session: Option<Session<'_>>) -> Result<i32, Error> {
    let (protocol, ticket) = if session.is_some() {
      let Reply::Ticket { ticket } = self.exchange(id, Operation::Shell, session).await? else {
        return Err(Error::Protocol);
      };
      (MANAGED, Some(ticket))
    } else {
      (VERSION, None)
    };
    Ok(connection::run_process(
      self
        .ssh(Remote::Enter {
          protocol,
          expect: id,
          ticket,
        })
        .await?,
    )?)
  }

  pub async fn pair(&self, id: Uuid, session: Session<'_>) -> Result<(), Error> {
    match self.exchange(id, Operation::Pair, Some(session)).await? {
      Reply::Accepted => Ok(()),
      _ => Err(Error::Protocol),
    }
  }

  pub async fn sync(
    &self,
    id: Uuid,
    session: Session<'_>,
    push: bool,
  ) -> Result<Option<Update>, Error> {
    let operation = if push {
      Operation::Push {
        update: Box::new(session.trust.export(session.view.name(), id)?),
      }
    } else {
      Operation::Pull
    };
    match self.exchange(id, operation, Some(session)).await? {
      Reply::Scoped { update } if !push && update.view.name() == session.view.name() => {
        Ok(Some(*update))
      }
      Reply::Accepted if push => Ok(None),
      _ => Err(Error::Protocol),
    }
  }

  pub async fn pull(&self, id: Uuid, offer: Option<Directory>) -> Result<Directory, Error> {
    match self
      .exchange(id, Operation::Directory { offer }, None)
      .await?
    {
      Reply::Directory { directory } if directory.source.machine_id == id => Ok(directory),
      _ => Err(Error::Protocol),
    }
  }

  pub async fn submit(
    &self,
    id: Uuid,
    request: Request,
    session: Option<Session<'_>>,
  ) -> Result<(), Error> {
    match self
      .exchange(id, Operation::Submit { request }, session)
      .await?
    {
      Reply::Queued => Ok(()),
      _ => Err(Error::Protocol),
    }
  }

  pub async fn change(
    &self,
    id: Uuid,
    change: Change,
    session: Option<Session<'_>>,
  ) -> Result<bool, Error> {
    change.validate(id)?;
    match self
      .exchange(id, Operation::Key { change }, session)
      .await?
    {
      Reply::Key { changed } => Ok(changed),
      _ => Err(Error::Protocol),
    }
  }

  async fn exchange(
    &self,
    id: Uuid,
    operation: Operation,
    session: Option<Session<'_>>,
  ) -> Result<Reply, Error> {
    let protocol = if session.is_some() { MANAGED } else { VERSION };
    self
      .transfer(
        Remote::Peer {
          protocol,
          expect: id,
        },
        async move |input, output| {
          if let Some(session) = session {
            managed::exchange(session, id, operation, input, output).await
          } else {
            let hello: Hello = receive(input).await?;
            if hello.protocol_version != VERSION {
              return Err(Error::Protocol);
            }
            if hello.machine_id != id {
              return Err(Error::Identity);
            }
            send(output, &operation).await?;
            receive(input).await
          }
        },
      )
      .await
  }

  async fn transfer<T>(
    &self,
    remote: Remote,
    exchange: impl AsyncFnOnce(&mut ChildStdout, &mut ChildStdin) -> Result<T, Error>,
  ) -> Result<T, Error> {
    let mut command = tokio::process::Command::from(self.ssh(remote).await?);
    command
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::inherit())
      .kill_on_drop(true);
    #[cfg(unix)]
    let mut child = command.process_group(0).spawn()?;
    #[cfg(windows)]
    let mut job = ctl_core::process::spawn_background_job(command)?;
    #[cfg(windows)]
    let child = job.inner_mut();
    #[cfg(unix)]
    let (input, output) = (child.stdout.take(), child.stdin.take());
    #[cfg(windows)]
    let (input, output) = (child.stdout().take(), child.stdin().take());

    let result = tokio::time::timeout(Duration::from_secs(45), async {
      let mut input = input.ok_or(Error::Closed)?;
      let mut output = output.ok_or(Error::Closed)?;
      let reply = exchange(&mut input, &mut output).await?;
      drop(output);
      if !child.wait().await?.success() {
        return Err(Error::Closed);
      }
      Ok(reply)
    })
    .await
    .unwrap_or(Err(Error::Timeout));
    if result.is_err() {
      #[cfg(unix)]
      if let Some(pid) = child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .and_then(rustix::process::Pid::from_raw)
      {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
      }
      let _ = child.start_kill();
      let _ = child.wait().await;
    }
    result
  }
}
