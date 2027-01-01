use std::path::PathBuf;

use uuid::Uuid;

use super::{Error, Request, State, certificates, input, json, keys::Change, policy::Role, store};

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
  /// Make an Ed25519 enrollment request. Print JSON or send it for review.
  Request {
    /// Destination machine ID or known name.
    machine: String,
    #[arg(long)]
    public_key: PathBuf,
    #[arg(long)]
    group: Option<String>,
    /// Send to a paired approver in signed mode, or a router in unsigned mode.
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
    /// Review a pending request from this machine name or ID.
    #[arg(long, conflicts_with = "file", value_name = "REQUESTER")]
    from: Option<String>,
    #[arg(long, value_name = "SHA256:...")]
    fingerprint: Option<String>,
    /// Issue a short-lived OpenSSH user certificate on stdout instead of installing a key.
    #[arg(long)]
    certificate: bool,
    /// Signed mesh only. Defaults to 24 hours, maximum 168.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=168))]
    hours: Option<u16>,
  },
  /// Trust a group's SSH certificate issuer for this Unix account.
  TrustIssuer {
    group: String,
    issuer: String,
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=168))]
    hours: Option<u16>,
  },
  /// Remove a group's SSH issuer from this Unix account.
  UntrustIssuer { group: String, issuer: String },
  /// Discard a pending request without contacting the destination.
  Reject {
    machine: String,
    requester_id: String,
  },
  /// Remove only the matching mesh-managed public key from this destination.
  Revoke {
    machine: String,
    #[arg(long)]
    group: Option<String>,
    requester_id: String,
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
  if let Some(group) = request.group() {
    println!("Group      {group}");
  }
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
  certificate: bool,
  hours: Option<u16>,
) -> Result<(), Error> {
  let peer = state.peer(machine)?;
  let id = peer.machine.machine_id;
  let index = from.map(|source| pending(state, id, source)).transpose()?;
  let request = match (index, file) {
    (Some(index), None) => state.pending[index].clone(),
    (None, Some(path)) => input(&path)?,
    _ => {
      return Err(Error::Invalid("Supply a request file or --from REQUESTER."));
    }
  };
  let session = state.session(request.group())?;
  if let Some(session) = session {
    request.authorize(session.trust)?;
    session.require(Role::Approve)?;
  } else if hours.is_some() || certificate {
    return Err(Error::Unmanaged);
  }
  let actual = if certificate && fingerprint.is_some() {
    request.validate(id)?
  } else {
    review(state, &request, id)?
  };
  let Some(fingerprint) = fingerprint else {
    println!(
      "Review only. Verify the fingerprint on the requesting device, then supply --fingerprint to approve."
    );
    return Ok(());
  };
  if fingerprint != actual {
    return Err(Error::Fingerprint);
  }
  if certificate {
    println!("{}", certificates::issue(state, &request, hours)?);
  } else {
    let expires = session.map(|_| certificates::deadline(hours));
    let change = Change::Grant {
      request,
      fingerprint,
      expires,
    };
    if peer
      .binding()?
      .select(session)
      .await?
      .change(id, change, session)
      .await?
    {
      println!("Installed the public key.");
    } else {
      println!("The exact public key is already installed.");
    }
  }
  if let Some(index) = index {
    discard(state, index)?;
  }
  Ok(())
}

async fn submit(
  state: &State,
  machine: &str,
  public_key: &std::path::Path,
  group: Option<&str>,
  via: Option<&str>,
) -> Result<(), Error> {
  let session = state.session(group)?;
  let id = state.machine_id(machine, session)?;
  let mut request = Request::create(state.local.clone(), id, public_key)?;
  if let Some(session) = session {
    request = request.signed(session.trust, session.view.name())?;
  }
  eprintln!(
    "Verify this fingerprint on the approving machine: {}",
    request.validate(id)?
  );
  if let Some(router) = via {
    let peer = state.selected_peer(router, session)?;
    if let Some(session) = session {
      session
        .view
        .require(peer.machine.machine_id, Role::Approve)?;
    }
    peer
      .binding()?
      .select(session)
      .await?
      .submit(peer.machine.machine_id, request, session)
      .await?;
    println!(
      "Request from {} queued on {} for review.",
      state.local.machine_id, peer.machine.name
    );
  } else {
    json(&request)?;
  }
  Ok(())
}

pub(super) async fn run(state: &State, command: Command) -> Result<(), Error> {
  match command {
    Command::Request {
      machine,
      public_key,
      group,
      via,
    } => {
      submit(
        state,
        &machine,
        &public_key,
        group.as_deref(),
        via.as_deref(),
      )
      .await?;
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
      certificate,
      hours,
    } => {
      approve(
        state,
        &machine,
        file,
        from
          .as_deref()
          .map(|name| state.machine_id(name, None))
          .transpose()?,
        fingerprint,
        certificate,
        hours,
      )
      .await?;
    }
    Command::TrustIssuer {
      group,
      issuer,
      hours,
    } => issuer_change(state, &group, &issuer, Some(certificates::deadline(hours)))?,
    Command::UntrustIssuer { group, issuer } => issuer_change(state, &group, &issuer, None)?,
    Command::Reject {
      machine,
      requester_id,
    } => {
      let id = state.peer(&machine)?.machine.machine_id;
      discard(
        state,
        pending(state, id, state.machine_id(&requester_id, None)?)?,
      )?;
    }
    Command::Revoke {
      machine,
      requester_id,
      fingerprint,
      group,
    } => {
      let session = state.session(group.as_deref())?;
      let peer = state.selected_peer(&machine, session)?;
      let id = peer.machine.machine_id;
      let change = Change::Revoke {
        requester_id: state.machine_id(&requester_id, session)?,
        fingerprint,
      };
      change.validate(id)?;
      if let Some(session) = session {
        session.require(Role::Approve)?;
        session.view.require(id, Role::Target)?;
      }
      if peer
        .binding()?
        .select(session)
        .await?
        .change(id, change, session)
        .await?
      {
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

#[cfg(unix)]
fn issuer_change(
  state: &State,
  group: &str,
  issuer: &str,
  expires: Option<i64>,
) -> Result<(), Error> {
  let id = state.trust()?.group(group)?.member_id(issuer)?;
  if super::keys::issuer(state, group, id, expires)? {
    println!("Updated the SSH certificate issuer for this account.");
  } else {
    println!("SSH certificate issuer settings unchanged.");
  }
  Ok(())
}

#[cfg(windows)]
fn issuer_change(_: &State, _: &str, _: &str, _: Option<i64>) -> Result<(), Error> {
  Err(Error::Invalid(
    "Mesh enrollment requires a Unix SSH destination.",
  ))
}
