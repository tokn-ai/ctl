use bytes::Bytes;
use std::{
  io,
  sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
  },
  time::Duration,
};
use tokio::{
  sync::{Mutex, Notify, mpsc, watch},
  time::timeout,
};
use webrtc::{data_channel::RTCDataChannel, peer_connection::RTCPeerConnection};

const LABELS: [&str; 3] = ["ctream.control", "ctream.events", "ctream.bulk"];
const CONTROL: usize = 0;
const EVENTS: usize = 1;
const BULK: usize = 2;
const MAX_TEXT: usize = u16::MAX as usize;
const MAX_CHUNK: usize = 16 * 1024;
const HIGH_WATER: usize = 128 * 1024;
const LOW_WATER: usize = 32 * 1024;

struct Lane {
  channel: Arc<RTCDataChannel>,
  writer: Mutex<()>,
  writable: Arc<Notify>,
  closed: watch::Receiver<bool>,
}

enum Message {
  Text(String),
  Binary(Vec<u8>),
}

impl Lane {
  async fn send(&self, msg: Message) -> io::Result<()> {
    if matches!(&msg, Message::Text(s) if s.len() > MAX_TEXT)
      || matches!(&msg, Message::Binary(b) if b.len() > MAX_CHUNK || b.is_empty())
    {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid WebRTC message size",
      ));
    }
    let mut closed = self.closed.clone();
    let send = async {
      let _writer = self.writer.lock().await;
      while self.channel.buffered_amount().await > HIGH_WATER {
        self.writable.notified().await;
      }
      match msg {
        Message::Text(s) => self.channel.send_text(s).await,
        Message::Binary(b) => self.channel.send(&Bytes::from(b)).await,
      }
      .map(|_| ())
      .map_err(io::Error::other)
    };
    tokio::select! {
      biased;
      _ = closed.wait_for(|ended| *ended) => Err(closed_error()),
      result = timeout(Duration::from_secs(10), send) => result?,
    }
  }
}

pub(super) fn closed_error() -> io::Error {
  io::Error::new(io::ErrorKind::ConnectionAborted, "WebRTC peer closed")
}

#[derive(Clone)]
pub struct Channels([Arc<Lane>; 3]);

impl Channels {
  pub async fn send_control(&self, message: String) -> io::Result<()> {
    self.0[CONTROL].send(Message::Text(message)).await
  }
  pub async fn send_event(&self, message: String) -> io::Result<()> {
    self.0[EVENTS].send(Message::Text(message)).await
  }
  pub async fn send_bulk_text(&self, message: String) -> io::Result<()> {
    self.0[BULK].send(Message::Text(message)).await
  }
  pub async fn send_bulk(&self, chunk: Vec<u8>) -> io::Result<()> {
    self.0[BULK].send(Message::Binary(chunk)).await
  }
}

pub(super) struct Opened(watch::Receiver<[Option<Arc<Lane>>; 3]>);

impl Opened {
  pub(super) async fn ready(&mut self) -> io::Result<Channels> {
    let lanes = self
      .0
      .wait_for(|slots| slots.iter().all(Option::is_some))
      .await
      .map_err(|_| closed_error())?;
    let [Some(control), Some(events), Some(bulk)] = &*lanes else {
      return Err(closed_error());
    };
    Ok(Channels([control.clone(), events.clone(), bulk.clone()]))
  }
}

pub(super) fn listen(
  pc: &RTCPeerConnection,
  requests: mpsc::Sender<String>,
  end: watch::Sender<bool>,
) -> Opened {
  let (opened, rx) = watch::channel([None, None, None]);
  let claimed = AtomicU8::new(0);
  pc.on_data_channel(Box::new(move |dc| {
    let slot = LABELS.iter().position(|label| *label == dc.label());
    let valid = slot.is_some_and(|i| claimed.fetch_or(1 << i, Ordering::Relaxed) & (1 << i) == 0)
      && dc.ordered()
      && dc.max_retransmits().is_none()
      && dc.max_packet_lifetime().is_none()
      && !dc.negotiated()
      && dc.protocol().is_empty();
    if let Some(slot) = slot.filter(|_| valid) {
      configure(dc, slot, requests.clone(), end.clone(), opened.clone());
    } else {
      end.send_replace(true);
    }
    Box::pin(async {})
  }));
  Opened(rx)
}

fn configure(
  dc: Arc<RTCDataChannel>,
  slot: usize,
  requests: mpsc::Sender<String>,
  end: watch::Sender<bool>,
  opened: watch::Sender<[Option<Arc<Lane>>; 3]>,
) {
  let on_close = end.clone();
  dc.on_close(Box::new(move || {
    on_close.send_replace(true);
    Box::pin(async {})
  }));
  let on_error = end.clone();
  dc.on_error(Box::new(move |_| {
    on_error.send_replace(true);
    Box::pin(async {})
  }));
  let on_invalid = end.clone();
  dc.on_message(Box::new(move |msg| {
    let accepted = slot == CONTROL
      && msg.is_string
      && msg.data.len() <= MAX_TEXT
      && String::from_utf8(msg.data.to_vec()).is_ok_and(|text| requests.try_send(text).is_ok());
    if !accepted {
      on_invalid.send_replace(true);
    }
    Box::pin(async {})
  }));
  let weak = Arc::downgrade(&dc);
  dc.on_open(Box::new(move || {
    Box::pin(async move {
      let Some(channel) = weak.upgrade() else {
        return;
      };
      // For remotely created channels, install these after the underlying SCTP stream exists.
      let writable = Arc::new(Notify::new());
      let notify = writable.clone();
      channel.set_buffered_amount_low_threshold(LOW_WATER).await;
      channel
        .on_buffered_amount_low(Box::new(move || {
          notify.notify_one();
          Box::pin(async {})
        }))
        .await;
      let lane = Arc::new(Lane {
        channel,
        writer: Mutex::new(()),
        writable,
        closed: end.subscribe(),
      });
      opened.send_modify(|lanes| lanes[slot] = Some(lane));
    })
  }));
}
