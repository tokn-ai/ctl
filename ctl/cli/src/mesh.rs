//! Experimental, opt-in machine directory. All routine ctl commands keep
//! using their normal saved hosts and credential stores.

mod admission;
mod certificates;
mod directory;
mod enrollment;
mod identity;
mod invite;
mod keys;
mod policy;
mod routes;
mod setup;
mod status;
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
const SETUP: ProtocolVersion = ProtocolVersion::new(1, 0, 3);
const INVITE: ProtocolVersion = ProtocolVersion::new(1, 0, 4);
pub(super) const CONTRACT: ProtocolContract =
  ProtocolContract::new("ctl_mesh", 4, INVITE, &[INVITE, SETUP, MANAGED, VERSION]);

#[derive(Debug, clap::Subcommand)]
pub(super) enum Command {
  /// Create a signed group and save a private recovery key for offline storage.
  ///
  /// Without a group this retains the original owner-only setup, which replaces
  /// unsigned pairings and pending requests. Installed SSH keys remain.
  Create(setup::Create),
  /// Enroll and pair a saved host using existing verified SSH access (owner only).
  Add(setup::Add),
  /// Invite one machine over a temporary direct connection (owner only).
  Invite(invite::Invite),
  /// Join a signed mesh using a one-time invitation, without SSH access.
  Join(invite::Join),
  /// Show visible machines, group roles, SSH routes and delivery status.
  Status(status::Options),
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
    /// Signed machine name or verified machine ID. Unsigned profiles require an ID.
    #[arg(long)]
    expect: String,
    #[arg(long)]
    group: Option<String>,
    /// Saved connection method name or ID. Defaults to the preferred method only.
    #[arg(long, value_name = "METHOD")]
    route: Vec<String>,
  },
  /// Pull from a paired machine or push updates to one or more paired members.
  Sync {
    /// Omit with --push to send pending revisions to paired members of the group.
    #[arg(required_unless_present = "push")]
    machine: Option<String>,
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
    recipient: Option<String>,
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
  Bootstrap(transport::Bootstrap),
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
    Command::Create(args) => setup::create(args)?,
    Command::Join(args) => invite::join(args).await?,
    Command::Bootstrap(args) => transport::bootstrap(args).await?,
    Command::Peer(selection) => transport::serve(selection).await?,
    Command::Enter(selection) => return transport::enter(selection).await,
    command => return run_enabled(command, store::load()?).await,
  }
  Ok(0)
}

async fn pair(
  state: &State,
  saved_host: &str,
  expect: &str,
  group: Option<&str>,
  route: &[String],
) -> Result<(), Error> {
  let binding = Binding::saved(saved_host, route)?;
  if let Some(session) = state.session(group)? {
    let expect = state
      .selected_peer(expect, Some(session))?
      .machine
      .machine_id;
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
    let expect = Uuid::parse_str(expect).map_err(|_| {
      Error::Invalid("Unsigned pairing requires the verified machine ID from ctl mesh init.")
    })?;
    pull(state, expect, binding, false).await?;
  }
  Ok(())
}

async fn sync(state: &State, machine: &str, push: bool, group: Option<&str>) -> Result<(), Error> {
  let session = state.session(group)?;
  let peer = state.selected_peer(machine, session)?;
  let id = peer.machine.machine_id;
  if let Some(session) = session {
    let route = peer.binding()?.select(Some(session)).await?;
    if let Some(update) = route.sync(id, session, push).await? {
      let next = state.update(update, None)?;
      store::save(Some(state), &next)?;
      list(&next);
    } else {
      confirm_delivery(state, session.view.name(), id)?;
      println!(
        "Delivered {} revision {} to {}.",
        session.view.name(),
        session.view.head.data.number,
        peer.machine.name
      );
    }
  } else {
    pull(state, id, peer.binding()?.clone(), push).await?;
  }
  Ok(())
}

fn confirm_delivery(state: &State, group: &str, id: Uuid) -> Result<State, Error> {
  let mut next = state.clone();
  next
    .trust
    .as_mut()
    .ok_or(Error::Unmanaged)?
    .confirmed
    .entry(group.to_owned())
    .or_default()
    .insert(id);
  store::save(Some(state), &next)?;
  Ok(next)
}

async fn push_pending(state: &State, group: Option<&str>) -> Result<(), Error> {
  let trust = state.trust()?;
  let view = trust.select(group)?;
  if !trust.owner() {
    view.require(trust.local(), policy::Role::Replicate)?;
  }
  let mut current = state.clone();
  let mut failed = false;
  let mut count = 0;
  for member in &view.members {
    let id = member.id();
    if id == trust.local() || trust.is_confirmed(view.name(), id) {
      continue;
    }
    let peer = state.peer(&id.to_string())?;
    let Some(binding) = &peer.binding else {
      if trust.owner() {
        eprintln!(
          "{} is unpaired. Use a fresh invitation or a signed export.",
          peer.machine.name
        );
      } else {
        eprintln!(
          "{} is unpaired. Deliver its signed export manually.",
          peer.machine.name
        );
      }
      continue;
    };
    // Do not continue sending a superseded policy if another command edited it.
    if store::load()? != current {
      return Err(Error::Conflict);
    }
    let session = current
      .session(Some(view.name()))?
      .ok_or(Error::Unmanaged)?;
    let result = async {
      let route = binding.select(Some(session)).await?;
      route.sync(id, session, true).await
    }
    .await;
    match result {
      Ok(None) => {
        current = confirm_delivery(&current, view.name(), id)?;
        println!(
          "Delivered {} revision {} to {}.",
          view.name(),
          view.head.data.number,
          peer.machine.name
        );
        count += 1;
      }
      Ok(Some(_)) => return Err(Error::Protocol),
      Err(error) => {
        eprintln!("{} remains unconfirmed. {error}", peer.machine.name);
        failed = true;
      }
    }
  }
  if failed {
    return Err(Error::Invalid(
      "Some deliveries failed. Retry ctl mesh sync --push.",
    ));
  }
  if count == 0 {
    println!("No paired machines need this revision.");
  }
  Ok(())
}

async fn route(state: &State, machine: &str, group: Option<&str>) -> Result<(), Error> {
  let session = state.session(group)?;
  let peer = state.selected_peer(machine, session)?;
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

fn forget(state: &State, machine: &str) -> Result<(), Error> {
  let mut next = state.clone();
  let id = state.peer(machine)?.machine.machine_id;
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
  store::save(Some(state), &next)
}

async fn run_enabled(command: Command, state: State) -> Result<i32, Error> {
  let mut next = state.clone();
  match command {
    Command::Init { .. }
    | Command::Create(_)
    | Command::Join(_)
    | Command::Bootstrap(_)
    | Command::Peer(_)
    | Command::Enter(_) => unreachable!(),
    Command::Add(args) => setup::add(&state, args).await?,
    Command::Invite(args) => invite::invite(&state, args).await?,
    Command::Status(args) => status::show(state, args).await?,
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
      pair(&state, &saved_host, &expect, group.as_deref(), &route).await?;
    }
    Command::Sync {
      machine,
      push,
      group,
    } => {
      if let Some(machine) = machine {
        sync(&state, &machine, push, group.as_deref()).await?;
      } else if push {
        push_pending(&state, group.as_deref()).await?;
      } else {
        return Err(Error::Invalid("Choose a mesh machine to sync."));
      }
    }
    Command::Export { group, recipient } => match (group, recipient) {
      (Some(group), Some(name)) => {
        let id = state.trust()?.group(&group)?.member_id(&name)?;
        let update = state.trust()?.export(&group, id)?;
        println!("{}", serde_json::to_string(&update)?);
      }
      (None, None) if state.trust.is_none() => json(&state.directory())?,
      _ => {
        return Err(Error::Invalid(
          "Specify --group GROUP --for RECIPIENT for a signed mesh.",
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
    Command::Forget { machine } => forget(&state, &machine)?,
    Command::Route { machine, group } => route(&state, &machine, group.as_deref()).await?,
    Command::Ssh { machine, group } => {
      let session = state.session(group.as_deref())?;
      let peer = state.selected_peer(&machine, session)?;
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
  #[error(
    "Mesh is disabled on this profile. Start a signed mesh with ctl mesh create GROUP or use ctl mesh init NAME to enable an existing or unsigned profile."
  )]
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
