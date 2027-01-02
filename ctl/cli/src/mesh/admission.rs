//! Shared signed enrollment for an existing SSH account and a one-time
//! invitation. Preserve the 1.0.3 wire structs and signature domains. The
//! invitation binds the offer to additional owner-signed terms and a channel.
use ctl_core::protocol::ProtocolVersion;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
  Error, State,
  identity::{Device, Signed, digest},
  policy::{Member, Update},
  setup::Membership,
  store,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Begin {
  pub protocol_version: ProtocolVersion,
  nonce: Uuid,
  pub authority: String,
  pub group: String,
  pub number: u64,
  pub revision: String,
  pub name: String,
  pub expected: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
  begin: String,
  nonce: Uuid,
  pub device: Device,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Commit {
  offer: String,
  update: Update,
}

impl Begin {
  pub fn new(
    state: &State,
    group: &str,
    version: ProtocolVersion,
    name: String,
    expected: Option<Uuid>,
  ) -> Result<Self, Error> {
    let trust = state.trust()?;
    let view = trust.group(group)?;
    Ok(Self {
      protocol_version: version,
      nonce: Uuid::new_v4(),
      authority: digest(&trust.authority)?,
      group: group.to_owned(),
      number: view.head.data.number,
      revision: view.id()?,
      name,
      expected,
    })
  }

  pub fn prepare(
    &self,
    previous: Option<&State>,
    version: ProtocolVersion,
  ) -> Result<State, Error> {
    if self.protocol_version != version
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

  pub fn offer(
    &self,
    state: &State,
    challenge: &impl Serialize,
  ) -> Result<(Signed<Offer>, SigningKey), Error> {
    store::root(true)?;
    let device = Device::local(
      &state.local,
      state.trust.is_none() && self.expected.is_none(),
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
        begin: digest(challenge)?,
        nonce: Uuid::new_v4(),
        device,
      },
    )?;
    Ok((offer, key))
  }

  pub fn admit(
    &self,
    state: &State,
    offer: &Signed<Offer>,
    challenge: &impl Serialize,
    require_name: bool,
    args: &Membership,
  ) -> Result<State, Error> {
    let device = &offer.data.device;
    device.validate()?;
    offer.verify(&device.key, "enrollment-offer")?;
    let id = device.machine.machine_id;
    if offer.data.begin != digest(challenge)?
      || offer.data.nonce.is_nil()
      || id == state.local.machine_id
      || self.expected.is_some_and(|expected| id != expected)
      || (require_name && self.name != device.machine.name)
    {
      return Err(Error::Identity);
    }
    if let Some(pin) = &args.fingerprint
      && device.fingerprint()? != *pin
    {
      return Err(Error::Signature);
    }
    if device.machine.name == state.local.name
      || state
        .trust()?
        .group(&self.group)?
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
      &self.group,
      Member::new(device.clone(), args.roles.clone(), args.tags.clone()),
      false,
    )?;
    state.with_trust(trust)
  }

  pub fn commit(
    &self,
    next: &State,
    offer: &Signed<Offer>,
    key: &SigningKey,
  ) -> Result<Signed<Commit>, Error> {
    let id = offer.data.device.machine.machine_id;
    let update = next.trust()?.export(&self.group, id)?;
    Signed::new(
      key,
      "enrollment-commit",
      Commit {
        offer: digest(offer)?,
        update,
      },
    )
  }

  pub fn accept(
    &self,
    state: &State,
    offer: &Signed<Offer>,
    commit: Signed<Commit>,
    key: &SigningKey,
  ) -> Result<(State, Signed<String>), Error> {
    let update = &commit.data.update;
    if commit.data.offer != digest(offer)?
      || digest(&update.authority)? != self.authority
      || update.view.name() != self.group
      || update.view.find(state.local.machine_id).is_none()
    {
      return Err(Error::Identity);
    }
    commit.verify(&update.authority.data.owner.key, "enrollment-commit")?;
    let receipt = Signed::new(key, "enrollment-receipt", digest(&commit)?)?;
    let pin = update.authority.data.pin()?;
    let next = state.update(commit.data.update, Some(&pin))?;
    Ok((next, receipt))
  }
}

impl Signed<Commit> {
  pub fn verify_receipt(&self, device: &Device, receipt: &Signed<String>) -> Result<(), Error> {
    receipt.verify(&device.key, "enrollment-receipt")?;
    if receipt.data != digest(self)? {
      return Err(Error::Signature);
    }
    Ok(())
  }
}
