//! Bridge the preview worker's PCM pipe to the default local audio device.
use ctream_proto::audio::{CHANNELS, FRAME_BYTES, SAMPLE_RATE};
use cubeb::{
  ChannelLayout, Context, MonoFrame, SampleFormat, State, StereoFrame, Stream, StreamBuilder,
  StreamParamsBuilder,
};
use std::{
  collections::VecDeque,
  io::{self, Read, Write},
  sync::{Arc, Condvar, Mutex, MutexGuard},
};

// Keep at most 100 ms of PCM ahead of either the sound card or the transport.
const CAPACITY: usize = SAMPLE_RATE as usize * FRAME_BYTES / 10;

struct Buffer {
  bytes: VecDeque<u8>,
  closed: bool,
}

struct Queue {
  buffer: Mutex<Buffer>,
  changed: Condvar,
}

impl Queue {
  fn new() -> Arc<Self> {
    Arc::new(Self {
      buffer: Mutex::new(Buffer {
        bytes: VecDeque::with_capacity(CAPACITY),
        closed: false,
      }),
      changed: Condvar::new(),
    })
  }

  fn close(&self) {
    self.buffer.lock().unwrap().closed = true;
    self.changed.notify_all();
  }

  fn wait(&self, blocked: impl Fn(&Buffer) -> bool) -> io::Result<MutexGuard<'_, Buffer>> {
    let guard = self
      .changed
      .wait_while(self.buffer.lock().unwrap(), |b| !b.closed && blocked(b))
      .unwrap();
    if guard.closed {
      Err(io::Error::new(
        io::ErrorKind::BrokenPipe,
        "local audio device stopped",
      ))
    } else {
      Ok(guard)
    }
  }

  fn write(&self, data: &[u8]) -> io::Result<usize> {
    if data.is_empty() {
      return Ok(0);
    }
    let mut b = self.wait(|b| b.bytes.len() == CAPACITY)?;
    let count = data.len().min(CAPACITY - b.bytes.len());
    b.bytes.extend(&data[..count]);
    Ok(count)
  }

  fn read(&self, data: &mut [u8]) -> io::Result<usize> {
    if data.is_empty() {
      return Ok(0);
    }
    let mut b = self.wait(|b| b.bytes.is_empty())?;
    let count = data.len().min(b.bytes.len());
    for (out, byte) in data.iter_mut().zip(b.bytes.drain(..count)) {
      *out = byte;
    }
    Ok(count)
  }

  // The device callbacks must return immediately, including when a worker stalls.
  fn render(&self, output: &mut [StereoFrame<i16>]) {
    output.fill(StereoFrame { l: 0, r: 0 });
    let Ok(mut b) = self.buffer.try_lock() else {
      return;
    };
    let frames = output.len().min(b.bytes.len() / FRAME_BYTES);
    for frame in &mut output[..frames] {
      let bytes: [u8; FRAME_BYTES] = std::array::from_fn(|_| b.bytes.pop_front().unwrap());
      frame.l = i16::from_le_bytes([bytes[0], bytes[1]]);
      frame.r = i16::from_le_bytes([bytes[2], bytes[3]]);
    }
    if frames > 0 {
      self.changed.notify_one();
    }
  }

  fn record(&self, input: &[MonoFrame<i16>]) {
    let Ok(mut b) = self.buffer.try_lock() else {
      return;
    };
    let frames = input.len().min((CAPACITY - b.bytes.len()) / FRAME_BYTES);
    for frame in &input[..frames] {
      let sample = frame.m.to_le_bytes();
      b.bytes.extend(sample);
      b.bytes.extend(sample);
    }
    if frames > 0 {
      self.changed.notify_one();
    }
  }
}

pub struct Device<F> {
  // cubeb requires the stream to be destroyed before the context.
  stream: Stream<F>,
  _context: Context,
  queue: Arc<Queue>,
}

pub type Playback = Device<StereoFrame<i16>>;
pub type Microphone = Device<MonoFrame<i16>>;

impl<F> Device<F> {
  /// Wake blocking reads and writes even when the sound device is idle.
  pub fn stop_handle(&self) -> impl Fn() + Send + Sync + 'static + use<F> {
    let queue = self.queue.clone();
    move || queue.close()
  }
}

impl<F> Drop for Device<F> {
  fn drop(&mut self) {
    self.queue.close();
    let _ = self.stream.stop();
  }
}

impl Playback {
  pub fn open() -> io::Result<Self> {
    let context = cubeb::init("ctream preview").map_err(io::Error::other)?;
    let queue = Queue::new();
    let output = queue.clone();
    let params = StreamParamsBuilder::new()
      .format(SampleFormat::S16LE)
      .rate(SAMPLE_RATE)
      .channels(CHANNELS)
      .layout(ChannelLayout::STEREO)
      .take();
    let mut builder = StreamBuilder::new();
    builder
      .default_output(&params)
      .data_callback(move |_, frames| {
        output.render(frames);
        frames.len() as isize
      });
    start(context, queue, builder, &params)
  }
}

impl Microphone {
  pub fn open() -> io::Result<Self> {
    let context = cubeb::init("ctream preview").map_err(io::Error::other)?;
    let queue = Queue::new();
    let input = queue.clone();
    let params = StreamParamsBuilder::new()
      .format(SampleFormat::S16LE)
      .rate(SAMPLE_RATE)
      .channels(1)
      .layout(ChannelLayout::MONO)
      .take();
    let mut builder = StreamBuilder::new();
    builder
      .default_input(&params)
      .data_callback(move |frames, _| {
        input.record(frames);
        frames.len() as isize
      });
    start(context, queue, builder, &params)
  }
}

fn start<F>(
  context: Context,
  queue: Arc<Queue>,
  mut builder: StreamBuilder<'_, F>,
  params: &cubeb::StreamParamsRef,
) -> io::Result<Device<F>> {
  let stop = queue.clone();
  let latency = context
    .min_latency(params)
    .unwrap_or(SAMPLE_RATE / 50)
    .max(SAMPLE_RATE / 50);
  builder
    .name("ctream preview")
    .latency(latency)
    .state_callback(move |state| {
      if matches!(state, State::Error | State::Stopped | State::Drained) {
        stop.close();
      }
    });
  let stream = builder.init(&context).map_err(io::Error::other)?;
  stream.start().map_err(io::Error::other)?;
  Ok(Device {
    stream,
    _context: context,
    queue,
  })
}

impl Write for Playback {
  fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
    self.queue.write(buf)
  }
  fn flush(&mut self) -> io::Result<()> {
    Ok(())
  }
}

impl Read for Microphone {
  fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
    self.queue.read(buf)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn arbitrary_stdio_chunks_preserve_stereo_frames_and_underruns_are_silent() {
    let queue = Queue::new();
    let mut frame = [StereoFrame { l: 99, r: 99 }];
    queue.write(&[1, 2, 3]).unwrap();
    queue.render(&mut frame);
    assert_eq!(frame[0], StereoFrame { l: 0, r: 0 });
    queue.write(&[4]).unwrap();
    queue.render(&mut frame);
    assert_eq!(
      frame[0],
      StereoFrame {
        l: 0x0201,
        r: 0x0403
      }
    );
    queue.record(&[MonoFrame { m: -42 }]);
    let mut bytes = [0; FRAME_BYTES];
    queue.read(&mut bytes[..1]).unwrap();
    queue.read(&mut bytes[1..]).unwrap();
    assert_eq!(bytes, [214, 255, 214, 255]);
  }

  #[test]
  fn cancellation_wakes_a_blocked_device_worker() {
    let queue = Queue::new();
    let input = queue.clone();
    let worker = std::thread::spawn(move || input.read(&mut [0; 32]));
    queue.close();
    assert_eq!(
      worker.join().unwrap().unwrap_err().kind(),
      io::ErrorKind::BrokenPipe
    );
  }
}
