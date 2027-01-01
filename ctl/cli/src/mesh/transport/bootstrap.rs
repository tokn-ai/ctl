//! First enrollment runs inside one strictly checked SSH login to a saved
//! account. Never enable the unsigned peer protocol on the way to joining.
//! Each signature commits to the preceding frame, starting with the version
//! and fresh challenge. Ordinary policy documents retain their 1.0.2 format.
use ctl_core::protocol::ProtocolVersion;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Error, Remote, Route, State, receive, send, store};
use crate::mesh::{
  Binding, Machine, SETUP,
  identity::{Device, Signed, digest},
  policy::{Member, Update},
  setup::Add,
};

#[derive(Debug, clap::Args)]
pub(crate) struct Bootstrap {
  #[arg(long)]
  protocol: ProtocolVersion,
  #[arg(long)]
  account: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Begin {
  protocol_version: ProtocolVersion,
  nonce: Uuid,
  authority: String,
  group: String,
  number: u64,
  revision: String,
  name: String,
  expected: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
  begin: String,
  nonce: Uuid,
  device: Device,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
  offer: String,
  update: Update,
}

impl Begin {
  fn prepare(&self, previous: Option<&State>) -> Result<State, Error> {
    if self.protocol_version != SETUP
      || self.nonce.is_nil()
      || !crate::mesh::policy::label(&self.group)
      || self.number == 0
    {
      return Err(Error::Protocol);
    }
    let Some(state) = previous else {
      let mut state = State::new(self.name.clone());
      // An interrupted first enrollment may have committed the device on
      // the owner only. That owner also checks the original signing keys.
      if let Some(id) = self.expected {
        state.local.machine_id = id;
      }
      state.validate()?;
      return Ok(state);
    };
    if !state.enabled {
      return Err(Error::Disabled);
    }
    if self.expected.is_some_and(|id| id != state.local.machine_id) {
      return Err(Error::Identity);
    }
    if let Some(trust) = &state.trust {
      if trust.owner() || digest(&trust.authority)? != self.authority {
        return Err(Error::Invalid(
          "This account already owns or belongs to a different mesh authority.",
        ));
      }
      if let Ok(view) = trust.group(&self.group)
        && (view.head.data.number > self.number
          || (view.head.data.number == self.number && view.id()? != self.revision))
      {
        return Err(Error::Revision);
      }
    } else if !state.peers.is_empty() || !state.pending.is_empty() {
      return Err(Error::Invalid(
        "This account has unsigned peers or requests. Use the manual mesh import flow to replace them.",
      ));
    }
    Ok(state.clone())
  }
}

pub(in crate::mesh) async fn serve(args: Bootstrap) -> Result<(), Error> {
  if args.protocol != SETUP {
    return Err(Error::Protocol);
  }
  if let Some(account) = args.account {
    store::verify_account(account)?;
  }
  let mut input = tokio::io::stdin();
  let mut output = tokio::io::stdout();
  let begin: Begin = receive(&mut input).await?;
  let previous = store::existing()?;
  let state = begin.prepare(previous.as_ref())?;
  store::root(true)?;
  let device = Device::local(
    &state.local,
    state.trust.is_none() && begin.expected.is_none(),
  )?;
  if let Some(trust) = &state.trust
    && !trust.device.matches(&device)
  {
    return Err(Error::Identity);
  }
  let key = device.signing_key()?;
  let offer = Signed::new(
    &key,
    "enrollment-offer",
    Offer {
      begin: digest(&begin)?,
      nonce: Uuid::new_v4(),
      device,
    },
  )?;
  send(&mut output, &offer).await?;
  let commit: Signed<Commit> = receive(&mut input).await?;
  let update = &commit.data.update;
  if commit.data.offer != digest(&offer)?
    || digest(&update.authority)? != begin.authority
    || update.view.name() != begin.group
    || update.view.find(state.local.machine_id).is_none()
  {
    return Err(Error::Identity);
  }
  commit.verify(&update.authority.data.owner.key, "enrollment-commit")?;
  let receipt = digest(&commit)?;
  let pin = update.authority.data.pin()?;
  let next = state.update(commit.data.update, Some(&pin))?;
  if let Some(account) = args.account {
    store::verify_account(account)?;
  }
  store::save(previous.as_ref(), &next)?;
  send(
    &mut output,
    &Signed::new(&key, "enrollment-receipt", receipt)?,
  )
  .await
}

fn admit(
  state: &State,
  begin: &Begin,
  offer: &Signed<Offer>,
  args: Add,
  binding: Binding,
) -> Result<State, Error> {
  let device = &offer.data.device;
  device.validate()?;
  offer.verify(&device.key, "enrollment-offer")?;
  let id = device.machine.machine_id;
  if offer.data.begin != digest(begin)?
    || offer.data.nonce.is_nil()
    || id == state.local.machine_id
    || begin.expected.is_some_and(|expected| id != expected)
    || args
      .name
      .as_ref()
      .is_some_and(|name| name != &device.machine.name)
  {
    return Err(Error::Identity);
  }
  if let Some(pin) = args.fingerprint
    && device.fingerprint()? != pin
  {
    return Err(Error::Signature);
  }
  if device.machine.name == state.local.name
    || state
      .trust()?
      .group(&begin.group)?
      .members
      .iter()
      .any(|m| m.device.machine.name == device.machine.name && m.id() != id)
  {
    return Err(Error::Invalid(
      "This machine name is already in use. Choose a unique mesh name.",
    ));
  }
  let mut trust = state.trust()?.clone();
  trust.grant(
    &begin.group,
    Member::new(device.clone(), args.roles, args.tags),
    false,
  )?;
  let mut next = state.with_trust(trust)?;
  let peer = next
    .peers
    .iter_mut()
    .find(|p| p.machine.machine_id == id)
    .ok_or(Error::Identity)?;
  if peer
    .binding
    .as_ref()
    .is_some_and(|old| old.host_id != binding.host_id)
  {
    return Err(Error::Invalid(
      "This machine already has a different saved host. Use ctl mesh pair to change it.",
    ));
  }
  peer.binding = Some(binding);
  next.validate()?;
  Ok(next)
}

impl Route {
  pub(in crate::mesh) async fn enroll(
    &self,
    state: &State,
    group: &str,
    args: Add,
    binding: Binding,
    expected: Option<Uuid>,
  ) -> Result<(State, Machine), Error> {
    let trust = state.trust()?;
    let view = trust.group(group)?;
    let key = trust.device.signing_key()?;
    let begin = Begin {
      protocol_version: SETUP,
      nonce: Uuid::new_v4(),
      authority: digest(&trust.authority)?,
      group: group.to_owned(),
      number: view.head.data.number,
      revision: view.id()?,
      name: args.name.clone().unwrap_or_else(|| self.host_name.clone()),
      expected,
    };
    let mut recorded = false;
    let result = self
      .transfer(Remote::Bootstrap, async |input, output| {
        send(output, &begin).await?;
        let offer: Signed<Offer> = receive(input).await?;
        let next = admit(state, &begin, &offer, args, binding)?;
        let device = &offer.data.device;
        let update = next.trust()?.export(group, device.machine.machine_id)?;
        let commit = Signed::new(
          &key,
          "enrollment-commit",
          Commit {
            offer: digest(&offer)?,
            update,
          },
        )?;
        // Never release a signed revision until its single writer has
        // durably recorded it. A lost receipt can be retried without a fork.
        store::save(Some(state), &next)?;
        recorded = true;
        send(output, &commit).await?;
        let receipt: Signed<String> = receive(input).await?;
        receipt.verify(&device.key, "enrollment-receipt")?;
        if receipt.data != digest(&commit)? {
          return Err(Error::Signature);
        }
        Ok((next, device.machine.clone()))
      })
      .await;
    if recorded && result.is_err() {
      eprintln!(
        "Membership saved locally. Delivery unconfirmed. Repeat the same ctl mesh add command to retry."
      );
    } else if matches!(result, Err(Error::Closed | Error::Protocol)) {
      return Err(Error::Invalid(
        "Could not start mesh enrollment. Check noninteractive SSH access and ctl_mesh 1.0.3 on the saved account. Use manual enrollment with 1.0.2.",
      ));
    }
    result
  }
}
