//! Browser-facing WebRTC gateway for one desktop account. Applications may
//! deliver signed offers and answers through their own public signaling channel.
mod auth;
mod desktop;
mod peer;
mod session;

pub use auth::{Access, Answer, Offer, PairingKey};

use ctream_proto::Target;
use desktop::Source;
use std::{
  collections::HashMap,
  fmt, io,
  path::PathBuf,
  sync::{Arc, Mutex},
};
use tokio::{
  sync::{Semaphore, watch},
  task::JoinSet,
};
use uuid::Uuid;

#[derive(Clone)]
pub struct Share {
  pub target: Target,
  pub window: Option<String>,
  pub access: Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferError {
  Forbidden,
  ExpiredOrInvalid,
  Replayed,
  AtCapacity,
  InvalidSdp,
  ShuttingDown,
}

impl fmt::Display for OfferError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(match self {
      Self::Forbidden => "source or access level is not shared",
      Self::ExpiredOrInvalid => "invalid or expired signed offer",
      Self::Replayed => "offer already used",
      Self::AtCapacity => "gateway is at capacity",
      Self::InvalidSdp => "could not negotiate the offered WebRTC session",
      Self::ShuttingDown => "gateway is stopping",
    })
  }
}
impl std::error::Error for OfferError {}

pub struct Gateway {
  key: PairingKey,
  shares: Vec<Source>,
  permits: Arc<Semaphore>,
  // Keep consumed IDs through their signed expiry even after the peer has left.
  recent: Mutex<HashMap<Uuid, u64>>,
  stopping: watch::Sender<bool>,
  sessions: Mutex<JoinSet<()>>,
}

impl Gateway {
  pub fn new(agent: PathBuf, key: PairingKey, shares: Vec<Share>) -> io::Result<Self> {
    if shares.is_empty() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "supply a display or window to share",
      ));
    }
    let shares = shares
      .into_iter()
      .map(|share| {
        let source = Source {
          agent: agent.clone(),
          target: share.target,
          window: share.window,
          allow_control: share.access == Access::Control,
        };
        source.selection().validate_target()?;
        Ok(source)
      })
      .collect::<io::Result<Vec<_>>>()?;
    Ok(Self {
      key,
      shares,
      permits: Arc::new(Semaphore::new(16)),
      recent: Mutex::default(),
      stopping: watch::channel(false).0,
      sessions: Mutex::new(JoinSet::new()),
    })
  }

  fn source(&self, offer: &Offer) -> Result<Source, OfferError> {
    let target = Target::parse(&offer.target).map_err(|_| OfferError::Forbidden)?;
    let share = self
      .shares
      .iter()
      .find(|s| {
        s.target == target
          && s.window == offer.window_id
          && (offer.access == Access::View || s.allow_control)
      })
      .ok_or(OfferError::Forbidden)?;
    Ok(Source {
      allow_control: offer.access == Access::Control,
      ..share.clone()
    })
  }

  pub async fn answer(&self, offer: Offer) -> Result<Answer, OfferError> {
    let now = auth::now_ms();
    let id = self
      .key
      .verify(&offer, now)
      .ok_or(OfferError::ExpiredOrInvalid)?;
    let source = self.source(&offer)?;
    let permit = self
      .permits
      .clone()
      .try_acquire_owned()
      .map_err(|_| OfferError::AtCapacity)?;
    {
      let mut recent = self.recent.lock().unwrap();
      recent.retain(|_, expiry| *expiry > now);
      if recent.contains_key(&id) {
        return Err(OfferError::Replayed);
      }
      if recent.len() >= 4096 {
        return Err(OfferError::AtCapacity);
      }
      recent.insert(id, offer.expires_at_ms);
    }
    let (sdp, peer) = peer::accept(&offer.sdp)
      .await
      .map_err(|_| OfferError::InvalidSdp)?;
    let answer = self.key.answer(&offer, sdp);
    let mut sessions = self.sessions.lock().unwrap();
    if *self.stopping.borrow() {
      return Err(OfferError::ShuttingDown);
    }
    while sessions.try_join_next().is_some() {}
    let stopping = self.stopping.subscribe();
    sessions.spawn(async move {
      let _slot = permit;
      if let Err(error) = session::run(peer, source, offer.agent_id, stopping).await {
        eprintln!("ctream-browser: session closed: {error}");
      }
    });
    Ok(answer)
  }

  pub async fn shutdown(&self) {
    self.stopping.send_replace(true);
    let mut sessions = std::mem::take(&mut *self.sessions.lock().unwrap());
    while sessions.join_next().await.is_some() {}
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::Value;

  #[test]
  fn a_share_grants_only_its_exact_source_and_access() {
    let vector: Value =
      serde_json::from_str(include_str!("../tests/signaling-vector.json")).unwrap();
    let mut offer: Offer = serde_json::from_value(vector["offer"].clone()).unwrap();
    let key = PairingKey::from_hex(vector["token_hex"].as_str().unwrap()).unwrap();
    let gateway = Gateway::new(
      "ctream-agent".into(),
      key,
      vec![Share {
        target: Target::X11(0),
        window: offer.window_id.clone(),
        access: Access::View,
      }],
    )
    .unwrap();
    assert!(matches!(gateway.source(&offer), Err(OfferError::Forbidden)));
    offer.access = Access::View;
    assert!(!gateway.source(&offer).unwrap().allow_control);
    offer.target = ":1".into();
    assert!(matches!(gateway.source(&offer), Err(OfferError::Forbidden)));
    offer.target = ":0".into();
    offer.window_id = None;
    assert!(matches!(gateway.source(&offer), Err(OfferError::Forbidden)));
  }
}
