use ctream_driver::audio::Recording;
use std::io;
use tokio::{
  io::{AsyncRead, AsyncReadExt},
  sync::oneshot,
  task::JoinHandle,
};

pub struct Capture {
  pub(super) reader: Box<dyn AsyncRead + Send + Unpin>,
  pub(super) stop: Option<oneshot::Sender<()>>,
  pub(super) worker: Option<JoinHandle<io::Result<()>>>,
}

impl Capture {
  async fn join(&mut self) -> io::Result<()> {
    if let Some(worker) = self.worker.as_mut() {
      let result = worker.await;
      self.worker.take();
      result.map_err(io::Error::other)??;
    }
    Ok(())
  }
}

impl Recording for Capture {
  async fn read(&mut self, pcm: &mut [u8]) -> io::Result<usize> {
    let bytes = self.reader.read(pcm).await?;
    if bytes == 0 && !pcm.is_empty() {
      self.join().await?;
    }
    Ok(bytes)
  }

  async fn close(&mut self) -> io::Result<()> {
    self.stop.take();
    self.join().await
  }
}
