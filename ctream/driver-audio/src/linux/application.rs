//! Pulse sink inputs are individual playback streams and can move between output devices.
use super::{Capture, pactl, recorder, stop_recorder};
use ctream_proto::AudioApplication;
use ctream_proto::audio::{CHANNELS, SAMPLE_RATE};
use serde::Deserialize;
use std::{
  collections::{BTreeMap, BTreeSet},
  io,
  time::Duration,
};
use tokio::{
  io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
  sync::{mpsc, oneshot},
  task::JoinHandle,
  time::{MissedTickBehavior, interval, sleep},
};

const BLOCK_TIME: Duration = Duration::from_millis(20);
const SAMPLES: usize = SAMPLE_RATE as usize / 50 * CHANNELS as usize;
type Block = Box<[u8; SAMPLES * 2]>;

#[derive(Deserialize)]
struct Sink {
  index: u32,
  name: String,
  monitor_source: String,
}

#[derive(Deserialize)]
struct Input {
  index: u32,
  sink: u32,
  properties: Properties,
}

#[derive(Deserialize)]
struct Properties {
  #[serde(rename = "application.process.id")]
  pid: Option<String>,
  #[serde(rename = "application.name")]
  name: Option<String>,
  #[serde(rename = "application.process.binary")]
  binary: Option<String>,
}

impl Properties {
  fn pid(&self) -> Option<u32> {
    self.pid.as_ref()?.parse().ok().filter(|pid| *pid != 0)
  }
}

async fn inputs() -> io::Result<Vec<Input>> {
  let json = pactl(&["--format=json", "list", "sink-inputs"]).await?;
  Ok(serde_json::from_str(&json)?)
}

async fn sinks() -> io::Result<Vec<Sink>> {
  let json = pactl(&["--format=json", "list", "sinks"]).await?;
  Ok(serde_json::from_str(&json)?)
}

pub(super) async fn default_monitor(name: &str) -> io::Result<String> {
  sinks()
    .await?
    .into_iter()
    .find(|sink| sink.name == name && !sink.monitor_source.is_empty())
    .map(|sink| sink.monitor_source)
    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "default output has no monitor"))
}

pub(super) async fn list() -> io::Result<Vec<AudioApplication>> {
  let mut by_pid = BTreeMap::new();
  for input in inputs().await? {
    if let Some(pid) = input.properties.pid() {
      by_pid.entry(pid).or_insert_with(|| {
        let name = input
          .properties
          .name
          .filter(|name| !name.is_empty())
          .or(input.properties.binary)
          .unwrap_or_else(|| pid.to_string());
        AudioApplication {
          process_id: pid,
          name,
        }
      });
    }
  }
  Ok(by_pid.into_values().collect())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Endpoint {
  index: u32,
  monitor: String,
}

fn select(inputs: Vec<Input>, sinks: Vec<Sink>, pid: u32) -> BTreeSet<Endpoint> {
  let sinks: BTreeMap<_, _> = sinks
    .into_iter()
    .map(|s| (s.index, s.monitor_source))
    .collect();
  inputs
    .into_iter()
    .filter(|input| input.properties.pid() == Some(pid))
    .filter_map(|input| {
      let monitor = sinks.get(&input.sink)?.clone();
      (!monitor.is_empty()).then_some(Endpoint {
        index: input.index,
        monitor,
      })
    })
    .collect()
}

async fn endpoints(pid: u32) -> io::Result<BTreeSet<Endpoint>> {
  let (inputs, sinks) = tokio::try_join!(inputs(), sinks())?;
  Ok(select(inputs, sinks, pid))
}

// /proc field 22 distinguishes a running application from a later reuse of the PID.
fn start_time(pid: u32) -> Option<u64> {
  let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
  let fields = stat.rsplitn(2, |b| *b == b')').next()?;
  let mut fields = fields
    .split(|b| b.is_ascii_whitespace())
    .filter(|s| !s.is_empty());
  if matches!(fields.next()?, b"Z" | b"X") {
    return None;
  }
  let time = fields.nth(18)?;
  std::str::from_utf8(time).ok()?.parse().ok()
}

struct Monitor {
  blocks: mpsc::Receiver<Block>,
  stop: oneshot::Sender<()>,
  task: JoinHandle<io::Result<()>>,
}

impl Monitor {
  async fn start(endpoint: &Endpoint) -> io::Result<Self> {
    let mut child = recorder(&endpoint.monitor, Some(endpoint.index)).await?;
    let mut output = child.stdout.take().expect("piped recorder output");
    let (send, blocks) = mpsc::channel(3);
    let (stop, closed) = oneshot::channel();
    let task = tokio::spawn(async move {
      let record = async {
        loop {
          let mut block = Box::new([0; SAMPLES * 2]);
          output.read_exact(&mut block[..]).await?;
          // Bound the latency of a paused viewer and keep draining the recorder.
          if let Err(mpsc::error::TrySendError::Closed(_)) = send.try_send(block) {
            return Ok(());
          }
        }
      };
      let result = tokio::select! { result = record => result, _ = closed => Ok(()) };
      stop_recorder(&mut child).await?;
      result
    });
    Ok(Self { blocks, stop, task })
  }

  async fn close(self) -> io::Result<()> {
    drop(self.stop);
    self.task.await.map_err(io::Error::other)?
  }
}

type Monitors = BTreeMap<Endpoint, Monitor>;

async fn reconcile(monitors: &mut Monitors, endpoints: BTreeSet<Endpoint>) -> io::Result<()> {
  let removed: Vec<_> = monitors
    .iter()
    .filter(|(key, monitor)| !endpoints.contains(*key) || monitor.task.is_finished())
    .map(|(key, _)| key.clone())
    .collect();
  for key in removed {
    // A disappearing sink input normally makes its direct recorder exit as well.
    if let Some(monitor) = monitors.remove(&key) {
      let _ = monitor.close().await;
    }
  }
  let mut failed = None;
  for endpoint in endpoints {
    if let std::collections::btree_map::Entry::Vacant(entry) = monitors.entry(endpoint) {
      match Monitor::start(entry.key()).await {
        Ok(monitor) => {
          entry.insert(monitor);
        }
        Err(error) => failed = Some(error),
      }
    }
  }
  if monitors.is_empty()
    && let Some(error) = failed
  {
    return Err(error);
  }
  Ok(())
}

fn mix(blocks: impl Iterator<Item = Block>, output: &mut [u8; SAMPLES * 2]) {
  let mut sum = [0i64; SAMPLES];
  for block in blocks {
    for (total, pair) in sum.iter_mut().zip(block.as_chunks::<2>().0) {
      *total += i64::from(i16::from_le_bytes(*pair));
    }
  }
  for (sample, bytes) in sum.into_iter().zip(output.as_chunks_mut::<2>().0) {
    *bytes = (sample.clamp(i16::MIN.into(), i16::MAX.into()) as i16).to_le_bytes();
  }
}

async fn stream(
  pid: u32,
  birth: Option<u64>,
  monitors: &mut Monitors,
  output: &mut DuplexStream,
) -> io::Result<()> {
  let (changes, mut updates) = mpsc::channel(1);
  let discover = async {
    loop {
      sleep(Duration::from_secs(1)).await;
      let next = endpoints(pid).await?;
      // A local app can pause all playback and later create fresh sink inputs.
      // Without a local process identity we can follow only its live streams.
      if birth.is_some() && start_time(pid) != birth || birth.is_none() && next.is_empty() {
        return Err(io::Error::new(
          io::ErrorKind::NotFound,
          "selected audio application exited",
        ));
      }
      changes.send(next).await.map_err(io::Error::other)?;
    }
  };
  let mut clock = interval(BLOCK_TIME);
  clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
  let emit = async {
    let mut pcm = [0; SAMPLES * 2];
    let mut retrying = false;
    loop {
      tokio::select! {
        changed = updates.recv() => {
          if let Some(changed) = changed {
            // A short-lived stream can disappear after discovery. Let the next
            // snapshot confirm a persistent failure before ending the capture.
            match reconcile(monitors, changed).await {
              Err(error) if retrying => return Err(error),
              result => retrying = result.is_err(),
            }
          }
        }
        _ = clock.tick() => {
          mix(monitors.values_mut().filter_map(|m| m.blocks.try_recv().ok()), &mut pcm);
          output.write_all(&pcm[..]).await?;
        }
      }
    }
  };
  tokio::select! { result = discover => result, result = emit => result }
}

pub(super) async fn open(pid: u32) -> io::Result<Capture> {
  let birth = start_time(pid);
  let initial = endpoints(pid).await?;
  if initial.is_empty() {
    return Err(io::Error::new(
      io::ErrorKind::NotFound,
      "application has no active playback streams",
    ));
  }
  let mut monitors = Monitors::new();
  reconcile(&mut monitors, initial).await?;
  let (mut output, reader) = tokio::io::duplex(SAMPLES * 2 * 3);
  let (stop, closed) = oneshot::channel();
  let worker = tokio::spawn(async move {
    let result = tokio::select! {
      result = stream(pid, birth, &mut monitors, &mut output) => result,
      _ = closed => Ok(()),
    };
    for monitor in monitors.into_values() {
      let _ = monitor.close().await;
    }
    result
  });
  Ok(Capture {
    reader: Box::new(reader),
    stop: Some(stop),
    worker: Some(worker),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn monitor_selection_matches_only_the_selected_process_across_sinks() {
    let inputs = serde_json::from_str(
      r#"[
      {"index":0,"sink":3,"properties":{"application.process.id":"7"}},
      {"index":1,"sink":3,"properties":{"application.process.id":"9"}},
      {"index":2,"sink":4,"properties":{"application.process.id":"7"}},
      {"index":3,"sink":4,"properties":{}}
    ]"#,
    )
    .unwrap();
    let sinks = serde_json::from_str(
      r#"[
      {"name":"a","index":3,"monitor_source":"a.monitor"},
      {"name":"b","index":4,"monitor_source":"b.monitor"}
    ]"#,
    )
    .unwrap();
    let found = select(inputs, sinks, 7);
    assert_eq!(
      found
        .into_iter()
        .map(|e| (e.index, e.monitor))
        .collect::<Vec<_>>(),
      [(0, "a.monitor".to_owned()), (2, "b.monitor".to_owned())]
    );
    assert!(select(vec![], vec![], 7).is_empty());
  }

  #[test]
  fn mixing_saturates_after_summing_simultaneous_streams() {
    let mut a = Box::new([0; SAMPLES * 2]);
    let mut b = a.clone();
    a[..2].copy_from_slice(&30_000i16.to_le_bytes());
    b[..2].copy_from_slice(&10_000i16.to_le_bytes());
    a[2..4].copy_from_slice(&(-3_000i16).to_le_bytes());
    b[2..4].copy_from_slice(&500i16.to_le_bytes());
    let mut output = [0; SAMPLES * 2];
    mix([a, b].into_iter(), &mut output);
    assert_eq!(&output[..2], &i16::MAX.to_le_bytes());
    assert_eq!(&output[2..4], &(-2_500i16).to_le_bytes());
  }
}
