//! A challenge binds the operation to this SSH invocation. A second nonce
//! binds the response to the caller, including when relaying an owner update.
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use uuid::Uuid;

use super::{Error, Operation, Reply, Selection, Session, State, receive, send, store};
use crate::mesh::{
  identity::Signed,
  policy::{Member, Role, Trust},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
  target: Uuid,
  nonce: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
  target: Uuid,
  challenge: Uuid,
  nonce: Uuid,
  group: String,
  revision: String,
  // Only the owner can act without a membership, for directory operations.
  member: Option<Member>,
  operation: Operation,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
  nonce: Uuid,
  reply: Reply,
}

pub async fn exchange(
  session: Session<'_>,
  target: Uuid,
  operation: Operation,
  input: &mut (impl AsyncRead + Unpin),
  output: &mut (impl AsyncWrite + Unpin),
) -> Result<Reply, Error> {
  let server = session.peer(target)?;
  let hello: Signed<Challenge> = receive(input).await?;
  hello.verify(&server.key, "challenge")?;
  if hello.data.target != target {
    return Err(Error::Identity);
  }
  let nonce = Uuid::new_v4();
  let call = Call {
    target,
    challenge: hello.data.nonce,
    nonce,
    group: session.view.name().to_owned(),
    revision: session.view.id()?,
    member: session.view.find(session.trust.local()).cloned(),
    operation,
  };
  let request = Signed::new(&session.trust.device.signing_key()?, "call", call)?;
  send(output, &request).await?;
  let result: Signed<Receipt> = receive(input).await?;
  result.verify(&server.key, "receipt")?;
  if result.data.nonce != nonce {
    return Err(Error::Signature);
  }
  Ok(result.data.reply)
}

pub async fn serve(
  selection: &Selection,
  state: &State,
  output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error> {
  let key = state.trust()?.device.signing_key()?;
  let target = state.local.machine_id;
  let nonce = Uuid::new_v4();
  send(
    output,
    &Signed::new(&key, "challenge", Challenge { target, nonce })?,
  )
  .await?;
  let request: Signed<Call> = receive(&mut tokio::io::stdin()).await?;
  if request.data.target != target || request.data.challenge != nonce {
    return Err(Error::Signature);
  }
  let current = selection.verify()?;
  if current != *state {
    return Err(Error::Conflict);
  }
  let caller_nonce = request.data.nonce;
  let reply = handle(state, &request)?;
  send(
    output,
    &Signed::new(
      &key,
      "receipt",
      Receipt {
        nonce: caller_nonce,
        reply,
      },
    )?,
  )
  .await
}

fn authenticate(trust: &Trust, request: &Signed<Call>) -> Result<Uuid, Error> {
  let view = trust.group(&request.data.group)?;
  let device = if let Some(member) = &request.data.member {
    if matches!(request.data.operation, Operation::Pull | Operation::Pair) {
      // A member may need to fetch a revision changing its own roles.
      if !view
        .find(member.id())
        .is_some_and(|m| m.device.matches(&member.device))
      {
        view.check_member(member)?;
      }
    } else {
      view.check_member(member)?;
    }
    &member.device
  } else {
    &trust.authority.data.owner
  };
  request.verify(&device.key, "call")?;
  Ok(device.machine.machine_id)
}

fn handle(state: &State, request: &Signed<Call>) -> Result<Reply, Error> {
  let trust = state.trust()?;
  let call = &request.data;
  if let Operation::Push { update } = &call.operation {
    if update.view.name() != call.group || update.view.id()? != call.revision {
      return Err(Error::Revision);
    }
    // Validate the owner and the update against the pinned root first. A
    // newly appointed owner or replica may be delivering its first revision.
    let next = state.update((**update).clone(), None)?;
    let source = authenticate(next.trust()?, request)?;
    if source != next.trust()?.authority.data.owner.machine.machine_id {
      require(call, Role::Replicate)?;
    }
    store::save(Some(state), &next)?;
    return Ok(Reply::Accepted);
  }
  let source = authenticate(trust, request)?;
  let view = trust.group(&call.group)?;
  match &call.operation {
    Operation::Pair => return Ok(Reply::Accepted),
    Operation::Pull => {
      return Ok(Reply::Scoped {
        update: Box::new(trust.export(&call.group, source)?),
      });
    }
    _ if call.revision != view.id()? => return Err(Error::Revision),
    _ => {}
  }
  match &call.operation {
    Operation::Shell => {
      require(call, Role::Control)?;
      view.require(trust.local(), Role::Target)?;
      let ticket = Uuid::new_v4();
      let now = time::OffsetDateTime::now_utc().unix_timestamp();
      let mut next = state.clone();
      let tickets = &mut next.trust.as_mut().ok_or(Error::Unmanaged)?.tickets;
      tickets.retain(|_, expiry| *expiry > now);
      tickets.insert(ticket, now + 60);
      store::save(Some(state), &next)?;
      Ok(Reply::Ticket { ticket })
    }
    Operation::Submit { request } => {
      require(call, Role::Control)?;
      view.require(trust.local(), Role::Approve)?;
      if request.requester.machine_id != source || request.group() != Some(&call.group) {
        return Err(Error::Permission);
      }
      request.authorize(trust)?;
      let mut next = state.clone();
      next.enqueue(request.clone())?;
      store::save(Some(state), &next)?;
      Ok(Reply::Queued)
    }
    Operation::Key { change } => {
      require(call, Role::Approve)?;
      view.require(trust.local(), Role::Target)?;
      Ok(Reply::Key {
        changed: change.apply(state, Some((view, source)))?,
      })
    }
    _ => Err(Error::Protocol),
  }
}

fn require(call: &Call, role: Role) -> Result<(), Error> {
  if call.member.as_ref().is_some_and(|m| m.has(role)) {
    Ok(())
  } else {
    Err(Error::Permission)
  }
}

// The second SSH connection has a terminal, so it cannot carry framed JSON.
// Consume the short-lived ticket under the same lock as group updates.
pub fn consume(state: &State, ticket: Uuid) -> Result<(), Error> {
  let mut next = state.clone();
  let expiry = next
    .trust
    .as_mut()
    .ok_or(Error::Unmanaged)?
    .tickets
    .remove(&ticket)
    .ok_or(Error::Permission)?;
  if expiry <= time::OffsetDateTime::now_utc().unix_timestamp() {
    return Err(Error::Permission);
  }
  store::save(Some(state), &next)
}
