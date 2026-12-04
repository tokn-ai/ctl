//! The pre-shared secret authenticates both complete SDP descriptions before
//! either side attaches a desktop. DTLS/SRTP handles traffic encryption.
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const PROTOCOL: &str = "1.0.1";
pub const SDP_LIMIT: usize = 128 * 1024;
const MAX_LIFETIME_MS: u64 = 120_000;
type Proof = Hmac<Sha256>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Access {
  View,
  Control,
}

impl Access {
  fn label(self) -> &'static str {
    match self {
      Self::View => "view",
      Self::Control => "control",
    }
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
  #[serde(rename = "type")]
  pub kind: String,
  pub protocol: String,
  pub session_id: String,
  pub expires_at_ms: u64,
  pub target: String,
  pub window_id: Option<String>,
  pub agent_id: String,
  pub access: Access,
  pub sdp: String,
  pub proof: String,
}

#[derive(Serialize)]
pub struct Answer {
  #[serde(rename = "type")]
  kind: &'static str,
  protocol: &'static str,
  session_id: String,
  sdp: String,
  proof: String,
}

pub fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_millis() as u64
}

pub struct PairingKey(Zeroizing<[u8; 32]>);

impl PairingKey {
  pub fn from_hex(token: &str) -> Result<Self, &'static str> {
    let mut key = Zeroizing::new([0; 32]);
    hex::decode_to_slice(token.trim(), key.as_mut())
      .map_err(|_| "token must contain 64 hexadecimal digits")?;
    Ok(Self(key))
  }

  fn mac(&self, fields: &[&str]) -> Proof {
    let mut mac = Proof::new_from_slice(self.0.as_ref()).expect("fixed length key");
    for field in fields {
      mac.update(&(field.len() as u32).to_be_bytes());
      mac.update(field.as_bytes());
    }
    mac
  }

  fn offer_mac(&self, offer: &Offer) -> Proof {
    self.mac(&[
      "ctream_browser",
      PROTOCOL,
      "offer",
      &offer.session_id,
      &offer.expires_at_ms.to_string(),
      &offer.target,
      offer.window_id.as_deref().unwrap_or(""),
      &offer.agent_id,
      offer.access.label(),
      &offer.sdp,
    ])
  }

  pub fn verify(&self, offer: &Offer, now: u64) -> Option<Uuid> {
    if offer.kind != "offer"
      || offer.protocol != PROTOCOL
      || offer.sdp.is_empty()
      || offer.sdp.len() > SDP_LIMIT
      || offer.expires_at_ms <= now
      || offer.expires_at_ms - now > MAX_LIFETIME_MS
      || offer.target.len() > 64
      || !ctream_proto::valid_agent_id(&offer.agent_id)
      || offer
        .window_id
        .as_ref()
        .is_some_and(|id| !ctream_proto::valid_window_id(id))
    {
      return None;
    }
    let id = Uuid::parse_str(&offer.session_id).ok()?;
    if id.to_string() != offer.session_id {
      return None;
    }
    let mut proof = [0; 32];
    hex::decode_to_slice(&offer.proof, &mut proof).ok()?;
    if hex::encode(proof) != offer.proof {
      return None;
    }
    self.offer_mac(offer).verify_slice(&proof).ok()?;
    Some(id)
  }

  pub fn answer(&self, offer: &Offer, sdp: String) -> Answer {
    let proof = self.mac(&[
      "ctream_browser",
      PROTOCOL,
      "answer",
      &offer.session_id,
      &offer.proof,
      &sdp,
    ]);
    Answer {
      kind: "answer",
      protocol: PROTOCOL,
      session_id: offer.session_id.clone(),
      sdp,
      proof: hex::encode(proof.finalize().into_bytes()),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::{Value, json};

  #[test]
  fn shared_browser_vector_binds_the_source_identity_access_and_full_sdp() {
    let fixture: Value =
      serde_json::from_str(include_str!("../tests/signaling-vector.json")).unwrap();
    let key = PairingKey::from_hex(fixture["token_hex"].as_str().unwrap()).unwrap();
    let wire = fixture["offer"].clone();
    let offer: Offer = serde_json::from_value(wire.clone()).unwrap();
    let now = offer.expires_at_ms - 60_000;
    assert!(key.verify(&offer, now).is_some());
    assert!(key.verify(&offer, now - MAX_LIFETIME_MS).is_none());
    assert!(key.verify(&offer, offer.expires_at_ms).is_none());
    let expected = &fixture["answer"];
    let answer = key.answer(&offer, expected["sdp"].as_str().unwrap().to_owned());
    assert_eq!(serde_json::to_value(answer).unwrap(), *expected);
    for (field, substitute) in [
      ("target", json!(":1")),
      ("window_id", Value::Null),
      ("agent_id", json!("other")),
      ("access", json!("view")),
      ("sdp", json!(offer.sdp.replace("11", "22"))),
      ("session_id", json!("00000000-0000-4000-8000-000000000002")),
      ("expires_at_ms", json!(offer.expires_at_ms + 1)),
    ] {
      let mut changed = wire.clone();
      changed[field] = substitute;
      assert!(
        key
          .verify(&serde_json::from_value(changed).unwrap(), now)
          .is_none(),
        "{field}"
      );
    }
  }
  #[tokio::test]
  async fn only_authenticated_authorized_offers_consume_replay_slots() {
    use crate::{Gateway, MediaFamily, OfferError, Share};
    let vector: Value =
      serde_json::from_str(include_str!("../tests/signaling-vector.json")).unwrap();
    let key = PairingKey::from_hex(vector["token_hex"].as_str().unwrap()).unwrap();
    let signed = |target: &str| {
      let mut offer: Offer = serde_json::from_value(vector["offer"].clone()).unwrap();
      offer.sdp = "invalid SDP".into();
      offer.target = target.into();
      offer.expires_at_ms = now_ms() + 60_000;
      offer.proof = hex::encode(key.offer_mac(&offer).finalize().into_bytes());
      offer
    };
    let gateway = Gateway::new(
      "unused".into(),
      PairingKey::from_hex(vector["token_hex"].as_str().unwrap()).unwrap(),
      vec![Share {
        target: ctream_proto::Target::X11(0),
        window: Some("x11-1".into()),
        access: Access::Control,
      }],
      MediaFamily::Ipv4,
    )
    .await
    .unwrap();
    let mut forged = signed(":0");
    forged.access = Access::View;
    assert!(matches!(
      gateway.answer(forged).await,
      Err(OfferError::ExpiredOrInvalid)
    ));
    assert!(matches!(
      gateway.answer(signed(":1")).await,
      Err(OfferError::Forbidden)
    ));
    assert!(matches!(
      gateway.answer(signed(":0")).await,
      Err(OfferError::InvalidSdp)
    ));
    assert!(matches!(
      gateway.answer(signed(":0")).await,
      Err(OfferError::Replayed)
    ));
  }
}
