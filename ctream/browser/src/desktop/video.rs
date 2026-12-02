use super::{Source, capture::Picture};
use bytes::Bytes;
use ctream_client::transport::Local;
use std::{io, process::Stdio, sync::Arc, time::Duration};
use tokio::{
  io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
  process::{Child, Command},
  sync::watch,
  time::{Instant, MissedTickBehavior, interval},
};
use webrtc::{
  media::Sample, track::track_local::track_local_static_sample::TrackLocalStaticSample,
};

const FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 15);
const MAX_BOX: usize = 4 * 1024 * 1024;

impl Source {
  pub async fn video(
    &self,
    track: Arc<TrackLocalStaticSample>,
    keyframes: watch::Receiver<u64>,
  ) -> io::Result<()> {
    let (frames, pictures) = watch::channel(None);
    let local = self.local();
    tokio::select! {
      result = self.frames(frames) => result,
      result = stream(&local, &track, pictures, keyframes) => result,
    }
  }
}

async fn stream(
  local: &Local,
  track: &TrackLocalStaticSample,
  mut pictures: watch::Receiver<Picture>,
  mut keyframes: watch::Receiver<u64>,
) -> io::Result<()> {
  pictures
    .wait_for(Option::is_some)
    .await
    .map_err(io::Error::other)?;
  loop {
    let size = pictures
      .borrow()
      .as_ref()
      .expect("received first frame")
      .size;
    let mut encoder = encoder(local, size)?;
    let mut input = encoder.stdin.take().expect("piped input");
    let mut output = BufReader::new(encoder.stdout.take().expect("piped output"));
    let mut ticks = interval(FRAME_TIME);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let started = Instant::now();
    keyframes.borrow_and_update();

    // Drain output concurrently with large writes to stdin. A quiet source still
    // produces RTP timestamps and periodic random-access points for new decoders.
    let feed = async {
      loop {
        ticks.tick().await;
        let frame = pictures
          .borrow()
          .as_ref()
          .expect("received first frame")
          .clone();
        if frame.size != size {
          return Ok::<(), io::Error>(());
        }
        input.write_all(&frame.pixels).await?;
      }
    };
    let publish = async {
      loop {
        let data = access_unit(&mut output).await?;
        track
          .write_sample(&Sample {
            data,
            duration: FRAME_TIME,
            ..Default::default()
          })
          .await
          .map_err(io::Error::other)?;
        // Only honor feedback once this encoder has delivered a frame. During
        // startup repeated PLIs must not continually interrupt its first IDR.
        if keyframes.has_changed().unwrap_or(false)
          && started.elapsed() >= Duration::from_millis(500)
        {
          return Ok::<(), io::Error>(());
        }
      }
    };
    tokio::select! {
      result = feed => result?,
      result = publish => result?,
    }
    // A source resize or receiver PLI starts a new SPS/PPS/IDR sequence with the
    // original RTP track/SSRC. Reap this encoder before starting its replacement.
    encoder.kill().await?;
  }
}

/// Fit the picture in 1280 × 720 (or portrait equivalent) at H.264 level 3.1.
/// The encoded track uses even YUV420 dimensions and square pixels.
fn coded_size([width, height]: [usize; 2]) -> [usize; 2] {
  let (wide, short) = (width.max(height), width.min(height));
  let factor = 1.0_f64.min(1280.0 / wide as f64).min(720.0 / short as f64);
  [width, height].map(|dim| ((dim as f64 * factor) as usize & !1).max(2))
}

fn encoder(local: &Local, [width, height]: [usize; 2]) -> io::Result<Child> {
  let [w, h] = coded_size([width, height]);
  Command::from(local.command("ffmpeg")?)
    .args([
      "-hide_banner",
      "-loglevel",
      "error",
      "-nostdin",
      "-filter_threads",
      "2",
    ])
    .args(["-f", "rawvideo", "-pixel_format", "rgb24", "-video_size"])
    .arg(format!("{width}x{height}"))
    .args([
      "-framerate",
      "15",
      "-probesize",
      "32",
      "-analyzeduration",
      "1",
      "-i",
      "pipe:0",
    ])
    .args([
      "-vf",
      &format!("scale={w}:{h}:flags=bilinear,setsar=1"),
      "-an",
    ])
    .args([
      "-c:v",
      "libx264",
      "-pix_fmt",
      "yuv420p",
      "-preset",
      "ultrafast",
      "-tune",
      "zerolatency",
    ])
    .args(["-profile:v", "baseline", "-level:v", "3.1", "-threads", "2"])
    .args([
      "-b:v", "2M", "-maxrate", "2M", "-bufsize", "2M", "-g", "15", "-bf", "0",
    ])
    .args(["-x264-params", "repeat-headers=1:scenecut=0"])
    .args([
      "-f",
      "mp4",
      "-movflags",
      "+empty_moov+default_base_moof+frag_every_frame",
    ])
    .args(["-flush_packets", "1", "pipe:1"])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
}

// Our local muxer emits exactly one AVC sample in each fragmented MP4 mdat.
// Converting the four-byte NAL lengths in place preserves frame boundaries,
// SPS/PPS on every IDR, and multiple slices without decoding the encoded video.
async fn access_unit(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Bytes> {
  loop {
    let mut header = [0; 8];
    reader.read_exact(&mut header).await?;
    let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
    if !(8..=MAX_BOX).contains(&size) {
      return Err(io::Error::other("invalid encoder fragment size"));
    }
    let mut data = vec![0; size - 8];
    reader.read_exact(&mut data).await?;
    if &header[4..] == b"mdat" {
      if data.is_empty() {
        return Err(io::Error::other("encoder emitted an empty sample"));
      }
      let mut units = data.as_mut_slice();
      while !units.is_empty() {
        let (length, rest) = units
          .split_at_mut_checked(4)
          .ok_or_else(|| io::Error::other("incomplete encoder NAL length"))?;
        let n = u32::from_be_bytes((*length).try_into().unwrap()) as usize;
        if n == 0 || n > rest.len() {
          return Err(io::Error::other("invalid encoder NAL length"));
        }
        length.copy_from_slice(&[0, 0, 0, 1]);
        units = &mut rest[n..];
      }
      return Ok(data.into());
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn videos_fit_the_negotiated_profile() {
    assert_eq!(coded_size([3840, 2160]), [1280, 720]);
    assert_eq!(coded_size([1080, 1920]), [720, 1280]);
    assert_eq!(coded_size([801, 601]), [800, 600]);
    assert_eq!(coded_size([1, 1]), [2, 2]);
  }

  #[tokio::test]
  async fn rejects_partial_nal_in_fragment() {
    let mut data = &b"\x00\x00\x00\x0emdat\x00\x00\x00\x04\x12\x34"[..];
    assert!(access_unit(&mut data).await.is_err());
  }

  #[tokio::test]
  async fn ffmpeg_emits_decodable_first_access_unit_and_p_frames() {
    let mut child = match encoder(&Local::default(), [64, 32]) {
      Ok(child) => child,
      Err(e) if e.kind() == io::ErrorKind::NotFound => return,
      Err(e) => panic!("{e}"),
    };
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let frame = vec![64; 64 * 32 * 3];
    for _ in 0..3 {
      input.write_all(&frame).await.unwrap();
    }
    drop(input);
    let kinds = |data: Bytes| {
      (0..data.len() - 4)
        .filter_map(|i| (data[i..i + 4] == [0, 0, 0, 1]).then_some(data[i + 4] & 0x1f))
        .collect::<Vec<_>>()
    };
    let first = kinds(access_unit(&mut output).await.unwrap());
    for nal in [7, 8, 5] {
      assert!(first.contains(&nal), "missing NAL {nal} in {first:?}");
    }
    assert!(kinds(access_unit(&mut output).await.unwrap()).contains(&1));
    assert!(child.wait().await.unwrap().success());
  }
}
