//! PulseAudio native protocol driver. Also works with a PipeWire Pulse server.
mod application;
mod microphone;
mod recording;

use ctream_driver::audio::AudioDriver;
use ctream_proto::{
  AudioApplication, AudioCaptureSource,
  audio::{CHANNELS, FRAME_BYTES, SAMPLE_RATE},
};
pub use microphone::VirtualMicrophone;
pub use recording::Capture;
use std::{io, process::Stdio, time::Duration};
use tokio::{
  io::AsyncReadExt,
  process::{Child, Command},
  sync::oneshot,
  time::timeout,
};

pub struct PulseAudio;

impl AudioDriver for PulseAudio {
  type Recording = Capture;
  type Microphone = VirtualMicrophone;

  async fn applications(&self) -> io::Result<Vec<AudioApplication>> {
    application::list().await
  }

  async fn capture(&self, source: AudioCaptureSource) -> io::Result<Capture> {
    match source {
      AudioCaptureSource::System => {
        let name = pactl(&["get-default-sink"]).await?;
        let monitor = application::default_monitor(name.trim()).await?;
        let mut child = recorder(&monitor, None).await?;
        let reader = child.stdout.take().expect("piped recorder output");
        let (stop, closed) = oneshot::channel();
        let worker = tokio::spawn(async move {
          tokio::select! {
            result = child.wait() => exited(result?),
            _ = closed => stop_recorder(&mut child).await,
          }
        });
        Ok(Capture {
          reader: Box::new(reader),
          stop: Some(stop),
          worker: Some(worker),
        })
      }
      AudioCaptureSource::Application { process_id } => application::open(process_id).await,
    }
  }

  async fn microphone(&self) -> io::Result<VirtualMicrophone> {
    microphone::open().await
  }
}

async fn pactl(args: &[&str]) -> io::Result<String> {
  let result = timeout(
    Duration::from_secs(5),
    Command::new("pactl")
      .args(args)
      .env("LC_ALL", "C")
      .kill_on_drop(true)
      .output(),
  )
  .await?
  .map_err(|e| io::Error::new(e.kind(), format!("could not run pactl: {e}")))?;
  if !result.status.success() {
    return Err(io::Error::other(format!(
      "pactl failed: {}",
      String::from_utf8_lossy(&result.stderr).trim()
    )));
  }
  String::from_utf8(result.stdout).map_err(io::Error::other)
}

async fn recorder(monitor: &str, sink_input: Option<u32>) -> io::Result<Child> {
  let mut command = Command::new("python3");
  command
    .args(["-I", "-c", include_str!("monitor.py"), monitor])
    .arg(SAMPLE_RATE.to_string())
    .arg(CHANNELS.to_string())
    .arg((SAMPLE_RATE as usize / 50 * FRAME_BYTES).to_string())
    .arg(std::process::id().to_string());
  if let Some(index) = sink_input {
    command.arg(index.to_string());
  }
  let mut child = command
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .map_err(|e| {
      io::Error::new(
        e.kind(),
        format!("could not start Python 3 audio monitor: {e}"),
      )
    })?;
  let stdout = child.stdout.as_mut().expect("piped recorder output");
  let ready = timeout(Duration::from_secs(5), stdout.read_u8())
    .await?
    .map_err(|e| io::Error::new(e.kind(), format!("PulseAudio monitor failed to open: {e}")))?;
  if ready != 1 {
    return Err(io::Error::other(
      "invalid PulseAudio monitor acknowledgement",
    ));
  }
  Ok(child)
}

async fn stop_recorder(child: &mut Child) -> io::Result<()> {
  if child.try_wait()?.is_none() {
    child.kill().await?;
  }
  Ok(())
}

fn exited(status: std::process::ExitStatus) -> io::Result<()> {
  if status.success() {
    Ok(())
  } else {
    Err(io::Error::other(format!(
      "PulseAudio monitor exited with {status}"
    )))
  }
}
