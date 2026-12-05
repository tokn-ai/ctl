use crate::requests::Requests;
use ctream_client::transport::Cancellation;
use eframe::egui;
use std::{
  io,
  sync::{
    Arc, Mutex, Weak,
    mpsc::{self, Receiver, TryRecvError},
  },
  thread,
};

#[derive(Default)]
struct DeviceStop(Mutex<Option<Cancellation>>);

impl Drop for DeviceStop {
  fn drop(&mut self) {
    if let Some(stop) = self.0.get_mut().unwrap().take() {
      stop.cancel();
    }
  }
}

pub(super) struct Worker {
  device: Weak<DeviceStop>,
  updates: mpsc::Sender<io::Result<String>>,
  ctx: egui::Context,
  viewport: egui::ViewportId,
}

impl Worker {
  pub(super) fn check_open(&self) -> io::Result<()> {
    if self.device.strong_count() == 0 {
      Err(io::ErrorKind::Interrupted.into())
    } else {
      Ok(())
    }
  }

  pub(super) fn ready(&self, stop: Cancellation, status: String) -> io::Result<()> {
    // The viewer may have closed while the OS was opening the device.
    let Some(device) = self.device.upgrade() else {
      stop.cancel();
      return Err(io::ErrorKind::Interrupted.into());
    };
    *device.0.lock().unwrap() = Some(stop);
    self.publish(Ok(status));
    Ok(())
  }

  fn publish(&self, result: io::Result<String>) {
    let _ = self.updates.send(result);
    self.ctx.request_repaint_of(self.viewport);
  }
}

pub(super) struct Lane {
  _device: Arc<DeviceStop>,
  _requests: Requests,
  updates: Receiver<io::Result<String>>,
  pub(super) status: String,
}

impl Lane {
  pub(super) fn start(
    requests: Requests,
    ctx: &egui::Context,
    run: impl FnOnce(&Worker) -> io::Result<()> + Send + 'static,
  ) -> Self {
    let device = Arc::new(DeviceStop::default());
    let (sender, updates) = mpsc::channel();
    let worker = Worker {
      device: Arc::downgrade(&device),
      updates: sender,
      ctx: ctx.clone(),
      viewport: ctx.viewport_id(),
    };
    thread::spawn(move || {
      let error = run(&worker)
        .err()
        .unwrap_or_else(|| io::Error::other("Audio stream ended"));
      worker.publish(Err(error));
    });
    Self {
      _device: device,
      _requests: requests,
      updates,
      status: "Connecting…".into(),
    }
  }

  pub(super) fn poll(&mut self) -> io::Result<()> {
    loop {
      match self.updates.try_recv() {
        Ok(update) => self.status = update?,
        Err(TryRecvError::Empty) => return Ok(()),
        Err(TryRecvError::Disconnected) => return Err(io::Error::other("Audio worker stopped")),
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::time::Duration;

  #[test]
  fn closing_a_lane_releases_both_ready_and_still_opening_devices() {
    for close_first in [false, true] {
      let (unblock, wait_for_open) = mpsc::channel();
      let (cancelled, stopped) = mpsc::channel();
      let (ack, ready) = mpsc::channel();
      let (finished, exited) = mpsc::channel();
      let lane = Lane::start(Requests::new(), &egui::Context::default(), move |worker| {
        wait_for_open.recv().unwrap();
        let cancellation = Cancellation::new(move || {
          let _ = cancelled.send(());
        });
        let result = worker.ready(cancellation, "Ready".into());
        let _ = ack.send(result.is_ok());
        stopped.recv_timeout(Duration::from_secs(2)).unwrap();
        finished.send(()).unwrap();
        Ok(())
      });
      if close_first {
        drop(lane);
        unblock.send(()).unwrap();
        assert!(!ready.recv_timeout(Duration::from_secs(2)).unwrap());
      } else {
        unblock.send(()).unwrap();
        assert!(ready.recv_timeout(Duration::from_secs(2)).unwrap());
        drop(lane);
      }
      exited.recv_timeout(Duration::from_secs(2)).unwrap();
    }
  }
}
