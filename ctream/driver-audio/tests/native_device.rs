//! Run with `cargo test -p ctream-driver-audio --features native-device --test native_device -- --ignored`.
//! Point `PULSE_SERVER` at a private Unix socket, load a
//! `module-null-sink sink_name=ctream_test channels=2 rate=48000` and select
//! `PULSE_SINK=ctream_test PULSE_SOURCE=ctream_test.monitor`.
#![cfg(all(target_os = "linux", feature = "native-device"))]

use ctream_driver_audio::device::{Microphone, Playback};
use ctream_proto::audio::{FRAME_BYTES, SAMPLE_RATE};
use std::{
  env,
  f64::consts::TAU,
  io::{self, Read, Write},
  process::Command,
  sync::mpsc,
  thread,
  time::Duration,
};

const FREQUENCIES: [u32; 2] = [1_000, 1_600];
// At 48 kHz a 20 ms block contains whole periods of each tone.
const FRAMES: usize = SAMPLE_RATE as usize / 50;

fn phase(hz: u32, frame: usize) -> f64 {
  TAU * f64::from(hz) * frame as f64 / f64::from(SAMPLE_RATE)
}

fn tone(hz: u32) -> Vec<u8> {
  (0..FRAMES)
    .flat_map(|i| {
      let [lo, hi] = ((phase(hz, i).sin() * 6_000.0) as i16).to_le_bytes();
      [lo, hi, lo, hi]
    })
    .collect()
}

#[track_caller]
fn expect_mix(mic: &mut Microphone, mut outputs: [Option<&mut Playback>; 2], tones: &[Vec<u8>; 2]) {
  let selected = outputs.each_ref().map(Option::is_some);
  let mut input = vec![0; FRAMES * FRAME_BYTES];
  let mut matches = 0;
  let mut levels = [0.0; 2];
  for _ in 0..200 {
    for (player, tone) in outputs.iter_mut().zip(tones) {
      if let Some(player) = player {
        player.write_all(tone).unwrap();
      }
    }
    mic.read_exact(&mut input).unwrap();
    let mut spectrum = [(0.0, 0.0); 2];
    let mut peak = 0.0_f64;
    for (i, frame) in input.as_chunks::<FRAME_BYTES>().0.iter().enumerate() {
      assert_eq!(frame[..2], frame[2..], "expected a duplicated mono input");
      let sample = f64::from(i16::from_le_bytes([frame[0], frame[1]]));
      peak = peak.max(sample.abs());
      for (hz, (sine, cosine)) in FREQUENCIES.into_iter().zip(&mut spectrum) {
        let (s, c) = phase(hz, i).sin_cos();
        *sine += sample * s;
        *cosine += sample * c;
      }
    }
    levels = spectrum.map(|(s, c)| 2.0 * s.hypot(c) / FRAMES as f64);
    let mut expected = selected.contains(&true) || peak < 10.0;
    for (level, active) in levels.into_iter().zip(selected) {
      expected &= if active { level > 900.0 } else { level < 120.0 };
    }
    if expected {
      matches += 1;
      if matches == 3 {
        return;
      }
    } else {
      matches = 0;
    }
  }
  panic!("expected playback selection {selected:?}, last tone amplitudes {levels:?}");
}

#[test]
#[ignore = "requires a private PulseAudio server with the ctream_test null sink"]
fn preview_mixes_and_stops_independent_playback_streams() {
  // The optional second null sink is used by the host isolation fixture.
  let server = env::var("PULSE_SERVER").expect("set PULSE_SERVER to the private test socket");
  assert!(server.starts_with("unix:"));
  assert_eq!(env::var("PULSE_SINK").unwrap(), "ctream_test");
  assert_eq!(env::var("PULSE_SOURCE").unwrap(), "ctream_test.monitor");
  for (kind, primary, other) in [
    ("sinks", "ctream_test", "other"),
    ("sources", "ctream_test.monitor", "other.monitor"),
  ] {
    let result = Command::new("pactl")
      .args(["list", "short", kind])
      .output()
      .unwrap();
    assert!(result.status.success());
    let output = std::str::from_utf8(&result.stdout).unwrap();
    let mut names = Vec::new();
    for line in output.lines() {
      let fields: Vec<_> = line.split('\t').collect();
      assert_eq!(fields[2], "module-null-sink.c", "expected a virtual device");
      names.push(fields[1]);
    }
    names.sort_unstable();
    assert!(
      names == [primary] || names == [primary, other],
      "unexpected {kind}: {names:?}"
    );
  }

  let tones = FREQUENCIES.map(tone);
  let mut first = Playback::open().unwrap();
  let mut second = Playback::open().unwrap();
  let mut mic = Microphone::open().unwrap();
  let stop_first = first.stop_handle();
  let stop_second = second.stop_handle();
  let stop_mic = mic.stop_handle();
  let (done, wait) = mpsc::channel();
  thread::scope(|scope| {
    scope.spawn(move || {
      let _ = wait.recv_timeout(Duration::from_secs(15));
      stop_first();
      stop_second();
      stop_mic();
    });
    expect_mix(&mut mic, [Some(&mut first), Some(&mut second)], &tones);

    let deselect = first.stop_handle();
    deselect();
    assert_eq!(
      first.write(&tones[0]).unwrap_err().kind(),
      io::ErrorKind::BrokenPipe
    );
    drop(first);
    expect_mix(&mut mic, [None, Some(&mut second)], &tones);

    drop(second);
    expect_mix(&mut mic, [None, None], &tones);
    done.send(()).unwrap();
  });
  assert_eq!(
    mic.read(&mut [0; FRAME_BYTES]).unwrap_err().kind(),
    io::ErrorKind::BrokenPipe
  );
}
