use std::path::PathBuf;

use uuid::Uuid;

use super::{Error, Request, State, input, json, keys::Change, store};

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
  /// Make an Ed25519 enrollment request. Print JSON or send it to a paired router.
  Request {
    /// Destination machine ID or known name.
    machine: String,
    #[arg(long)]
    public_key: PathBuf,
    /// Leave the request for review on this router.
    #[arg(long)]
    via: Option<String>,
  },
  /// List requests awaiting review on this machine.
  Requests,
  /// Review a request on an authorized machine. Supply a verified fingerprint to install.
  Approve {
    machine: String,
    /// Request file or - for stdin.
    #[arg(required_unless_present = "from")]
    file: Option<PathBuf>,
    /// Review a pending request from this machine ID.
    #[arg(long, conflicts_with = "file", value_name = "REQUESTER_ID")]
    from: Option<Uuid>,
    #[arg(long, value_name = "SHA256:...")]
    fingerprint: Option<String>,
  },
  /// Discard a pending request without contacting the destination.
  Reject { machine: String, requester_id: Uuid },
  /// Remove only the matching mesh-managed public key from this destination.
  Revoke {
    machine: String,
    requester_id: Uuid,
    #[arg(long, value_name = "SHA256:...")]
    fingerprint: String,
  },
}

fn pending(state: &State, target: Uuid, from: Uuid) -> Result<usize, Error> {
  state
    .pending_index(target, from)
    .ok_or(Error::Invalid("No matching pending request."))
}

fn discard(state: &State, index: usize) -> Result<(), Error> {
  let mut next = state.clone();
  next.pending.remove(index);
  store::save(Some(state), &next)
}

fn review(state: &State, request: &Request, id: Uuid) -> Result<String, Error> {
  let actual = request.validate(id)?;
  let peer = state.peer(&id.to_string())?;
  println!(
    "Requester  {}  {}",
    request.requester.machine_id, request.requester.name
  );
  println!("Target     {id}  {}", peer.machine.name);
  println!("Key        {actual}");
  Ok(actual)
}

async fn approve(
  state: &State,
  machine: &str,
  file: Option<PathBuf>,
  from: Option<Uuid>,
  fingerprint: Option<String>,
) -> Result<(), Error> {
  let peer = state.peer(machine)?;
  let id = peer.machine.machine_id;
  let index = from.map(|source| pending(state, id, source)).transpose()?;
  let request = match (index, file) {
    (Some(index), None) => state.pending[index].clone(),
    (None, Some(path)) => input(&path)?,
    _ => {
      return Err(Error::Invalid(
        "Supply a request file or --from REQUESTER_ID.",
      ));
    }
  };
  let actual = review(state, &request, id)?;
  let Some(fingerprint) = fingerprint else {
    println!(
      "Review only. Verify the fingerprint on the requesting device, then supply --fingerprint to approve."
    );
    return Ok(());
  };
  if fingerprint != actual {
    return Err(Error::Fingerprint);
  }
  let change = Change::Grant {
    request,
    fingerprint,
  };
  if peer.binding()?.select().await?.change(id, change).await? {
    println!("Installed the public key.");
  } else {
    println!("The exact public key is already installed.");
  }
  if let Some(index) = index {
    discard(state, index)?;
  }
  Ok(())
}

pub(super) async fn run(state: &State, command: Command) -> Result<(), Error> {
  match command {
    Command::Request {
      machine,
      public_key,
      via,
    } => {
      let id = match Uuid::parse_str(&machine) {
        Ok(id) => id,
        Err(_) => state.peer(&machine)?.machine.machine_id,
      };
      let request = Request::create(state.local.clone(), id, &public_key)?;
      eprintln!(
        "Verify this fingerprint on the approving machine: {}",
        request.validate(id)?
      );
      if let Some(router) = via {
        let peer = state.peer(&router)?;
        peer
          .binding()?
          .select()
          .await?
          .submit(peer.machine.machine_id, request)
          .await?;
        println!(
          "Request from {} queued on {} for review.",
          state.local.machine_id, peer.machine.name
        );
      } else {
        json(&request)?;
      }
    }
    Command::Requests => {
      for request in &state.pending {
        review(state, request, request.target_id)?;
      }
      if state.pending.is_empty() {
        println!("No pending requests.");
      }
    }
    Command::Approve {
      machine,
      file,
      from,
      fingerprint,
    } => {
      approve(state, &machine, file, from, fingerprint).await?;
    }
    Command::Reject {
      machine,
      requester_id,
    } => {
      let id = state.peer(&machine)?.machine.machine_id;
      discard(state, pending(state, id, requester_id)?)?;
    }
    Command::Revoke {
      machine,
      requester_id,
      fingerprint,
    } => {
      let peer = state.peer(&machine)?;
      let id = peer.machine.machine_id;
      let change = Change::Revoke {
        requester_id,
        fingerprint,
      };
      change.validate(id)?;
      if peer.binding()?.select().await?.change(id, change).await? {
        println!("Removed the mesh public key.");
      } else {
        return Err(Error::Invalid(
          "No exact mesh public key matched. No keys were removed.",
        ));
      }
    }
  }
  Ok(())
}
