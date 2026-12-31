//! Only canonical Ed25519 public keys cross this boundary. Comments, key
//! options, paths and private-key data are never part of a request.

use std::path::Path;

use base64::{
  Engine as _,
  engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use ctl_core::{private_fs, protocol::ProtocolVersion};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{Error, Machine, VERSION, store};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
  protocol_version: ProtocolVersion,
  pub requester: Machine,
  pub target_id: Uuid,
  pub public_key: String,
}

impl Request {
  pub fn create(requester: Machine, target_id: Uuid, path: &Path) -> Result<Self, Error> {
    if path.extension().is_none_or(|ext| ext != "pub") {
      return Err(Error::PublicKey);
    }
    let file = private_fs::options().read(true).open(path)?;
    store::check(&file, false)?;
    let bytes = Zeroizing::new(store::read(file, 8192)?);
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::PublicKey)?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.contains(['\r', '\n', '\0']) {
      return Err(Error::PublicKey);
    }
    let mut fields = line.split_ascii_whitespace();
    if fields.next() != Some("ssh-ed25519") {
      return Err(Error::PublicKey);
    }
    let blob = fields.next().ok_or(Error::PublicKey)?;
    let request = Self {
      protocol_version: VERSION,
      requester,
      target_id,
      public_key: format!("ssh-ed25519 {blob}"),
    };
    request.validate(target_id)?;
    Ok(request)
  }

  pub fn validate(&self, target_id: Uuid) -> Result<String, Error> {
    if self.protocol_version != VERSION {
      return Err(Error::Protocol);
    }
    self.requester.validate()?;
    if self.target_id != target_id || target_id == self.requester.machine_id || target_id.is_nil() {
      return Err(Error::Identity);
    }
    fingerprint(&self.public_key)
  }
}

fn fingerprint(key: &str) -> Result<String, Error> {
  // RFC 8709, section 4. A string containing the algorithm, followed by
  // a string containing the 32-byte public key. Reject options and comments.
  const PREFIX: &[u8] = b"\0\0\0\x0bssh-ed25519\0\0\0\x20";
  let encoded = key.strip_prefix("ssh-ed25519 ").ok_or(Error::PublicKey)?;
  let blob = STANDARD.decode(encoded).map_err(|_| Error::PublicKey)?;
  if blob.len() != PREFIX.len() + 32
    || !blob.starts_with(PREFIX)
    || STANDARD.encode(&blob) != encoded
  {
    return Err(Error::PublicKey);
  }
  Ok(format!(
    "SHA256:{}",
    STANDARD_NO_PAD.encode(Sha256::digest(blob))
  ))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Change {
  Grant {
    request: Request,
    fingerprint: String,
  },
  Revoke {
    requester_id: Uuid,
    fingerprint: String,
  },
}

impl Change {
  pub fn validate(&self, local: Uuid) -> Result<(), Error> {
    match self {
      Self::Grant {
        request,
        fingerprint,
      } => {
        if &request.validate(local)? != fingerprint {
          return Err(Error::Fingerprint);
        }
      }
      Self::Revoke {
        requester_id,
        fingerprint,
      } => {
        if *requester_id == local || requester_id.is_nil() {
          return Err(Error::Identity);
        }
        if fingerprint
          .strip_prefix("SHA256:")
          .and_then(|hash| STANDARD_NO_PAD.decode(hash).ok())
          .is_none_or(|bytes| bytes.len() != 32)
        {
          return Err(Error::Fingerprint);
        }
      }
    }
    Ok(())
  }

  #[cfg(unix)]
  pub fn apply(&self, local: Uuid) -> Result<bool, Error> {
    let home = dirs::home_dir().ok_or(Error::Invalid("No SSH home directory."))?;
    self.apply_at(local, &home)
  }

  #[cfg(windows)]
  pub fn apply(&self, local: Uuid) -> Result<bool, Error> {
    self.validate(local)?;
    Err(Error::Invalid(
      "Mesh enrollment requires a Unix SSH destination.",
    ))
  }

  #[cfg(unix)]
  fn apply_at(&self, local: Uuid, home: &Path) -> Result<bool, Error> {
    const LIMIT: u64 = 1024 * 1024;
    self.validate(local)?;
    store::directory(home, false)?;
    let ssh = home.join(".ssh");
    store::directory(&ssh, true)?;
    let _lock = store::lock(&ssh.join(".ctl-mesh.lock"))?;
    let path = ssh.join("authorized_keys");
    let load = || match private_fs::options().read(true).open(&path) {
      Ok(file) => {
        store::check(&file, false)?;
        store::read(file, LIMIT)
      }
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
      Err(error) => Err(error.into()),
    };
    let previous = load()?;
    let updated = self.edit(&previous)?;
    if updated == previous {
      return Ok(false);
    }
    if updated.len() as u64 > LIMIT {
      return Err(Error::Invalid("The authorized_keys file is full."));
    }
    // An editor outside ctl might not take our lock.
    if load()? != previous {
      return Err(Error::Conflict);
    }
    store::replace(&path, &updated)?;
    Ok(true)
  }

  #[cfg(unix)]
  fn edit(&self, bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut result = Vec::new();
    match self {
      Self::Grant { request, .. } => {
        let key = &request.public_key;
        let blob = key.strip_prefix("ssh-ed25519 ").ok_or(Error::PublicKey)?;
        let marker = format!("ctl-mesh:{}", request.requester.machine_id);
        let entry = format!("{key} {marker}");
        let mut present = false;
        for line in bytes.split(|byte| *byte == b'\n') {
          let line = line.strip_suffix(b"\r").unwrap_or(line);
          if line == entry.as_bytes() {
            present = true;
          } else if line
            .split(u8::is_ascii_whitespace)
            .any(|field| field == blob.as_bytes() || field == marker.as_bytes())
          {
            // An existing key could have restrictions. Never add a second
            // unrestricted entry or replace an earlier key for this device.
            return Err(Error::Invalid(
              "This key or machine already has a different authorized_keys entry. Review it before granting access.",
            ));
          }
        }
        result.extend_from_slice(bytes);
        if !present {
          if !result.is_empty() && !result.ends_with(b"\n") {
            result.push(b'\n');
          }
          result.extend_from_slice(entry.as_bytes());
          result.push(b'\n');
        }
      }
      Self::Revoke {
        requester_id,
        fingerprint: expected,
      } => {
        let suffix = format!(" ctl-mesh:{requester_id}");
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
          let entry = line.strip_suffix(b"\n").unwrap_or(line);
          let entry = entry.strip_suffix(b"\r").unwrap_or(entry);
          let exact = entry
            .strip_suffix(suffix.as_bytes())
            .and_then(|key| std::str::from_utf8(key).ok())
            .and_then(|key| fingerprint(key).ok())
            .is_some_and(|actual| &actual == expected);
          if !exact {
            result.extend_from_slice(line);
          }
        }
      }
    }
    Ok(result)
  }
}
