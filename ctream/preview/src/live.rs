//! Optional, source-scoped activity. The input and capture paths never wait for a subscriber.
mod overlay;

use crate::view;
use ctream_client::{
  Session,
  geometry::ImageGeometry,
  live::ViewerAttachment,
  transport::{Cancellation, Transport},
};
use ctream_proto::live::LiveAction;
use eframe::egui;
use std::{
  cell::Cell,
  collections::VecDeque,
  sync::{
    Arc, Condvar, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, Ordering},
  },
  thread,
  time::{Duration, Instant},
};

const MAX_PENDING: usize = 64;
const INITIAL_DELAY: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Queue {
  actions: VecDeque<LiveAction>,
  joined: bool,
  closed: bool,
}

/// Only one connection can consume these actions. Reconnecting always starts with an empty queue.
struct Outbox {
  queue: Mutex<Queue>,
  wake: Condvar,
  cancellation: Cancellation,
}

impl Outbox {
  fn new(cancellation: Cancellation) -> Self {
    Self {
      queue: Mutex::default(),
      wake: Condvar::new(),
      cancellation,
    }
  }

  fn next(&self) -> Option<LiveAction> {
    let queue = self.queue.lock().unwrap();
    let mut queue = self
      .wake
      .wait_while(queue, |q| !q.closed && q.actions.is_empty())
      .unwrap();
    queue.actions.pop_front()
  }

  fn close(&self) {
    let mut queue = self.queue.lock().unwrap();
    queue.closed = true;
    queue.actions.clear();
    drop(queue);
    self.wake.notify_all();
    self.cancellation.cancel();
  }

  fn push(&self, action: LiveAction) {
    let mut queue = self.queue.lock().unwrap();
    if !queue.joined || queue.closed {
      return;
    }
    let movement = matches!(action, LiveAction::Move { .. });
    if movement && matches!(queue.actions.back(), Some(LiveAction::Move { .. })) {
      queue.actions.pop_back();
    }
    if queue.actions.len() == MAX_PENDING {
      if let Some(old) = queue
        .actions
        .iter()
        .position(|a| matches!(a, LiveAction::Move { .. }))
      {
        queue.actions.remove(old);
      } else if movement {
        return;
      } else {
        // Losing a press/release could leave peers showing a gesture that never
        // ends. Leaving the room retires that participant and its entire trail.
        drop(queue);
        self.close();
        return;
      }
    }
    queue.actions.push_back(action);
    self.wake.notify_one();
  }
}

#[derive(Default)]
struct Lifecycle {
  active: Option<Arc<Outbox>>,
  stopped: bool,
  binding: Binding,
}

#[derive(Default)]
enum Binding {
  #[default]
  Connecting,
  Standalone,
  Attached(ViewerAttachment),
  Failed(String),
}

#[derive(Default)]
struct Subscription {
  state: Mutex<Lifecycle>,
  wake: Condvar,
}

impl Subscription {
  fn is_stopped(&self) -> bool {
    self.state.lock().unwrap().stopped
  }

  fn binding(&self, binding: Binding) {
    self.state.lock().unwrap().binding = binding;
    self.wake.notify_all();
  }

  fn attach(&self, outbox: Arc<Outbox>) -> bool {
    let mut state = self.state.lock().unwrap();
    if state.stopped {
      return false;
    }
    state.active = Some(outbox);
    true
  }

  fn wait_for_retry(&self, delay: Duration) -> bool {
    let state = self.state.lock().unwrap();
    let (state, _) = self
      .wake
      .wait_timeout_while(state, delay, |s| !s.stopped)
      .unwrap();
    !state.stopped
  }

  fn stop(&self) {
    let mut state = self.state.lock().unwrap();
    state.stopped = true;
    let active = state.active.take();
    drop(state);
    self.wake.notify_all();
    if let Some(active) = active {
      active.close();
    }
  }
}

#[derive(Clone, Default)]
pub(super) struct Publisher(Option<Weak<Subscription>>);

impl Publisher {
  /// Called on control workers. An older host must explicitly decline pairing
  /// before a viewer can open independent input.
  pub(super) fn attachment(&self) -> std::io::Result<Option<ViewerAttachment>> {
    let Some(source) = &self.0 else {
      return Ok(None);
    };
    let subscription = source.upgrade().ok_or(std::io::ErrorKind::Interrupted)?;
    let state = subscription.state.lock().unwrap();
    let state = subscription
      .wake
      .wait_while(state, |s| {
        !s.stopped && matches!(s.binding, Binding::Connecting)
      })
      .unwrap();
    if state.stopped {
      return Err(std::io::ErrorKind::Interrupted.into());
    }
    match &state.binding {
      Binding::Attached(proof) => Ok(Some(proof.clone())),
      Binding::Standalone => Ok(None),
      Binding::Failed(reason) => Err(std::io::Error::other(reason.clone())),
      Binding::Connecting => unreachable!(),
    }
  }

  pub(super) fn send(&self, action: LiveAction) {
    if let Some(subscription) = self.0.as_ref().and_then(Weak::upgrade) {
      let active = subscription.state.lock().unwrap().active.clone();
      if let Some(active) = active {
        active.push(action);
      }
    }
  }
}

pub(super) fn viewer_id() -> &'static str {
  static VIEWER_ID: OnceLock<String> = OnceLock::new();
  VIEWER_ID.get_or_init(ctream_client::generate_agent_id)
}

pub(super) struct Live {
  subscription: Arc<Subscription>,
  state: Arc<Mutex<overlay::Roster>>,
  dirty: Arc<AtomicBool>,
  pub(super) region: Cell<egui::Rect>,
}

#[derive(Clone, Copy)]
enum RoomProtocol {
  Observer(&'static str),
  Turns,
  Overlay,
}

/// A host may report an unsupported contract either on opening the channel or
/// at the first read from the child. Negotiate only before a roster was received.
fn visit_room<T: Transport>(
  session: &Session<T>,
  label: &str,
  protocol: RoomProtocol,
  subscription: &Subscription,
  state: &Mutex<overlay::Roster>,
  refresh: &impl Fn(),
) -> std::io::Result<Duration> {
  if subscription.is_stopped() {
    return Err(std::io::ErrorKind::Interrupted.into());
  }
  let channel = match protocol {
    RoomProtocol::Observer(version) => session.viewer_observer_at_version(label, version),
    RoomProtocol::Turns => session.live_with_turns(label),
    RoomProtocol::Overlay => session.live(label),
  }?;
  let (mut reader, writer) = channel.split();
  let (writer, cancellation) = match protocol {
    RoomProtocol::Observer(_) => {
      // Stopping an idle observer must close stdin while its reader is blocked.
      let writer = Mutex::new(Some(writer));
      let close = Cancellation::new(move || {
        let writer = writer.lock().unwrap().take();
        drop(writer);
      });
      (None, close)
    }
    _ => {
      let cancel = writer.cancellation();
      (Some(writer), cancel)
    }
  };
  let outbox = Arc::new(Outbox::new(cancellation));
  if !subscription.attach(outbox.clone()) {
    drop(writer);
    outbox.close();
    return Err(std::io::ErrorKind::Interrupted.into());
  }
  let result = (|| {
    let attachment = if matches!(protocol, RoomProtocol::Observer(_)) {
      Some(reader.viewer_attachment()?)
    } else {
      None
    };
    let snapshot = reader
      .next_event()?
      .ok_or(std::io::ErrorKind::UnexpectedEof)?;
    let joined = Instant::now();
    if let Some(attachment) = attachment {
      subscription.binding(Binding::Attached(attachment));
    }
    state.lock().unwrap().apply(snapshot, joined);
    refresh();
    // Older rooms additionally accept viewer hints.
    if let Some(mut writer) = writer {
      outbox.queue.lock().unwrap().joined = true;
      let sending = outbox.clone();
      thread::spawn(move || {
        while let Some(action) = sending.next() {
          if writer.publish(&action).is_err() {
            break;
          }
        }
        sending.close();
      });
    }
    while let Ok(Some(event)) = reader.next_event() {
      state.lock().unwrap().apply(event, Instant::now());
      refresh();
    }
    Ok(joined.elapsed())
  })();
  outbox.close();
  subscription.state.lock().unwrap().active.take();
  if matches!(protocol, RoomProtocol::Observer(_)) {
    subscription.binding(Binding::Connecting);
  }
  result
}

impl Live {
  pub(super) fn open<T: Transport + Send + Sync + 'static>(
    session: Session<T>,
    ctx: &egui::Context,
    repaint: view::Repaint,
  ) -> Self {
    let live = Self {
      subscription: Arc::default(),
      state: Arc::default(),
      dirty: Arc::default(),
      region: Cell::new(egui::Rect::NOTHING),
    };
    let subscription = live.subscription.clone();
    let state = live.state.clone();
    let dirty = live.dirty.clone();
    let pending = dirty.clone();
    let wake = view::capture_repaint(ctx, repaint, move || {
      view::PendingCapture::new(pending.load(Ordering::Relaxed), false)
    });
    thread::spawn(move || {
      let refresh = || {
        dirty.store(true, Ordering::Relaxed);
        let _ = wake.try_send(());
      };
      let label = viewer_id();
      let mut joined_before = false;
      let mut delay = INITIAL_DELAY;
      while !subscription.is_stopped() {
        for protocol in [
          RoomProtocol::Observer(ctream_proto::MOUSE_GESTURE_VERSION),
          RoomProtocol::Observer(ctream_proto::EXTENDED_INPUT_VERSION),
          RoomProtocol::Observer(ctream_proto::DAEMON_VERSION),
          RoomProtocol::Turns,
          RoomProtocol::Overlay,
        ] {
          let visit = visit_room(&session, label, protocol, &subscription, &state, &refresh);
          if let Err(error) = &visit
            && ctream_client::transport::unsupported_operation(error)
          {
            if matches!(
              protocol,
              RoomProtocol::Observer(ctream_proto::DAEMON_VERSION)
            ) {
              subscription.binding(Binding::Standalone);
            }
            continue;
          }
          if let Err(error) = &visit
            && matches!(protocol, RoomProtocol::Observer(_))
            && !joined_before
          {
            subscription.binding(Binding::Failed(error.to_string()));
          }
          if let Ok(connected) = visit {
            joined_before = true;
            if connected >= MAX_DELAY {
              delay = INITIAL_DELAY;
            }
          }
          break;
        }
        // An old host never joined the first room. Capture continues normally.
        if !joined_before {
          break;
        }
        *state.lock().unwrap() = overlay::Roster::reconnecting();
        refresh();
        if !subscription.wait_for_retry(delay) {
          break;
        }
        delay = (delay * 2).min(MAX_DELAY);
      }
    });
    live
  }

  pub(super) fn publisher(&self) -> Publisher {
    Publisher(Some(Arc::downgrade(&self.subscription)))
  }

  pub(super) fn paint(&self, ui: &mut egui::Ui, image: &ImageGeometry) {
    self.dirty.store(false, Ordering::Relaxed);
    self
      .region
      .set(self.state.lock().unwrap().paint(ui, image, Instant::now()));
  }
}

impl Drop for Live {
  fn drop(&mut self) {
    self.subscription.stop();
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctream_client::{Client, transport::Channel};
  use std::{
    io::{self, Read, Write},
    sync::mpsc,
  };

  const TIMEOUT: Duration = Duration::from_secs(2);

  struct ObserverReader {
    events: &'static [u8],
    reading: mpsc::Sender<()>,
    stdin: mpsc::Receiver<()>,
  }

  impl Read for ObserverReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
      if !self.events.is_empty() {
        return self.events.read(output);
      }
      let _ = self.reading.send(());
      match self.stdin.recv_timeout(TIMEOUT) {
        Err(mpsc::RecvTimeoutError::Disconnected) => Ok(0),
        _ => Err(io::Error::new(io::ErrorKind::TimedOut, "stdin still open")),
      }
    }
  }

  struct ObserverWriter {
    _stdin: mpsc::Sender<()>,
    events: mpsc::Sender<&'static str>,
  }

  impl Drop for ObserverWriter {
    fn drop(&mut self) {
      let _ = self.events.send("stdin closed");
    }
  }

  impl Write for ObserverWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
      panic!("viewer observer is read-only");
    }

    fn flush(&mut self) -> io::Result<()> {
      Ok(())
    }
  }

  struct OpenGate {
    entered: mpsc::Sender<()>,
    proceed: mpsc::Receiver<()>,
  }

  struct ObserverTransport {
    channel: Mutex<Option<Channel<ObserverReader, ObserverWriter>>>,
    gate: Mutex<Option<OpenGate>>,
  }

  impl Transport for ObserverTransport {
    type Reader = ObserverReader;
    type Writer = ObserverWriter;

    fn open(&self, _: &[String]) -> io::Result<Channel<Self::Reader, Self::Writer>> {
      if let Some(gate) = self.gate.lock().unwrap().take() {
        gate.entered.send(()).unwrap();
        gate
          .proceed
          .recv_timeout(TIMEOUT)
          .map_err(io::Error::other)?;
      }
      Ok(self.channel.lock().unwrap().take().unwrap())
    }
  }

  struct ObserverRun {
    worker: thread::JoinHandle<io::Result<Duration>>,
    reading: mpsc::Receiver<()>,
    events: mpsc::Receiver<&'static str>,
  }

  impl ObserverRun {
    fn start(subscription: Arc<Subscription>, gate: Option<OpenGate>) -> Self {
      let (stdin, eof) = mpsc::channel();
      let (reading, blocked) = mpsc::channel();
      let (events, observed) = mpsc::channel();
      let cancelled = events.clone();
      let channel = Channel {
        reader: ObserverReader {
          events: concat!(
            "00000000-0000-0000-0000-000000000000\n",
            r#"{"type":"snapshot","self_id":"viewer","participants":[{"participant_id":"viewer","agent_id":"viewer"}]}"#,
            "\n",
          )
          .as_bytes(),
          reading,
          stdin: eof,
        },
        writer: ObserverWriter {
          _stdin: stdin,
          events,
        },
        cancellation: Cancellation::new(move || {
          let _ = cancelled.send("transport cancelled");
        }),
      };
      let session = Client::new(ObserverTransport {
        channel: Mutex::new(Some(channel)),
        gate: Mutex::new(gate),
      })
      .session(ctream_proto::Target::X11(0), None);
      let worker = thread::spawn(move || {
        visit_room(
          &session,
          "viewer",
          RoomProtocol::Observer(ctream_proto::DAEMON_VERSION),
          &subscription,
          &Mutex::default(),
          &|| {},
        )
      });
      Self {
        worker,
        reading: blocked,
        events: observed,
      }
    }
  }

  #[test]
  fn stopping_an_idle_observer_closes_stdin_before_transport_cleanup() {
    let subscription = Arc::new(Subscription::default());
    let observer = ObserverRun::start(subscription.clone(), None);
    observer.reading.recv_timeout(TIMEOUT).unwrap();
    subscription.stop();
    observer.worker.join().unwrap().unwrap();
    assert_eq!(
      observer.events.try_iter().collect::<Vec<_>>(),
      ["stdin closed", "transport cancelled"]
    );
  }

  #[test]
  fn stopping_during_observer_open_closes_late_stdin_before_cleanup() {
    let subscription = Arc::new(Subscription::default());
    let (entered, opening) = mpsc::channel();
    let (proceed, gate) = mpsc::channel();
    let observer = ObserverRun::start(
      subscription.clone(),
      Some(OpenGate {
        entered,
        proceed: gate,
      }),
    );
    opening.recv_timeout(TIMEOUT).unwrap();
    subscription.stop();
    proceed.send(()).unwrap();
    let error = observer.worker.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(observer.reading.try_recv().is_err());
    assert_eq!(
      observer.events.try_iter().collect::<Vec<_>>(),
      ["stdin closed", "transport cancelled"]
    );
  }

  #[test]
  fn slow_observers_keep_edges_or_leave_and_discard_the_entire_queue() {
    let cancelled = Arc::new(AtomicBool::new(false));
    let observed = cancelled.clone();
    let queue = Outbox::new(Cancellation::new(move || {
      observed.store(true, Ordering::SeqCst)
    }));
    queue.queue.lock().unwrap().joined = true;
    for n in 0..100 {
      queue.push(LiveAction::Move {
        point: [n as f32 / 100.0, 0.0],
      });
    }
    assert_eq!(queue.queue.lock().unwrap().actions.len(), 1);
    for _ in 0..MAX_PENDING {
      queue.push(LiveAction::PressKeys {});
    }
    queue.push(LiveAction::Move { point: [0.5, 0.5] });
    assert!(!cancelled.load(Ordering::SeqCst));
    assert!(
      queue
        .queue
        .lock()
        .unwrap()
        .actions
        .iter()
        .all(|a| matches!(a, LiveAction::PressKeys {}))
    );
    queue.push(LiveAction::PointerUp { point: [0.5, 0.5] });
    assert!(cancelled.load(Ordering::SeqCst));
    assert!(queue.next().is_none());
  }
}
