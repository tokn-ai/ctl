//! One Linux audio driver per agent channel. Audio never enters the control stream.
use crate::protocol::AudioRequest;
use ctream_driver::audio::{AudioDriver, Microphone, Recording};
use ctream_proto::{
  AudioStarted,
  audio::{FRAME_BYTES, SAMPLE_RATE},
};
use std::{future::Future, io, os::fd::AsFd, time::Duration};
use tokio::{
  io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
  signal::unix::{SignalKind, signal},
};

// At most 20 ms of buffered stereo samples per read.
const PCM_BLOCK_BYTES: usize = SAMPLE_RATE as usize / 50 * FRAME_BYTES;

/// Serve one stdio request with the host's selected audio driver.
pub fn run(driver: &impl AudioDriver, request: AudioRequest) -> io::Result<()> {
  let runtime = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()?;
  let result = runtime.block_on(serve(driver, request));
  // Tokio's stdio adapter may have a blocking pipe read outstanding after the
  // other end of a duplex lane closes. This process owns just this one request.
  runtime.shutdown_background();
  match result {
    // The viewer can close between the disconnect check and the next PCM write.
    Err(error) if error.kind() == io::ErrorKind::BrokenPipe && disconnected(&io::stdout())? => {
      Ok(())
    }
    other => other,
  }
}

async fn serve(driver: &impl AudioDriver, request: AudioRequest) -> io::Result<()> {
  let mut term = signal(SignalKind::terminate())?;
  let mut hup = signal(SignalKind::hangup())?;
  let stop = async {
    tokio::select! {
      _ = term.recv() => Ok(()),
      _ = hup.recv() => Ok(()),
      result = pipe_closed(io::stdout()) => result,
    }
  };
  let mut output = tokio::io::stdout();
  match request {
    AudioRequest::Applications => {
      tokio::select! {
        result = stop => result,
        result = async {
          let apps = driver.applications().await?;
          output.write_all(&serde_json::to_vec(&apps)?).await?;
          output.flush().await
        } => result,
      }
    }
    AudioRequest::Capture(source) => {
      let stop = async {
        let mut byte = [0];
        let mut input = tokio::io::stdin();
        tokio::select! {
          result = stop => result,
          read = input.read(&mut byte) => match read? {
            0 => Ok(()),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected input on audio capture lane")),
          }
        }
      };
      tokio::pin!(stop);
      let mut capture = tokio::select! {
        result = &mut stop => return result,
        result = driver.capture(source) => result?,
      };
      let result = tokio::select! {
        result = stop => result,
        result = async {
          write_header(&mut output, None).await?;
          let mut buffer = [0; PCM_BLOCK_BYTES];
          loop {
            let count = capture.read(&mut buffer).await?;
            if count == 0 { return Ok(()); }
            output.write_all(&buffer[..count]).await?;
            output.flush().await?;
          }
        } => result,
      };
      result.and(capture.close().await)
    }
    AudioRequest::Microphone => microphone(driver, stop, &mut output).await,
  }
}

// Detect a disconnected peer even when the driver is idle or its FIFO is full.
// poll reports ERR/HUP without consuming pending PCM.
async fn pipe_closed(pipe: impl AsFd) -> io::Result<()> {
  while !disconnected(&pipe)? {
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
  Ok(())
}

fn disconnected(pipe: &impl AsFd) -> io::Result<bool> {
  use rustix::event::{PollFd, PollFlags, Timespec, poll};
  let mut fds = [PollFd::new(pipe, PollFlags::empty())];
  match poll(&mut fds, Some(&Timespec::default())) {
    Ok(count) => Ok(count != 0),
    Err(rustix::io::Errno::INTR) => Ok(false),
    Err(error) => Err(error.into()),
  }
}

async fn write_header(
  output: &mut (impl AsyncWrite + Unpin),
  name: Option<&str>,
) -> io::Result<()> {
  let mut header = serde_json::to_vec(&AudioStarted::new(name.map(str::to_owned)))?;
  header.push(b'\n');
  output.write_all(&header).await?;
  output.flush().await
}

async fn microphone(
  driver: &impl AudioDriver,
  stop: impl Future<Output = io::Result<()>>,
  output: &mut (impl AsyncWrite + Unpin),
) -> io::Result<()> {
  let mut input = BufReader::new(tokio::io::stdin());
  let open = driver.microphone();
  tokio::pin!(open, stop);
  let mut device = tokio::select! {
    result = &mut stop => return result,
    driver = &mut open => driver?,
    initial = input.fill_buf() => {
      if initial?.is_empty() { return Ok(()); }
      tokio::select! {
        result = &mut stop => return result,
        driver = open => driver?,
      }
    }
  };
  let result = tokio::select! {
    result = stop => result,
    result = async {
      write_header(output, Some(device.source_name())).await?;
      feed_microphone(&mut input, async |pcm| {
        let write = device.write_all(pcm);
        tokio::pin!(write);
        tokio::select! {
          biased;
          result = &mut write => result,
          ended = pipe_closed(io::stdin()) => {
            ended?;
            // Allow a final complete frame to drain on normal EOF. A host app
            // may have left the virtual microphone open without reading it.
            tokio::time::timeout(Duration::from_secs(1), write).await?
          }
        }
      }).await
    } => result,
  };
  result.and(device.close().await)
}

async fn feed_microphone(
  input: &mut (impl AsyncRead + Unpin),
  mut send: impl AsyncFnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
  let mut buffer = [0; PCM_BLOCK_BYTES];
  let mut saved = 0;
  loop {
    let count = input.read(&mut buffer[saved..]).await?;
    if count == 0 {
      return if saved == 0 {
        Ok(())
      } else {
        Err(io::Error::new(
          io::ErrorKind::UnexpectedEof,
          "incomplete stereo PCM frame",
        ))
      };
    }
    let size = saved + count;
    saved = size % FRAME_BYTES;
    let complete = size - saved;
    if complete > 0 {
      send(&buffer[..complete]).await?;
      buffer.copy_within(complete..size, 0);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn microphone_buffers_channel_fragments_and_reports_partial_frames() {
    for length in [8, 9] {
      let (mut input, mut source) = tokio::io::duplex(1);
      let producer = tokio::spawn(async move { source.write_all(&[0x7f; 9][..length]).await });
      let mut received = Vec::new();
      let result = feed_microphone(&mut input, async |pcm| {
        assert!(pcm.len().is_multiple_of(FRAME_BYTES));
        received.extend_from_slice(pcm);
        Ok(())
      })
      .await;
      producer.await.unwrap().unwrap();
      assert_eq!(received, [0x7f; 8]);
      if length == 8 {
        result.unwrap();
      } else {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
      }
    }
  }
}
