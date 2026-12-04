use super::*;
use crate::MediaFamily;
use bytes::Bytes;
use std::net::{IpAddr, Ipv6Addr, UdpSocket};
use webrtc::{
  data_channel::{
    RTCDataChannel, data_channel_init::RTCDataChannelInit, data_channel_message::DataChannelMessage,
  },
  ice::{
    candidate::{Candidate, candidate_base::unmarshal_candidate},
    network_type::NetworkType,
  },
  media::Sample,
  peer_connection::sdp::session_description::RTCSessionDescription,
};

pub(crate) async fn caller() -> Arc<RTCPeerConnection> {
  caller_with_networks(vec![NetworkType::Udp4, NetworkType::Udp6]).await
}

async fn caller_with_networks(networks: Vec<NetworkType>) -> Arc<RTCPeerConnection> {
  let mut settings = SettingEngine::default();
  settings.set_network_types(networks);
  settings.set_include_loopback_candidate(true);
  settings.set_ice_multicast_dns_mode(MulticastDnsMode::Disabled);
  let mut media = MediaEngine::default();
  media.register_default_codecs().unwrap();
  let pc = APIBuilder::new()
    .with_setting_engine(settings)
    .with_media_engine(media)
    .build()
    .new_peer_connection(RTCConfiguration::default())
    .await
    .unwrap();
  pc.add_transceiver_from_kind(
    RTPCodecType::Video,
    Some(RTCRtpTransceiverInit {
      direction: RTCRtpTransceiverDirection::Recvonly,
      send_encodings: vec![],
    }),
  )
  .await
  .unwrap();
  Arc::new(pc)
}

async fn offer(pc: &RTCPeerConnection) -> String {
  let mut gathered = pc.gathering_complete_promise().await;
  pc.set_local_description(pc.create_offer(None).await.unwrap())
    .await
    .unwrap();
  gathered.recv().await;
  pc.local_description().await.unwrap().sdp
}

pub(crate) async fn connect(pc: &RTCPeerConnection, socket: &MediaSocket) -> Peer {
  let (answer, host) = accept(&offer(pc).await, socket).await.unwrap();
  assert!(answer.lines().any(|l| l == "a=sendonly"));
  let answer = RTCSessionDescription::answer(answer).unwrap();
  let session = answer.unmarshal().unwrap();
  let video = session
    .media_descriptions
    .iter()
    .find(|m| m.media_name.media == "video")
    .unwrap();
  assert_eq!(video.media_name.formats.len(), 1);
  let codec = session
    .get_codec_for_payload_type(video.media_name.formats[0].parse().unwrap())
    .unwrap();
  assert_eq!(codec.name.to_ascii_lowercase(), "h264");
  assert!(codec.rtcp_feedback.iter().any(|fb| fb == "nack pli"));
  pc.set_remote_description(answer).await.unwrap();
  host
}

async fn check_answer_candidates(pc: &RTCPeerConnection, network: NetworkType, port: u16) {
  let answer = pc.remote_description().await.unwrap();
  let mut candidates = answer
    .sdp
    .lines()
    .filter_map(|line| line.strip_prefix("a=candidate:"))
    .peekable();
  assert!(
    candidates.peek().is_some(),
    "gateway must advertise a media candidate"
  );
  for candidate in candidates {
    let candidate = unmarshal_candidate(candidate).unwrap();
    assert_eq!(candidate.network_type(), network);
    let address = candidate.address().parse::<IpAddr>().unwrap();
    assert!(!address.is_unspecified());
    assert_eq!(candidate.port(), port);
  }
}

pub(crate) async fn open_channels(pc: &RTCPeerConnection) -> [Arc<RTCDataChannel>; 3] {
  [
    pc.create_data_channel("ctream.control", None)
      .await
      .unwrap(),
    pc.create_data_channel("ctream.events", None).await.unwrap(),
    pc.create_data_channel("ctream.bulk", None).await.unwrap(),
  ]
}

pub(crate) fn messages(dc: &RTCDataChannel) -> mpsc::Receiver<DataChannelMessage> {
  let (tx, rx) = mpsc::channel(8);
  dc.on_message(Box::new(move |msg| {
    tx.try_send(msg).unwrap();
    Box::pin(async {})
  }));
  rx
}

#[tokio::test]
async fn shared_udp_port_isolates_peers_and_keeps_streaming_after_one_leaves() {
  let socket = MediaSocket::bind(MediaFamily::Ipv4).await.unwrap();
  let first = caller_with_networks(vec![NetworkType::Udp4]).await;
  let [first_control, _first_events, _first_bulk] = open_channels(&first).await;
  let mut first_replies = messages(&first_control);
  let caller = caller().await;
  let [control, events, bulk] = open_channels(&caller).await;
  let (mut replies, mut overlay, mut png) =
    (messages(&control), messages(&events), messages(&bulk));
  let (tracks, mut incoming) = mpsc::channel(1);
  caller.on_track(Box::new(move |track, _, _| {
    tracks.try_send(track).unwrap();
    Box::pin(async {})
  }));
  let (mut first_host, mut host) =
    tokio::join!(connect(&first, &socket), connect(&caller, &socket));
  assert_ne!(socket.port(), 0);
  check_answer_candidates(&first, NetworkType::Udp4, socket.port()).await;
  check_answer_candidates(&caller, NetworkType::Udp4, socket.port()).await;
  let (first_channels, channels) = tokio::try_join!(first_host.ready(), host.ready()).unwrap();
  timeout(Duration::from_secs(15), async {
    first_control.send_text("first input").await.unwrap();
    control.send_text("second input").await.unwrap();
    assert_eq!(
      first_host.requests.recv().await.as_deref(),
      Some("first input")
    );
    assert_eq!(host.requests.recv().await.as_deref(), Some("second input"));
    first_channels
      .send_control("first result".into())
      .await
      .unwrap();
    channels.send_control("second result".into()).await.unwrap();
    assert_eq!(
      first_replies.recv().await.unwrap().data.as_ref(),
      b"first result"
    );
    assert_eq!(
      replies.recv().await.unwrap().data.as_ref(),
      b"second result"
    );
    first_host.close().await;
    first.close().await.unwrap();

    control.send_text("input").await.unwrap();
    assert_eq!(host.requests.recv().await.as_deref(), Some("input"));
    channels.send_control("result".into()).await.unwrap();
    channels.send_event("operation".into()).await.unwrap();
    channels.send_bulk_text("header".into()).await.unwrap();
    channels.send_bulk(vec![7; 16 * 1024]).await.unwrap();
    assert!(channels.send_bulk(vec![0; 16 * 1024 + 1]).await.is_err());
    for (received, expected) in [
      (replies.recv().await.unwrap(), "result"),
      (overlay.recv().await.unwrap(), "operation"),
      (png.recv().await.unwrap(), "header"),
    ] {
      assert!(received.is_string);
      assert_eq!(received.data.as_ref(), expected.as_bytes());
    }
    let chunk = png.recv().await.unwrap();
    assert!(!chunk.is_string);
    assert_eq!(chunk.data.as_ref(), vec![7; 16 * 1024]);
    // One Annex B NAL exercises RTP packetization without requiring a display or decoder.
    let nal = [0x65, 0x88, 0x84];
    host
      .video
      .write_sample(&Sample {
        data: Bytes::from([&[0, 0, 0, 1][..], &nal].concat()),
        duration: Duration::from_millis(67),
        ..Default::default()
      })
      .await
      .unwrap();
    let track = incoming.recv().await.unwrap();
    let (rtp, _) = track.read_rtp().await.unwrap();
    assert_eq!(rtp.payload.as_ref(), nal);
    caller
      .write_rtcp(&[Box::new(PictureLossIndication {
        sender_ssrc: 0,
        media_ssrc: rtp.header.ssrc,
      })])
      .await
      .unwrap();
    host.keyframes.changed().await.unwrap();
    events.close().await.unwrap();
    host.closed.wait_for(|done| *done).await.unwrap();
    assert!(channels.send_control("late".into()).await.is_err());
  })
  .await
  .unwrap();
  host.close().await;
  caller.close().await.unwrap();
  socket.close().await;
}

#[tokio::test]
async fn ipv6_gateway_exchanges_control_on_advertised_port() {
  if let Err(error) = UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)) {
    eprintln!("skipping IPv6 loopback test: could not bind [::1]: {error}");
    return;
  }
  let socket = MediaSocket::bind(MediaFamily::Ipv6).await.unwrap();
  let pc = caller_with_networks(vec![NetworkType::Udp6]).await;
  let [control, _events, _bulk] = open_channels(&pc).await;
  let mut replies = messages(&control);
  let mut host = connect(&pc, &socket).await;
  check_answer_candidates(&pc, NetworkType::Udp6, socket.port()).await;
  let channels = host.ready().await.unwrap();
  timeout(Duration::from_secs(8), async {
    control.send_text("ipv6 input").await.unwrap();
    assert_eq!(host.requests.recv().await.as_deref(), Some("ipv6 input"));
    channels.send_control("ipv6 reply".into()).await.unwrap();
    assert_eq!(replies.recv().await.unwrap().data.as_ref(), b"ipv6 reply");
  })
  .await
  .unwrap();
  host.close().await;
  pc.close().await.unwrap();
  socket.close().await;
}

#[tokio::test]
async fn invalid_channel_never_reaches_ready() {
  let socket = MediaSocket::bind(MediaFamily::Ipv4).await.unwrap();
  let caller = caller().await;
  caller
    .create_data_channel(
      "ctream.control",
      Some(RTCDataChannelInit {
        ordered: Some(false),
        ..Default::default()
      }),
    )
    .await
    .unwrap();
  let mut host = connect(&caller, &socket).await;
  assert_eq!(
    host.ready().await.err().unwrap().kind(),
    io::ErrorKind::ConnectionAborted
  );
  host.close().await;
  caller.close().await.unwrap();
  socket.close().await;
}
