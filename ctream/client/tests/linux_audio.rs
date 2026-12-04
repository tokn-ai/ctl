//! Runs against a private PulseAudio null sink in docker/ctream/audio-session.sh.
#![cfg(target_os = "linux")]

use ctream_client::{Client, transport::Local};
use ctream_proto::{
  AudioCaptureSource, Target,
  audio::{FRAME_BYTES, SAMPLE_RATE},
};
use std::{
  env,
  f64::consts::TAU,
  io::{Read, Write},
  process::{Child, Command, Stdio},
  sync::mpsc,
  thread,
  time::Duration,
};

struct Process(Child);
impl Drop for Process {
  fn drop(&mut self) {
    let _ = self.0.kill();
    let _ = self.0.wait();
  }
}

fn tone(hz: u32) -> Vec<u8> {
  (0..SAMPLE_RATE / 10)
    .flat_map(|n| {
      let sample = ((TAU * f64::from(hz * n) / f64::from(SAMPLE_RATE)).sin() * 6_000.0) as i16;
      let [a, b] = sample.to_le_bytes();
      [a, b, a, b]
    })
    .collect()
}

fn player(hz: u32, application: Option<u32>) -> (Process, thread::JoinHandle<()>) {
  let mut command = Command::new("pacat");
  if let Some(pid) = application {
    command.arg(format!("--property=application.process.id={pid}"));
  }
  let mut process = command
    .args([
      "--playback",
      "--raw",
      "--device=ctream_test",
      "--channels=2",
      "--rate=48000",
      "--format=s16le",
      "--latency-msec=150",
    ])
    .stdin(Stdio::piped())
    .spawn()
    .unwrap();
  let mut pipe = process.stdin.take().unwrap();
  let worker = thread::spawn(move || {
    let pcm = tone(hz);
    while pipe.write_all(&pcm).is_ok() {}
  });
  (Process(process), worker)
}

fn amplitude(pcm: &[u8], hz: u32) -> f64 {
  let mut sin = 0.0;
  let mut cos = 0.0;
  for (i, frame) in pcm.as_chunks::<FRAME_BYTES>().0.iter().enumerate() {
    let sample = f64::from(i16::from_le_bytes([frame[0], frame[1]]));
    let phase = TAU * f64::from(hz) * i as f64 / f64::from(SAMPLE_RATE);
    sin += sample * phase.sin();
    cos += sample * phase.cos();
  }
  2.0 * sin.hypot(cos) / (pcm.len() / FRAME_BYTES) as f64
}

#[track_caller]
fn expect_audio(reader: &mut impl Read, wanted: &[u32], excluded: &[u32]) {
  let mut pcm = vec![0; SAMPLE_RATE as usize / 10 * FRAME_BYTES];
  let mut matched = 0;
  let mut peaks = vec![0.0_f64; wanted.len()];
  for _ in 0..80 {
    reader.read_exact(&mut pcm).unwrap();
    let mut present = true;
    for (&hz, peak) in wanted.iter().zip(&mut peaks) {
      let level = amplitude(&pcm, hz);
      *peak = peak.max(level);
      present &= level > 900.0;
    }
    if present && excluded.iter().all(|&hz| amplitude(&pcm, hz) < 120.0) {
      matched += 1;
      if matched == 3 {
        return;
      }
    } else {
      matched = 0;
    }
  }
  panic!("expected tones {wanted:?}, excluding {excluded:?}, observed peak amplitudes {peaks:?}");
}

fn wait_for(mut predicate: impl FnMut() -> bool) {
  for _ in 0..100 {
    if predicate() {
      return;
    }
    thread::sleep(Duration::from_millis(30));
  }
  panic!("audio server state did not converge");
}

fn has_source(name: &str) -> bool {
  let result = Command::new("pactl")
    .args(["list", "short", "sources"])
    .output()
    .unwrap();
  assert!(result.status.success());
  String::from_utf8(result.stdout)
    .unwrap()
    .lines()
    .any(|line| line.split('\t').nth(1) == Some(name))
}

#[test]
#[ignore = "requires the disposable Linux audio session"]
fn native_audio_lanes() {
  assert_eq!(env::var("CTREAM_TEST_AUDIO").as_deref(), Ok("private"));
  let agent = env::var_os("CTREAM_TEST_AGENT").unwrap().into();
  let session = Client::new(Local { agent }).session(Target::X11(0), None);
  let (one, one_writer) = player(400, None);
  let (two, two_writer) = player(900, None);
  let pid = one.0.id();
  wait_for(|| {
    let apps = session.audio_applications().unwrap();
    [pid, two.0.id()]
      .iter()
      .all(|id| apps.iter().any(|app| app.process_id == *id))
  });
  let mut system = session.audio_capture(AudioCaptureSource::System).unwrap();
  // There is exactly one recording stream on this private server. The server
  // must reject moving the monitor to a different device after a hot-unplug.
  let recordings = Command::new("pactl")
    .args(["list", "short", "source-outputs"])
    .output()
    .unwrap();
  let recordings = String::from_utf8(recordings.stdout).unwrap();
  let index = recordings.split_whitespace().next().unwrap();
  let moved = Command::new("pactl")
    .args(["move-source-output", index, "other.monitor"])
    .output()
    .unwrap();
  assert!(
    !moved.status.success(),
    "the capture must stay pinned to its monitor"
  );
  let mut app = session
    .audio_capture(AudioCaptureSource::Application { process_id: pid })
    .unwrap();
  let mut other_app = session
    .audio_capture(AudioCaptureSource::Application {
      process_id: two.0.id(),
    })
    .unwrap();
  expect_audio(&mut system, &[400, 900], &[]);
  expect_audio(&mut app, &[400], &[900]);
  expect_audio(&mut other_app, &[900], &[400]);
  drop(other_app);
  // This new tone proves the first capture is still live after deselecting its peer.
  let (third, third_writer) = player(1_200, Some(pid));
  expect_audio(&mut app, &[400, 1_200], &[900]);
  drop(third);
  third_writer.join().unwrap();
  expect_audio(&mut app, &[400], &[900, 1_200]);
  drop(app);
  expect_audio(&mut system, &[400, 900], &[]);
  drop(system);
  drop((one, two));
  one_writer.join().unwrap();
  two_writer.join().unwrap();

  let mut microphone = session.audio_microphone().unwrap();
  let name = microphone.source_name().to_owned();
  let mut second = session.audio_microphone().unwrap();
  let second_name = second.source_name().to_owned();
  assert_ne!(name, second_name);
  let recorder = Command::new("parec")
    .args([
      "--raw",
      "--format=s16le",
      "--rate=48000",
      "--channels=2",
      "--latency-msec=20",
      "--device",
      &name,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
  let mut recorder = Process(recorder);
  let (stop, shutdown) = mpsc::channel::<()>();
  let writer = thread::spawn(move || {
    let pcm = tone(700);
    loop {
      microphone.write_all(&pcm).unwrap();
      if shutdown.recv_timeout(Duration::from_millis(100)) != Err(mpsc::RecvTimeoutError::Timeout) {
        return;
      }
    }
  });
  expect_audio(recorder.0.stdout.as_mut().unwrap(), &[700], &[400, 900]);
  drop(stop);
  // Drain the final write while the microphone is closing.
  let mut output = recorder.0.stdout.take().unwrap();
  let drain = thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
  writer.join().unwrap();
  drop(recorder);
  drain.join().unwrap().unwrap();
  wait_for(|| !has_source(&name));
  assert!(has_source(&second_name));
  second.write_all(&[0; FRAME_BYTES]).unwrap();
  drop(second);
  wait_for(|| !has_source(&second_name));
}
