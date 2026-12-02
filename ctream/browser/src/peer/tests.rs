use super::*;
use bytes::Bytes;
use webrtc::{
  data_channel::{
    RTCDataChannel, data_channel_init::RTCDataChannelInit, data_channel_message::DataChannelMessage,
  },
  media::Sample,
  peer_connection::sdp::session_description::RTCSessionDescription,
};

pub(crate) async fn caller() -> Arc<RTCPeerConnection> {
  let mut settings = SettingEngine::default();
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

pub(crate) async fn connect(pc: &RTCPeerConnection) -> Peer {
  let (answer, host) = accept(&offer(pc).await).await.unwrap();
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

pub(crate) fn messages(dc: &RTCDataChannel) -> mpsc::Receiver<DataChannelMessage> {
  let (tx, rx) = mpsc::channel(8);
  dc.on_message(Box::new(move |msg| {
    tx.try_send(msg).unwrap();
    Box::pin(async {})
  }));
  rx
}

#[tokio::test]
async fn loopback_exchanges_video_feedback_commands_events_and_png_chunks() {
  let caller = caller().await;
  let control = caller
    .create_data_channel("ctream.control", None)
    .await
    .unwrap();
  let events = caller
    .create_data_channel("ctream.events", None)
    .await
    .unwrap();
  let bulk = caller
    .create_data_channel("ctream.bulk", None)
    .await
    .unwrap();
  let (mut replies, mut overlay, mut png) =
    (messages(&control), messages(&events), messages(&bulk));
  let (tracks, mut incoming) = mpsc::channel(1);
  caller.on_track(Box::new(move |track, _, _| {
    tracks.try_send(track).unwrap();
    Box::pin(async {})
  }));
  let mut host = connect(&caller).await;
  let channels = host.ready().await.unwrap();
  timeout(Duration::from_secs(8), async {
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
}

#[tokio::test]
async fn invalid_channel_never_reaches_ready() {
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
  let mut host = connect(&caller).await;
  assert_eq!(
    host.ready().await.err().unwrap().kind(),
    io::ErrorKind::ConnectionAborted
  );
  host.close().await;
  caller.close().await.unwrap();
}
