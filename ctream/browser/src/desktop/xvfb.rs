//! Opt-in display integration. Run with CTREAM_TEST_X11 set to a disposable
//! Xvfb display and CTREAM_TEST_AGENT pointing at the matching ctream-agent.
use super::Source;
use crate::{
  peer::tests::{caller, connect, messages},
  session,
};
use ctream_proto::{Target, live::LiveEvent};
use serde_json::{Value, json};
use std::{env, process::Stdio, time::Duration};
use tokio::{
  io::AsyncWriteExt,
  process::Command,
  sync::{mpsc, watch},
  time::timeout,
};
use webrtc::{
  data_channel::{RTCDataChannel, data_channel_message::DataChannelMessage},
  rtp::{codecs::h264::H264Packet, packetizer::Depacketizer},
  track::track_remote::TrackRemote,
};

async fn request(
  control: &RTCDataChannel,
  replies: &mut mpsc::Receiver<DataChannelMessage>,
  id: u32,
  body: Value,
) -> Value {
  control
    .send_text(json!({"request_id":id,"request":body}).to_string())
    .await
    .unwrap();
  let msg = replies.recv().await.unwrap();
  assert!(msg.is_string);
  let reply: Value = serde_json::from_slice(&msg.data).unwrap();
  assert_eq!(reply["request_id"], id);
  reply
}

async fn decode_idr(track: &TrackRemote) {
  let mut decoder = H264Packet::default();
  let mut sample = Vec::new();
  loop {
    let packet = track.read_rtp().await.unwrap().0;
    sample.extend(decoder.depacketize(&packet.payload).unwrap());
    if packet.header.marker {
      if sample
        .windows(5)
        .any(|n| n[..4] == [0, 0, 0, 1] && n[4] & 31 == 5)
      {
        break;
      }
      sample.clear();
    }
  }
  let mut ffmpeg = Command::new("ffmpeg")
    .args([
      "-loglevel",
      "error",
      "-f",
      "h264",
      "-i",
      "pipe:0",
      "-frames:v",
      "1",
      "-f",
      "framecrc",
      "pipe:1",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
  ffmpeg
    .stdin
    .take()
    .unwrap()
    .write_all(&sample)
    .await
    .unwrap();
  let out = ffmpeg.wait_with_output().await.unwrap();
  assert!(out.status.success());
  assert!(
    String::from_utf8(out.stdout)
      .unwrap()
      .lines()
      .any(|s| s.starts_with("0,")),
    "FFmpeg did not decode a frame"
  );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated Linux Xvfb, xdotool, FFmpeg and ctream-agent"]
async fn desktop_over_webrtc() {
  let display = env::var("CTREAM_TEST_X11").expect("disposable X11 display");
  assert_eq!(env::var("DISPLAY").unwrap(), display);
  let source = Source {
    agent: env::var_os("CTREAM_TEST_AGENT")
      .expect("built ctream-agent")
      .into(),
    target: Target::parse(&display).unwrap(),
    window: None,
    allow_control: true,
  };
  let pc = caller().await;
  let control = pc
    .create_data_channel("ctream.control", None)
    .await
    .unwrap();
  let events = pc.create_data_channel("ctream.events", None).await.unwrap();
  let bulk = pc.create_data_channel("ctream.bulk", None).await.unwrap();
  let (mut replies, mut overlay, mut png) =
    (messages(&control), messages(&events), messages(&bulk));
  let (tracks, mut incoming) = mpsc::channel(1);
  pc.on_track(Box::new(move |track, _, _| {
    tracks.try_send(track).unwrap();
    Box::pin(async {})
  }));
  let host = connect(&pc).await;
  let (shutdown, stop) = watch::channel(false);
  let running = tokio::spawn(session::run(
    host,
    source.clone(),
    "browser.fixture".into(),
    stop,
  ));
  timeout(Duration::from_secs(45), async {
    let snapshot: Value = serde_json::from_slice(&overlay.recv().await.unwrap().data).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    let id = snapshot["self_id"].as_str().unwrap();
    let (mut observer, mut other) = source.attach("native.fixture").await.unwrap();
    let caps = request(
      &control,
      &mut replies,
      1,
      json!({"operation":"capabilities"}),
    )
    .await;
    assert_eq!(caps["result"]["input"], true);
    let turn = request(
      &control,
      &mut replies,
      2,
      json!({"operation":"acquire_turn","ttl_ms":15000}),
    )
    .await;
    let token = turn["result"]["turn_id"].as_str().unwrap();
    let busy = source
      .request(&mut other, json!({"operation":"acquire_turn"}))
      .await;
    assert_eq!(busy["code"], "busy");
    assert_eq!(busy["owner_id"], id);
    let geometry = Command::new("xdotool")
      .arg("getdisplaygeometry")
      .output()
      .await
      .unwrap();
    let geometry: Vec<u32> = std::str::from_utf8(&geometry.stdout)
      .unwrap()
      .split_ascii_whitespace()
      .map(|s| s.parse().unwrap())
      .collect();
    let action = request(
      &control,
      &mut replies,
      3,
      json!({"operation":"move","turn_id":token,"point":{"x":25,"y":37},"size":geometry}),
    )
    .await;
    assert_eq!(action["ok"], true, "{action}");
    let action_id = action["action_id"].as_str().expect("daemon receipt");
    loop {
      let event: Value = serde_json::from_slice(&overlay.recv().await.unwrap().data).unwrap();
      if event["type"] == "action" {
        assert_eq!(event["participant_id"], id);
        assert_eq!(event["action_id"], action_id);
        break;
      }
    }
    loop {
      if let LiveEvent::Action {
        participant_id,
        action_id: seen,
        ..
      } = observer.next_event().await.unwrap().unwrap().event
      {
        assert_eq!(participant_id, id);
        assert_eq!(seen.as_deref(), Some(action_id));
        break;
      }
    }
    let position = Command::new("xdotool")
      .args(["getmouselocation", "--shell"])
      .output()
      .await
      .unwrap();
    let position = std::str::from_utf8(&position.stdout).unwrap();
    assert!(
      position.lines().any(|s| s == "X=25") && position.lines().any(|s| s == "Y=37"),
      "{position}"
    );
    let release = request(
      &control,
      &mut replies,
      4,
      json!({"operation":"release_turn","turn_id":token}),
    )
    .await;
    assert_eq!(release["ok"], true);
    let captured = request(
      &control,
      &mut replies,
      5,
      json!({"operation":"original_screenshot","protocol":"1.0.8"}),
    )
    .await;
    assert_eq!(captured["ok"], true);
    let header: Value = serde_json::from_slice(&png.recv().await.unwrap().data).unwrap();
    assert_eq!(header["width"], geometry[0]);
    assert_eq!(header["height"], geometry[1]);
    let mut image = Vec::new();
    while image.len() < header["byte_length"].as_u64().unwrap() as usize {
      let chunk = png.recv().await.unwrap();
      assert!(!chunk.is_string);
      image.extend_from_slice(&chunk.data);
    }
    assert_eq!(image.len() as u64, header["byte_length"].as_u64().unwrap());
    assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
      u32::from_be_bytes(image[16..20].try_into().unwrap()),
      geometry[0]
    );
    assert_eq!(
      u32::from_be_bytes(image[20..24].try_into().unwrap()),
      geometry[1]
    );
    decode_idr(&incoming.recv().await.unwrap()).await;
    control.close().await.unwrap();
    loop {
      if let LiveEvent::Left { participant_id } =
        observer.next_event().await.unwrap().unwrap().event
        && participant_id == id
      {
        break;
      }
    }
    other.take().unwrap().close().await.unwrap();
  })
  .await
  .expect("real WebRTC desktop session timed out");
  shutdown.send_replace(true);
  timeout(Duration::from_secs(8), running)
    .await
    .unwrap()
    .unwrap()
    .unwrap();
  pc.close().await.unwrap();
}
