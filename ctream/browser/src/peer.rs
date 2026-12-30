//! One authenticated browser offer owns one ICE/DTLS connection, video track, and SCTP association.
mod channels;
mod offer;
mod socket;

#[cfg(test)]
pub(crate) mod tests;

use std::{io, sync::Arc, time::Duration};
use tokio::{
  sync::{mpsc, watch},
  task::JoinHandle,
  time::timeout,
};
use webrtc::{
  api::{
    APIBuilder, interceptor_registry::register_default_interceptors, media_engine::MediaEngine,
    setting_engine::SettingEngine,
  },
  ice::mdns::MulticastDnsMode,
  interceptor::registry::Registry,
  peer_connection::{
    RTCPeerConnection, configuration::RTCConfiguration,
    peer_connection_state::RTCPeerConnectionState as State,
  },
  rtcp::payload_feedbacks::{
    full_intra_request::FullIntraRequest, picture_loss_indication::PictureLossIndication,
  },
  rtp_transceiver::{
    RTCRtpTransceiverInit, rtp_codec::RTPCodecType,
    rtp_transceiver_direction::RTCRtpTransceiverDirection,
  },
  track::track_local::track_local_static_sample::TrackLocalStaticSample,
};

pub use channels::Channels;
pub(crate) use socket::MediaSocket;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Peer {
  pc: Option<Arc<RTCPeerConnection>>,
  terminate: watch::Sender<bool>,
  state: watch::Receiver<State>,
  opened: channels::Opened,
  feedback: Option<JoinHandle<()>>,
  pub closed: watch::Receiver<bool>,
  pub requests: mpsc::Receiver<String>,
  pub video: Arc<TrackLocalStaticSample>,
  pub keyframes: watch::Receiver<u64>,
}

fn ice_settings(mdns: MulticastDnsMode) -> io::Result<SettingEngine> {
  // Workspace builds can enable both Rustls providers. Keep WebRTC's ring
  // default unless the embedding process already chose a provider.
  if rustls::crypto::CryptoProvider::get_default().is_none() {
    let _ = rustls::crypto::ring::default_provider().install_default();
  }
  let mut settings = SettingEngine::default();
  settings.set_include_loopback_candidate(true);
  settings.set_ice_multicast_dns_mode(mdns);
  // A link-local IPv6 candidate needs a scope ID that host SDP cannot convey.
  settings.set_ip_filter(Box::new(
    |ip| !matches!(ip, std::net::IpAddr::V6(ip) if ip.is_unicast_link_local()),
  ));
  #[cfg(windows)]
  settings.set_vnet(Some(Arc::new(socket::windows_interfaces()?)));
  Ok(settings)
}

pub async fn accept(offer_sdp: &str, media_socket: &MediaSocket) -> io::Result<(String, Peer)> {
  let (description, codec) = offer::parse(offer_sdp)?;
  let mut media = MediaEngine::default();
  media
    .register_codec(codec.clone(), RTPCodecType::Video)
    .map_err(io::Error::other)?;
  let interceptors =
    register_default_interceptors(Registry::new(), &mut media).map_err(io::Error::other)?;
  // Browsers may conceal their own LAN addresses using mDNS, including on plain HTTP.
  let mut settings = ice_settings(MulticastDnsMode::QueryOnly)?;
  media_socket.configure(&mut settings)?;
  let api = APIBuilder::new()
    .with_media_engine(media)
    .with_interceptor_registry(interceptors)
    .with_setting_engine(settings)
    .build();
  let pc = Arc::new(
    api
      .new_peer_connection(RTCConfiguration::default())
      .await
      .map_err(io::Error::other)?,
  );
  let (terminate, closed) = watch::channel(false);
  let (state_tx, state) = watch::channel(State::New);
  let end = terminate.clone();
  pc.on_peer_connection_state_change(Box::new(move |state| {
    state_tx.send_replace(state);
    if matches!(state, State::Disconnected | State::Failed | State::Closed) {
      end.send_replace(true);
    }
    Box::pin(async {})
  }));
  let (request_tx, requests) = mpsc::channel(64);
  let opened = channels::listen(&pc, request_tx, terminate.clone());
  let (refresh, keyframes) = watch::channel(0u64);
  let video = Arc::new(TrackLocalStaticSample::new(
    codec.capability.clone(),
    "screen".into(),
    "ctream".into(),
  ));
  let mut peer = Peer {
    pc: Some(pc.clone()),
    terminate,
    state,
    opened,
    feedback: None,
    closed,
    requests,
    video,
    keyframes,
  };
  let answer = timeout(HANDSHAKE_TIMEOUT, async {
    let video = pc
      .add_transceiver_from_track(
        peer.video.clone(),
        Some(RTCRtpTransceiverInit {
          direction: RTCRtpTransceiverDirection::Sendonly,
          send_encodings: vec![],
        }),
      )
      .await
      .map_err(io::Error::other)?;
    video
      .set_codec_preferences(vec![codec])
      .await
      .map_err(io::Error::other)?;
    pc.set_remote_description(description)
      .await
      .map_err(io::Error::other)?;
    let answer = pc.create_answer(None).await.map_err(io::Error::other)?;
    let mut gathered = pc.gathering_complete_promise().await;
    pc.set_local_description(answer)
      .await
      .map_err(io::Error::other)?;
    gathered.recv().await;
    let answer = pc
      .local_description()
      .await
      .ok_or_else(|| io::Error::other("missing WebRTC answer"))?;
    if !answer
      .sdp
      .lines()
      .any(|line| line.starts_with("a=candidate:"))
    {
      return Err(io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "no ICE host candidates",
      ));
    }
    let sender = video.sender().await;
    peer.feedback = Some(tokio::spawn(async move {
      while let Ok((packets, _)) = sender.read_rtcp().await {
        if packets
          .iter()
          .any(|p| p.as_any().is::<PictureLossIndication>() || p.as_any().is::<FullIntraRequest>())
        {
          refresh.send_modify(|n| *n = n.wrapping_add(1));
        }
      }
    }));
    Ok::<_, io::Error>(answer.sdp)
  })
  .await
  .map_err(io::Error::from)
  .and_then(|answer| answer);
  match answer {
    Ok(sdp) => Ok((sdp, peer)),
    Err(e) => {
      peer.close().await;
      Err(e)
    }
  }
}

impl Peer {
  pub async fn ready(&mut self) -> io::Result<Channels> {
    let mut closed = self.closed.clone();
    let ready = async {
      self
        .state
        .wait_for(|state| *state == State::Connected)
        .await
        .map_err(io::Error::other)?;
      self.opened.ready().await
    };
    tokio::select! {
      biased;
      _ = closed.wait_for(|ended| *ended) => Err(channels::closed_error()),
      result = timeout(HANDSHAKE_TIMEOUT, ready) => result?,
    }
  }

  pub async fn close(&mut self) {
    self.terminate.send_replace(true);
    if let Some(task) = self.feedback.take() {
      task.abort();
      let _ = task.await;
    }
    if let Some(pc) = self.pc.as_ref() {
      let _ = pc.close().await;
      self.pc = None;
    }
  }
}

impl Drop for Peer {
  fn drop(&mut self) {
    self.terminate.send_replace(true);
    if let Some(task) = self.feedback.take() {
      task.abort();
    }
    if let (Some(pc), Ok(runtime)) = (self.pc.take(), tokio::runtime::Handle::try_current()) {
      runtime.spawn(async move {
        let _ = pc.close().await;
      });
    }
  }
}
