//! Experimental, opt-in machine directory. All routine ctl commands keep
//! using their normal saved hosts and credential stores.

mod directory;
mod enrollment;
mod keys;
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
pub(super) const CONTRACT: ProtocolContract =
  ProtocolContract::new("ctl_mesh", 1, VERSION, &[VERSION]);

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
  /// Verify a saved SSH host and pull its directory. Repeat --route in priority order.
  Pair {
    #[arg(value_name = "HOST")]
    saved_host: String,
    /// Machine ID from the other machine's ctl mesh init.
    #[arg(long)]
    expect: Uuid,
    /// Saved connection method name or ID. Defaults to the preferred method only.
    #[arg(long, value_name = "METHOD")]
    route: Vec<String>,
  },
  /// Pull IDs and names from a paired machine over SSH.
  Sync {
    machine: String,
    /// Also offer this machine's directory to the peer as unbound names.
    #[arg(long)]
    push: bool,
  },
  /// Export only machine IDs and names as JSON.
  Export,
  /// Learn unbound machines from a directory file or - for stdin.
  Import { file: PathBuf },
  /// Forget a peer and its routes on this machine. Installed keys remain.
  Forget { machine: String },
  /// Show the selected local SSH route without logging in.
  Route { machine: String },
  /// Open an SSH shell after verifying the destination machine.
  Ssh { machine: String },
  #[command(flatten)]
  Enrollment(enrollment::Command),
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
    .select()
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

async fn run_enabled(command: Command, state: State) -> Result<i32, Error> {
  let mut next = state.clone();
  match command {
    Command::Init { .. } | Command::Peer(_) | Command::Enter(_) => unreachable!(),
    Command::Disable => {
      next.enabled = false;
      next.pending.clear();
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
      route,
    } => {
      pull(&state, expect, Binding::saved(&saved_host, &route)?, false).await?;
    }
    Command::Sync { machine, push } => {
      let peer = state.peer(&machine)?;
      pull(
        &state,
        peer.machine.machine_id,
        peer.binding()?.clone(),
        push,
      )
      .await?;
    }
    Command::Export => json(&state.directory())?,
    Command::Import { file } => {
      next.merge(input(&file)?, None)?;
      store::save(Some(&state), &next)?;
      list(&next);
    }
    Command::Forget { machine } => {
      let id = state.peer(&machine)?.machine.machine_id;
      next.peers.retain(|peer| peer.machine.machine_id != id);
      next
        .pending
        .retain(|request| request.target_id != id && request.requester.machine_id != id);
      store::save(Some(&state), &next)?;
    }
    Command::Route { machine } => {
      let peer = state.peer(&machine)?;
      let binding = peer.binding()?;
      let route = binding.select().await?;
      println!(
        "{}",
        crate::table::format(
          ["HOST", "METHOD", "METHOD ID"],
          [[route.host_name, route.method_name, route.method_id]]
        )
      );
    }
    Command::Ssh { machine } => {
      let peer = state.peer(&machine)?;
      return peer
        .binding()?
        .select()
        .await?
        .shell(peer.machine.machine_id)
        .await;
    }
    Command::Enrollment(command) => enrollment::run(&state, command).await?,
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
  #[error("The saved host or method no longer exists. Check the local routes and pair again.")]
  StaleRoute,
  #[error("No permitted route is available. Skipped {0}.")]
  Offline(String),
  #[error("Invalid or incompatible mesh exchange. Both machines must support ctl_mesh {VERSION}.")]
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
