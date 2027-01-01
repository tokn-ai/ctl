//! Only public device cards and signed messages leave the profile. SSH login
//! keys, SSH certificate issuers and mesh signatures use different keys.
use std::io::{Read as _, Write as _};
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use ctl_core::{private_fs, vpn_vault};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::{Error, MANAGED, Machine, store};

pub fn digest(value: &impl Serialize) -> Result<String, Error> {
  Ok(STANDARD_NO_PAD.encode(Sha256::digest(serde_json::to_vec(value)?)))
}

pub(super) fn decode<const N: usize>(text: &str) -> Result<[u8; N], Error> {
  let mut bytes = [0; N];
  if STANDARD_NO_PAD
    .decode_slice(text, &mut bytes)
    .map_err(|_| Error::Signature)?
    != N
  {
    return Err(Error::Signature);
  }
  Ok(bytes)
}

pub fn public(key: &SigningKey) -> String {
  STANDARD_NO_PAD.encode(key.verifying_key().as_bytes())
}

fn verifier(key: &str) -> Result<VerifyingKey, Error> {
  let key = VerifyingKey::from_bytes(&decode(key)?).map_err(|_| Error::Signature)?;
  if key.is_weak() {
    return Err(Error::Signature);
  }
  Ok(key)
}

// Sign typed structs and ordered collections, never arbitrary JSON objects.
// The protocol version and purpose bind every signature to a single use.
fn message(domain: &str, value: &impl Serialize) -> Result<Vec<u8>, Error> {
  Ok(serde_json::to_vec(&("ctl_mesh", MANAGED, domain, value))?)
}

pub fn sign(key: &SigningKey, domain: &str, value: &impl Serialize) -> Result<String, Error> {
  Ok(STANDARD_NO_PAD.encode(key.sign(&message(domain, value)?).to_bytes()))
}

pub fn verify(
  key: &str,
  domain: &str,
  value: &impl Serialize,
  signature: &str,
) -> Result<(), Error> {
  verifier(key)?
    .verify_strict(
      &message(domain, value)?,
      &Signature::from_bytes(&decode(signature)?),
    )
    .map_err(|_| Error::Signature)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed<T> {
  pub data: T,
  signature: String,
}

impl<T: Serialize> Signed<T> {
  pub fn new(key: &SigningKey, domain: &str, data: T) -> Result<Self, Error> {
    Ok(Self {
      signature: sign(key, domain, &data)?,
      data,
    })
  }

  pub fn verify(&self, key: &str, domain: &str) -> Result<(), Error> {
    verify(key, domain, &self.data, &self.signature)
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
  pub machine: Machine,
  pub key: String,
  pub issuer: String,
}

fn secret(name: &str, create: bool) -> Result<SigningKey, Error> {
  let seed = vpn_vault::mesh_key(&store::root(false)?.join(name), create)?;
  Ok(SigningKey::from_bytes(&seed))
}

impl Device {
  pub fn local(machine: &Machine, create: bool) -> Result<Self, Error> {
    let _lock = store::lock(&store::root(false)?.join("identity.lock"))?;
    Ok(Self {
      machine: machine.clone(),
      key: public(&secret("device", create)?),
      issuer: public(&secret("issuer", create)?),
    })
  }

  pub fn validate(&self) -> Result<(), Error> {
    self.machine.validate()?;
    verifier(&self.key)?;
    verifier(&self.issuer)?;
    if self.key == self.issuer {
      return Err(Error::Identity);
    }
    Ok(())
  }

  pub fn matches(&self, other: &Self) -> bool {
    self.machine.machine_id == other.machine.machine_id
      && self.key == other.key
      && self.issuer == other.issuer
  }

  pub fn fingerprint(&self) -> Result<String, Error> {
    Ok(format!("SHA256:{}", digest(self)?))
  }

  pub fn signing_key(&self) -> Result<SigningKey, Error> {
    let key = secret("device", false)?;
    if public(&key) != self.key {
      return Err(Error::Identity);
    }
    Ok(key)
  }

  pub fn issuer_key(&self) -> Result<SigningKey, Error> {
    let key = secret("issuer", false)?;
    if public(&key) != self.issuer {
      return Err(Error::Identity);
    }
    Ok(key)
  }

  pub fn card(&self) -> Result<Signed<Self>, Error> {
    Signed::new(&self.signing_key()?, "identity", self.clone())
  }
}

impl Signed<Device> {
  pub fn check(&self, fingerprint: &str) -> Result<(), Error> {
    self.data.validate()?;
    self.verify(&self.data.key, "identity")?;
    if self.data.fingerprint()? != fingerprint {
      return Err(Error::Signature);
    }
    Ok(())
  }
}

const RECOVERY_MAGIC: &[u8] = b"ctl-mesh-recovery-v1\0";

pub fn new_recovery(path: &Path) -> Result<SigningKey, Error> {
  let mut seed = Zeroizing::new([0u8; 32]);
  getrandom::fill(seed.as_mut())
    .map_err(|_| Error::Invalid("Could not generate a recovery key."))?;
  let mut file = private_fs::options()
    .write(true)
    .create_new(true)
    .open(path)?;
  store::check(&file, true)?;
  file.write_all(RECOVERY_MAGIC)?;
  file.write_all(seed.as_slice())?;
  file.sync_all()?;
  let parent = path
    .parent()
    .filter(|p| !p.as_os_str().is_empty())
    .unwrap_or(Path::new("."));
  private_fs::sync_directory(parent)?;
  Ok(SigningKey::from_bytes(&seed))
}

pub fn recovery(path: &Path) -> Result<SigningKey, Error> {
  let mut file = private_fs::options().read(true).open(path)?;
  store::check(&file, true)?;
  let mut bytes = Zeroizing::new([0u8; RECOVERY_MAGIC.len() + 32]);
  file.read_exact(bytes.as_mut())?;
  if file.read(&mut [0])? != 0 || !bytes.starts_with(RECOVERY_MAGIC) {
    return Err(Error::Invalid("Invalid mesh recovery key file."));
  }
  Ok(SigningKey::from_bytes(
    bytes[RECOVERY_MAGIC.len()..]
      .try_into()
      .map_err(|_| Error::Signature)?,
  ))
}
