//! Experimental, opt-in machine directory. All routine ctl commands keep
//! using their normal saved hosts and credential stores.

mod certificates;
mod directory;
mod enrollment;
mod identity;
mod keys;
mod policy;
mod routes;
mod store;
mod transport;

use std::io;
use std::path::{Path, PathBuf};

use ctl_core::component::ProtocolContract;
use ctl_core::protocol::ProtocolVersion;
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

use directory::{Binding, Directory, Machine, State};
use keys::Request;

const VERSION: ProtocolVersion = ProtocolVersion::new(1, 0, 1);
const MANAGED: ProtocolVersion = ProtocolVersion::new(1, 0, 2);
pub(super) const CONTRACT: ProtocolContract =
  ProtocolContract::new("ctl_mesh", 2, MANAGED, &[MANAGED, VERSION]);

#[derive(Debug, clap::Subcommand)]
pub(super) enum Command {
  /// Enable mesh for this profile and print its stable machine ID.
  Init { name: String },
  /// Disable mesh and discard pending requests. Keep the ID, routes and installed keys.
  Disable,
  /// Rename this machine without changing its ID.
  Rename { name: String },
  /// Show machines and their local route bindings.
  List {
    #[arg(long)]
    json: bool,
  },
  /// Verify a saved SSH host. Only legacy profiles also pull a directory.
  Pair {
    #[arg(value_name = "HOST")]
    saved_host: String,
    /// Machine ID from the other machine's ctl mesh init.
    #[arg(long)]
    expect: Uuid,
    #[arg(long)]
    group: Option<String>,
    /// Saved connection method name or ID. Defaults to the preferred method only.
    #[arg(long, value_name = "METHOD")]
    route: Vec<String>,
  },
  /// Pull a group view or a legacy directory from a paired machine over SSH.
  Sync {
    machine: String,
    #[arg(long)]
    group: Option<String>,
    /// Send a scoped update instead. For legacy peers, exchange both directories.
    #[arg(long)]
    push: bool,
  },
  /// Export a signed group view for one recipient or a legacy directory.
  Export {
    #[arg(long, requires = "recipient")]
    group: Option<String>,
    #[arg(long = "for", requires = "group")]
    recipient: Option<Uuid>,
  },
  /// Import a signed update, or a legacy directory. Pin the mesh fingerprint on first join.
  ///
  /// Joining a signed mesh replaces unsigned peers, pairings and pending requests.
  /// Saved hosts and installed SSH keys remain. Revoke old grants before switching.
  Import {
    file: PathBuf,
    #[arg(long, value_name = "SHA256:...")]
    trust: Option<String>,
  },
  /// Clear a local pairing and pending requests. Signed members and installed keys remain.
  Forget { machine: String },
  /// Show the selected local SSH route without logging in.
  Route {
    machine: String,
    #[arg(long)]
    group: Option<String>,
  },
  /// Open an SSH shell after verifying the destination machine.
  Ssh {
    machine: String,
    #[arg(long)]
    group: Option<String>,
  },
  #[command(flatten)]
  Enrollment(enrollment::Command),
  #[command(flatten)]
  Policy(policy::Command),
  #[command(hide = true)]
  Peer(transport::Selection),
  #[command(hide = true)]
  Enter(transport::Selection),
}

fn json(value: &impl Serialize) -> Result<(), Error> {
  serde_json::to_writer_pretty(io::stdout().lock(), value)?;
  println!();
  Ok(())
}

fn input<T: DeserializeOwned>(path: &Path) -> Result<T, Error> {
  let bytes = if path == Path::new("-") {
    store::read(io::stdin().lock(), 64 * 1024)?
  } else {
    store::read(std::fs::File::open(path)?, 64 * 1024)?
  };
  Ok(serde_json::from_slice(&bytes)?)
}

fn list(state: &State) {
  let row = |machine: &Machine, status: &str| {
    [
      machine.name.clone(),
      machine.machine_id.to_string(),
      status.to_owned(),
    ]
  };
  let local = std::iter::once(row(&state.local, "local"));
  let peers = state.peers.iter().map(|peer| {
    let status = if peer.binding.is_some() {
      "paired"
    } else {
      "unbound"
    };
    row(&peer.machine, status)
  });
  println!(
    "{}",
    crate::table::format(["MACHINE", "ID", "STATUS"], local.chain(peers))
  );
}

async fn pull(state: &State, expect: Uuid, binding: Binding, push: bool) -> Result<(), Error> {
  if expect == state.local.machine_id || expect.is_nil() {
    return Err(Error::Identity);
  }
  let directory = binding
    .select(None)
    .await?
    .pull(expect, push.then(|| state.directory()))
    .await?;
  let mut next = state.clone();
  next.merge(directory, Some((expect, binding)))?;
  store::save(Some(state), &next)?;
  list(&next);
  Ok(())
}

pub(super) async fn run(command: Command) -> Result<i32, Error> {
  match command {
    Command::Init { name } => println!("{}", store::init(name)?.local.machine_id),
    Command::Peer(selection) => transport::serve(selection).await?,
    Command::Enter(selection) => return transport::enter(selection).await,
    command => return run_enabled(command, store::load()?).await,
  }
  Ok(0)
}

async fn pair(
  state: &State,
  saved_host: &str,
  expect: Uuid,
  group: Option<&str>,
  route: &[String],
) -> Result<(), Error> {
  let binding = Binding::saved(saved_host, route)?;
  if let Some(session) = state.session(group)? {
    session.peer(expect)?;
    let mut next = state.clone();
    let peer = next
      .peers
      .iter_mut()
      .find(|p| p.machine.machine_id == expect)
      .ok_or(Error::Identity)?;
    binding
      .select(Some(session))
      .await?
      .pair(expect, session)
      .await?;
    peer.binding = Some(binding);
    store::save(Some(state), &next)?;
    list(&next);
  } else {
    pull(state, expect, binding, false).await?;
  }
  Ok(())
}

async fn sync(state: &State, machine: &str, push: bool, group: Option<&str>) -> Result<(), Error> {
  let peer = state.peer(machine)?;
  let id = peer.machine.machine_id;
  if let Some(session) = state.session(group)? {
    session.peer(id)?;
    let route = peer.binding()?.select(Some(session)).await?;
    if let Some(update) = route.sync(id, session, push).await? {
      let next = state.update(update, None)?;
      store::save(Some(state), &next)?;
      list(&next);
    } else {
      let mut next = state.clone();
      next
        .trust
        .as_mut()
        .ok_or(Error::Unmanaged)?
        .confirmed
        .entry(session.view.name().to_owned())
        .or_default()
        .insert(id);
      store::save(Some(state), &next)?;
      println!(
        "Delivered {} revision {} to {id}.",
        session.view.name(),
        session.view.head.data.number
      );
    }
  } else {
    pull(state, id, peer.binding()?.clone(), push).await?;
  }
  Ok(())
}

async fn route(state: &State, machine: &str, group: Option<&str>) -> Result<(), Error> {
  let peer = state.peer(machine)?;
  let session = state.session(group)?;
  if let Some(session) = session {
    session.peer(peer.machine.machine_id)?;
  }
  let route = peer.binding()?.select(session).await?;
  println!(
    "{}",
    crate::table::format(
      ["HOST", "METHOD", "METHOD ID"],
      [[route.host_name, route.method_name, route.method_id]]
    )
  );
  Ok(())
}

async fn run_enabled(command: Command, state: State) -> Result<i32, Error> {
  let mut next = state.clone();
  match command {
    Command::Init { .. } | Command::Peer(_) | Command::Enter(_) => unreachable!(),
    Command::Disable => {
      next.enabled = false;
      next.pending.clear();
      if let Some(trust) = &mut next.trust {
        trust.tickets.clear();
      }
      store::save(Some(&state), &next)?;
    }
    Command::Rename { name } => {
      next.local.name = name;
      store::save(Some(&state), &next)?;
    }
    Command::List { json: true } => {
      json(&serde_json::json!({"local":state.local, "peers":state.peers}))?;
    }
    Command::List { json: false } => list(&state),
    Command::Pair {
      saved_host,
      expect,
      group,
      route,
    } => {
      pair(&state, &saved_host, expect, group.as_deref(), &route).await?;
    }
    Command::Sync {
      machine,
      push,
      group,
    } => {
      sync(&state, &machine, push, group.as_deref()).await?;
    }
    Command::Export { group, recipient } => match (group, recipient) {
      (Some(group), Some(id)) => {
        let update = state.trust()?.export(&group, id)?;
        println!("{}", serde_json::to_string(&update)?);
      }
      (None, None) if state.trust.is_none() => json(&state.directory())?,
      _ => {
        return Err(Error::Invalid(
          "Specify --group GROUP --for RECIPIENT_ID for a signed mesh.",
        ));
      }
    },
    Command::Import { file, trust } => {
      if state.trust.is_some() || trust.is_some() {
        next = state.update(input(&file)?, trust.as_deref())?;
      } else {
        next.merge(input(&file)?, None)?;
      }
      store::save(Some(&state), &next)?;
      list(&next);
    }
    Command::Forget { machine } => {
      let id = state.peer(&machine)?.machine.machine_id;
      if state.trust.is_some() {
        for peer in &mut next.peers {
          if peer.machine.machine_id == id {
            peer.binding = None;
          }
        }
      } else {
        next.peers.retain(|peer| peer.machine.machine_id != id);
      }
      next
        .pending
        .retain(|request| request.target_id != id && request.requester.machine_id != id);
      store::save(Some(&state), &next)?;
    }
    Command::Route { machine, group } => route(&state, &machine, group.as_deref()).await?,
    Command::Ssh { machine, group } => {
      let peer = state.peer(&machine)?;
      let session = state.session(group.as_deref())?;
      if let Some(session) = session {
        session.require(policy::Role::Control)?;
        session
          .view
          .require(peer.machine.machine_id, policy::Role::Target)?;
      }
      return peer
        .binding()?
        .select(session)
        .await?
        .shell(peer.machine.machine_id, session)
        .await;
    }
    Command::Enrollment(command) => enrollment::run(&state, command).await?,
    Command::Policy(command) => policy::run(&state, command)?,
  }
  Ok(0)
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
  #[error("Mesh is disabled on this profile. Run ctl mesh init NAME to opt in.")]
  Disabled,
  #[error("The local mesh files changed or are busy. Retry the operation.")]
  Conflict,
  #[error("The expected mesh machine or saved account identity did not match.")]
  Identity,
  #[error("Invalid mesh signature or untrusted device identity.")]
  Signature,
  #[error(
    "Mesh policy does not permit this operation. Check the group, roles and current membership."
  )]
  Permission,
  #[error("Stale or conflicting mesh policy. Sync the latest owner-signed revision.")]
  Revision,
  #[error("This operation requires a signed mesh. Run ctl mesh create or import an invitation.")]
  Unmanaged,
  #[error("SSH certificate generation failed.")]
  Certificate,
  #[error("The saved host or method no longer exists. Check the local routes and pair again.")]
  StaleRoute,
  #[error("No permitted route is available. Skipped {0}.")]
  Offline(String),
  #[error(
    "Invalid or incompatible mesh exchange. Both profiles must use the same mesh mode and protocol."
  )]
  Protocol,
  #[error(
    "SSH closed the mesh exchange. Check SSH access, ctl installation and mesh setup on the destination."
  )]
  Closed,
  #[error("The SSH mesh operation timed out. Verify the destination before retrying.")]
  Timeout,
  #[error("Use one plain OpenSSH Ed25519 public key from a .pub file.")]
  PublicKey,
  #[error("The SSH public key fingerprint is invalid or does not match the request.")]
  Fingerprint,
  #[error("{0}")]
  Invalid(&'static str),
  #[error("Mesh I/O failed: {0}")]
  Io(#[from] io::Error),
  #[error("Invalid mesh JSON.")]
  Json(#[from] serde_json::Error),
  #[error(transparent)]
  Host(#[from] ctl_client::hosts::HostError),
  #[error(transparent)]
  Saved(#[from] crate::host::Error),
  #[error(transparent)]
  Connection(#[from] crate::connection::Error),
}
