//! A dedicated FIFO carries microphone PCM; closing a separate lifeline removes the source.
use ctream_driver::audio::Microphone;
use ctream_proto::audio::{CHANNELS, SAMPLE_RATE};
use std::{io, process::Stdio, time::Duration};
use tokio::{
  io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
  net::unix::pipe::{OpenOptions, Sender},
  process::{Child, Command},
  time::timeout,
};
use uuid::Uuid;

pub struct VirtualMicrophone {
  name: String,
  writer: Option<Sender>,
  guardian: Child,
}

impl Microphone for VirtualMicrophone {
  fn source_name(&self) -> &str {
    &self.name
  }

  async fn write_all(&mut self, pcm: &[u8]) -> io::Result<()> {
    self
      .writer
      .as_mut()
      .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "microphone closed"))?
      .write_all(pcm)
      .await
  }

  async fn close(&mut self) -> io::Result<()> {
    self.writer.take();
    self.guardian.stdin.take();
    let status = self.guardian.wait().await?;
    if !status.success() {
      return Err(io::Error::other(format!(
        "microphone cleanup exited with {status}"
      )));
    }
    Ok(())
  }
}

pub(super) async fn open() -> io::Result<VirtualMicrophone> {
  let name = format!("ctream_mic_{}", Uuid::new_v4().simple());
  // The guardian must outlive our process long enough to unload its module.
  // Its stdin is a lifeline, so a stalled PCM consumer cannot delay cleanup.
  let mut guardian = Command::new("sh")
    .args([
      "-c",
      include_str!("microphone.sh"),
      "ctream-microphone",
      &name,
    ])
    .arg(SAMPLE_RATE.to_string())
    .arg(CHANNELS.to_string())
    .env("LC_ALL", "C")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(false)
    .spawn()?;
  let mut output = BufReader::new(guardian.stdout.take().expect("piped guardian output"));
  let mut fifo = String::new();
  timeout(Duration::from_secs(10), output.read_line(&mut fifo)).await??;
  if fifo.trim().is_empty() {
    let status = guardian.wait().await?;
    return Err(io::Error::other(format!(
      "could not create PulseAudio virtual microphone ({status})"
    )));
  }
  let writer = OpenOptions::new().open_sender(fifo.trim())?;
  Ok(VirtualMicrophone {
    name,
    writer: Some(writer),
    guardian,
  })
}
