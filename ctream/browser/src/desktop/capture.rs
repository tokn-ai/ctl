use super::{Screenshot, Source};
use ctream_driver::Frame;
use ctream_driver_codec::raw::{pixel_count, ppm_dimensions};
use ctream_proto::{
  CAPTURE_STARTED_LIMIT, CaptureFormat, CaptureStarted, ORIGINAL_SCREENSHOT_VERSION,
};
use std::{
  io::{self, Write},
  process::Stdio,
  sync::Arc,
  time::Duration,
};
use tokio::{
  io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, BufReader},
  process::Command,
  sync::{Semaphore, watch},
  time::timeout,
};

pub(super) type Picture = Option<Arc<Frame>>;
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_PNG: usize = 96 * 1024 * 1024;
static ORIGINALS: Semaphore = Semaphore::const_new(2);

impl Source {
  pub async fn original(&self) -> io::Result<Screenshot> {
    let permit = ORIGINALS
      .try_acquire()
      .map_err(|_| io::Error::other("native capture is busy"))?;
    let frame = timeout(CAPTURE_TIMEOUT, async {
      let mut child = self
        .command(ORIGINAL_SCREENSHOT_VERSION, "original-screenshot")?
        .spawn()?;
      let mut output = BufReader::new(child.stdout.take().expect("piped output"));
      let mut frame = Frame::default();
      read_frame(&mut output, CaptureFormat::Ppm, &mut frame).await?;
      if !output.fill_buf().await?.is_empty() || !child.wait().await?.success() {
        return Err(io::Error::other("native screenshot did not complete"));
      }
      Ok(frame)
    })
    .await??;
    tokio::task::spawn_blocking(move || {
      let mut png = LimitedPng(Vec::new());
      let (width, height) = ctream_client::sdk::write_png(&frame, &mut png)?;
      Ok(Screenshot {
        width,
        height,
        png: png.0,
        _permit: permit,
      })
    })
    .await?
  }

  pub(super) async fn frames(&self, latest: watch::Sender<Picture>) -> io::Result<()> {
    let mut agent = Command::from(self.local().command(&self.agent)?)
      .args(self.selection().capture_driver_arguments("auto")?)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .kill_on_drop(true)
      .spawn()?;
    // The agent owns capture until its stdin closes or its connection disappears.
    let mut output = BufReader::new(agent.stdout.take().expect("piped output"));
    let (format, first) = timeout(CAPTURE_TIMEOUT, async {
      let mut header = Vec::new();
      read_line(&mut output, CAPTURE_STARTED_LIMIT, &mut header).await?;
      let started: CaptureStarted = serde_json::from_slice(&header)?;
      if started.driver == "auto" || !ctream_proto::valid_capture_driver(&started.driver) {
        return Err(io::Error::other(
          "agent reported an unexpected capture driver",
        ));
      }
      let mut first = Frame::default();
      read_frame(&mut output, started.format, &mut first).await?;
      Ok::<_, io::Error>((started.format, first))
    })
    .await??;
    let mut frame = first;
    loop {
      frame = latest
        .send_replace(Some(Arc::new(frame)))
        .and_then(Arc::into_inner)
        .unwrap_or_default();
      read_frame(&mut output, format, &mut frame).await?;
    }
  }
}

async fn read_line(
  reader: &mut (impl AsyncBufRead + Unpin),
  limit: usize,
  dest: &mut Vec<u8>,
) -> io::Result<()> {
  let n = (&mut *reader)
    .take(limit as u64)
    .read_until(b'\n', dest)
    .await?;
  if n == 0 || dest.last() != Some(&b'\n') {
    return Err(io::Error::other("invalid or incomplete capture header"));
  }
  Ok(())
}

async fn read_frame(
  reader: &mut (impl AsyncBufRead + Unpin),
  format: CaptureFormat,
  frame: &mut Frame,
) -> io::Result<()> {
  let size = match format {
    CaptureFormat::FixedRgb { size } => size,
    CaptureFormat::Ppm => {
      let mut header = Vec::with_capacity(64);
      for _ in 0..3 {
        read_line(reader, 64, &mut header).await?;
      }
      ppm_dimensions(&mut header.as_slice())?
    }
  };
  frame.pixels.resize(pixel_count(size)? * 3, 0);
  reader.read_exact(&mut frame.pixels).await?;
  frame.size = size;
  Ok(())
}

struct LimitedPng(Vec<u8>);

impl Write for LimitedPng {
  fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
    if bytes.len() > MAX_PNG - self.0.len() {
      return Err(io::Error::other("native PNG exceeds 96 MiB"));
    }
    self.0.extend_from_slice(bytes);
    Ok(bytes.len())
  }

  fn flush(&mut self) -> io::Result<()> {
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn reads_only_one_native_frame_and_rejects_oversize_before_allocation() {
    let mut frames = &b"P6\n2 1\n255\nabcdefP6\n65536 65536\n255\n"[..];
    let mut frame = Frame::default();
    read_frame(&mut frames, CaptureFormat::Ppm, &mut frame)
      .await
      .unwrap();
    assert_eq!(frame.pixels, b"abcdef");
    assert_eq!(frame.size, [2, 1]);
    assert!(
      read_frame(&mut frames, CaptureFormat::Ppm, &mut frame)
        .await
        .is_err()
    );
    assert_eq!(frame.pixels.len(), 6);
  }
}
