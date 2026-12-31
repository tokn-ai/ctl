//! Short-lived OpenSSH user certificates. A target must explicitly trust an
//! issuer. Trust expires independently and is scoped to one target revision.
use ssh_key::{PrivateKey, PublicKey, certificate::Builder, private::Ed25519Keypair};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
  Error, Request, State,
  identity::digest,
  policy::{Role, View},
  store,
};

#[cfg(unix)]
const MAX_HOURS: u16 = 168;

pub fn deadline(hours: Option<u16>) -> i64 {
  OffsetDateTime::now_utc().unix_timestamp() + i64::from(hours.unwrap_or(24)) * 3600
}

#[cfg(unix)]
pub fn expiry(expires: i64) -> Result<String, Error> {
  if expires <= OffsetDateTime::now_utc().unix_timestamp() || expires > deadline(Some(MAX_HOURS)) {
    return Err(Error::Invalid(
      "An SSH grant must expire within seven days.",
    ));
  }
  let t = OffsetDateTime::from_unix_timestamp(expires).map_err(|_| Error::Certificate)?;
  Ok(format!(
    "{:04}{:02}{:02}{:02}{:02}{:02}Z",
    t.year(),
    u8::from(t.month()),
    t.day(),
    t.hour(),
    t.minute(),
    t.second()
  ))
}

#[cfg(unix)]
pub fn issuer_public(device: &super::identity::Device) -> Result<String, Error> {
  let key = ssh_key::public::Ed25519PublicKey(super::identity::decode(&device.issuer)?);
  PublicKey::new(key.into(), "")
    .to_openssh()
    .map_err(|_| Error::Certificate)
}

pub fn principal(view: &View, target: Uuid) -> Result<String, Error> {
  // A profile identifies a single destination account, regardless of its IP.
  Ok(format!("ctl-{}", digest(&(view.id()?, target))?))
}

pub fn issue(state: &State, request: &Request, hours: Option<u16>) -> Result<String, Error> {
  let trust = state.trust()?;
  let view = request.authorize(trust)?;
  view.require(trust.local(), Role::Approve)?;
  let issuer = PrivateKey::from(Ed25519Keypair::from(trust.device.issuer_key()?));
  let _guard = store::guard(Some(state))?;
  let key = PublicKey::from_openssh(&request.public_key).map_err(|_| Error::PublicKey)?;
  let now = OffsetDateTime::now_utc().unix_timestamp();
  let mut nonce = [0; 32];
  getrandom::fill(&mut nonce).map_err(|_| Error::Certificate)?;
  let serial = u64::from_be_bytes(nonce[..8].try_into().map_err(|_| Error::Certificate)?);
  let mut builder = Builder::new(
    nonce,
    key.key_data().clone(),
    u64::try_from(now - 30).map_err(|_| Error::Certificate)?,
    u64::try_from(deadline(hours)).map_err(|_| Error::Certificate)?,
  )
  .map_err(|_| Error::Certificate)?;
  let id = format!("ctl-{}-{}", request.requester.machine_id, request.target_id);
  let principal = principal(view, request.target_id)?;
  builder
    .serial(serial)
    .and_then(|b| b.key_id(id))
    .and_then(|b| b.valid_principal(principal))
    .and_then(|b| b.extension("permit-pty", ""))
    .map_err(|_| Error::Certificate)?;
  builder
    .sign(&issuer)
    .and_then(|c| c.to_openssh())
    .map_err(|_| Error::Certificate)
}
