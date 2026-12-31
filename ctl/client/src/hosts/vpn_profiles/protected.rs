//! On-disk envelope shared by the desktop and CLI. The authenticated payload
//! is the existing, fully validated document. Encrypting the whole document
//! also covers credentials embedded in URLs and inline `OpenVPN` material.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chacha20poly1305::{
  KeyInit, XChaCha20Poly1305, XNonce,
  aead::{Aead, AeadCore, OsRng, Payload},
};
use ctl_core::vpn_vault::Key;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::Error;

const SCHEMA: u32 = 3;
const AAD: &[u8] = b"dev.tokn-ai.ctl/vpns.json/v3";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Envelope {
  schema_version: u32,
  nonce: String,
  ciphertext: String,
}

impl Envelope {
  pub(super) fn open(self, key: &Key) -> Result<Zeroizing<Vec<u8>>, Error> {
    if self.schema_version != SCHEMA {
      return Err(Error::Invalid);
    }
    let mut nonce = XNonce::default();
    if STANDARD
      .decode_slice(self.nonce, &mut nonce)
      .map_err(|_| Error::Invalid)?
      != nonce.len()
    {
      return Err(Error::Invalid);
    }
    let ciphertext = STANDARD
      .decode(self.ciphertext)
      .map_err(|_| Error::Invalid)?;
    let cipher = XChaCha20Poly1305::new((&**key).into());
    cipher
      .decrypt(
        &nonce,
        Payload {
          msg: &ciphertext,
          aad: AAD,
        },
      )
      .map(Zeroizing::new)
      .map_err(|_| Error::Protection)
  }

  pub(super) fn seal(bytes: &[u8], key: &Key) -> Result<Vec<u8>, Error> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let cipher = XChaCha20Poly1305::new((&**key).into());
    let ciphertext = cipher
      .encrypt(
        &nonce,
        Payload {
          msg: bytes,
          aad: AAD,
        },
      )
      .map_err(|_| Error::Protection)?;
    serde_json::to_vec_pretty(&Self {
      schema_version: SCHEMA,
      nonce: STANDARD.encode(nonce),
      ciphertext: STANDARD.encode(ciphertext),
    })
    .map_err(|_| Error::EncodingFailed)
  }
}
