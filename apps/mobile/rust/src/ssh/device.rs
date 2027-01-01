//! The platform keystore signs SSH authentication requests. Only the public
//! point and DER signatures cross the platform boundary.
use ctmux_terminal::Result;
use flutter_rust_bridge::DartFnFuture;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use russh::keys::{
  HashAlg, PublicKey,
  agent::AgentIdentity,
  ssh_key::{self, encoding::Encode, public::EcdsaPublicKey},
};
use std::sync::Arc;

pub(crate) const COPY_ID: &str = include_str!("copy-id.sh");

#[derive(Clone)]
pub struct DeviceKey {
  pub public: PublicKey,
  sign: Arc<dyn Fn(Vec<u8>) -> DartFnFuture<Vec<u8>> + Send + Sync>,
}

impl DeviceKey {
  pub fn new(
    point: &[u8],
    sign: impl Fn(Vec<u8>) -> DartFnFuture<Vec<u8>> + Send + Sync + 'static,
  ) -> Result<Self> {
    let verifier = VerifyingKey::from_sec1_bytes(point)
      .map_err(|_| "The device returned an invalid SSH public key")?;
    let public = PublicKey::new(EcdsaPublicKey::from(verifier).into(), "ctl-mobile");
    Ok(Self {
      public,
      sign: Arc::new(sign),
    })
  }
}

impl russh::Signer for DeviceKey {
  type Error = ctmux_terminal::Error;

  async fn auth_sign(
    &mut self,
    key: &AgentIdentity,
    _: Option<HashAlg>,
    mut request: Vec<u8>,
  ) -> Result<Vec<u8>> {
    if key.public_key().key_data() != self.public.key_data() {
      return Err("Unexpected SSH signing identity".into());
    }
    let der = (self.sign)(request.clone()).await;
    let signature = ssh_key::Signature::try_from(Signature::from_der(&der)?)?;
    self.public.key_data().verify(&request, &signature)?;
    // russh expects the original request followed by an SSH string.
    signature.encode_prefixed(&mut request)?;
    Ok(request)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use p256::ecdsa::{SigningKey, signature::Signer as _};
  use russh::Signer as _;

  #[tokio::test]
  async fn rejects_invalid_points_and_mismatched_signatures() -> Result<()> {
    assert!(DeviceKey::new(b"not a public key", |_| unreachable!()).is_err());
    let first = SigningKey::from_slice(&[1; 32])?;
    let second = SigningKey::from_slice(&[2; 32])?;
    let point = first.verifying_key().to_sec1_point(false);
    let mut key = DeviceKey::new(point.as_bytes(), move |request| {
      let signature: Signature = second.sign(&request);
      Box::pin(async move { signature.to_der().as_bytes().to_vec() })
    })?;
    let expected = AgentIdentity::from(key.public.clone());
    assert!(key.auth_sign(&expected, None, vec![1, 2]).await.is_err());
    let mut locked = DeviceKey::new(point.as_bytes(), |_| Box::pin(async { Vec::new() }))?;
    assert!(locked.auth_sign(&expected, None, vec![1, 2]).await.is_err());
    Ok(())
  }
}
