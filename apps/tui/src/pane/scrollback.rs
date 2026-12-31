use crate::model::{DEFAULT_SCROLLBACK_LIMIT, Model};
use ctmux_client::history_cache::{CachedScrollback, HistoryCache};
use std::{io, time::Duration};
use tokio::{task::JoinHandle, time::Instant};

const SAVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(PartialEq, Eq)]
enum Projection {
  Synchronizing,
  LegacyPrefix,
  Complete,
}

pub(super) struct Scrollback {
  store: HistoryCache,
  session_id: String,
  terminal_id: String,
  generation: u64,
  deferred_rows: u64,
  limit: u64,
  projection: Projection,
  dirty: bool,
  next_save: Instant,
  preview: Option<JoinHandle<Option<CachedScrollback>>>,
  write: Option<JoinHandle<io::Result<()>>>,
}

impl Scrollback {
  pub(super) fn new(store: HistoryCache, session_id: String, terminal_id: String) -> Self {
    let preview = tokio::task::spawn_blocking({
      let store = store.clone();
      let session_id = session_id.clone();
      let terminal_id = terminal_id.clone();
      move || {
        store
          .load_presentation(&session_id, &terminal_id)
          .ok()
          .flatten()
      }
    });
    Self {
      store,
      session_id,
      terminal_id,
      generation: 0,
      deferred_rows: 0,
      limit: u64::from(DEFAULT_SCROLLBACK_LIMIT),
      projection: Projection::Synchronizing,
      dirty: false,
      next_save: Instant::now() + SAVE_INTERVAL,
      preview: Some(preview),
      write: None,
    }
  }

  pub(super) fn checkpoint(
    &mut self,
    generation: u64,
    manifest: Option<&ctmux_proto::TerminalHistoryManifest>,
    has_legacy_prefix: bool,
  ) {
    self.generation = generation;
    let manifest_limit = manifest.map(|m| m.scrollback_limit);
    self.deferred_rows = 0;
    self.limit = manifest_limit.unwrap_or(u64::from(DEFAULT_SCROLLBACK_LIMIT));
    self.projection = if manifest_limit.is_some() {
      Projection::Synchronizing
    } else if has_legacy_prefix {
      Projection::LegacyPrefix
    } else {
      Projection::Complete
    };
    self.dirty = self.projection == Projection::Complete;
  }

  pub(super) fn history_synced(&mut self, deferred_rows: u64) {
    self.deferred_rows = deferred_rows;
    self.projection = Projection::Complete;
    self.dirty = true;
    if let Some(preview) = self.preview.take() {
      preview.abort();
    }
  }

  pub(super) fn changed(&mut self, model: &Model, deferred_rows: u64) {
    self.deferred_rows = deferred_rows;
    // Retain the last complete styled file while the terminal contains an
    // older plaintext prefix from a daemon without a paged snapshot.
    if self.projection == Projection::LegacyPrefix && !model.has_legacy_scrollback() {
      self.projection = Projection::Complete;
    }
    self.dirty |= self.projection == Projection::Complete;
  }

  pub(super) async fn show_preview(&mut self, model: &mut Model, sequence: u64) {
    if self.projection != Projection::Complete
      && self.preview.as_ref().is_some_and(JoinHandle::is_finished)
      && let Some(preview) = self.preview.take()
      && let Ok(Some(saved)) = preview.await
      && saved.generation == self.generation
      && saved.checkpoint.sequence == sequence
    {
      model.show_scrollback_preview(saved);
    }
  }

  pub(super) async fn save_if_due(&mut self, model: &Model, sequence: u64) {
    if self.write.as_ref().is_some_and(JoinHandle::is_finished)
      && let Some(write) = self.write.take()
    {
      self.dirty |= self.projection == Projection::Complete && !matches!(write.await, Ok(Ok(())));
    }
    if self.projection == Projection::Complete
      && self.dirty
      && self.write.is_none()
      && Instant::now() >= self.next_save
    {
      self.schedule_save(model, sequence);
    }
  }

  pub(super) async fn flush(&mut self, model: &Model, sequence: u64) {
    if let Some(write) = self.write.take() {
      self.dirty |= self.projection == Projection::Complete && !matches!(write.await, Ok(Ok(())));
    }
    if self.projection == Projection::Complete && self.dirty {
      // Publish the final scrollback before a normal client exit returns.
      self.schedule_save(model, sequence);
      if let Some(write) = self.write.take() {
        let _ = write.await;
      }
    }
  }

  fn schedule_save(&mut self, model: &Model, sequence: u64) {
    let mut snapshot = model.capture_scrollback(sequence, self.generation, self.limit);
    let deferred_rows = self.deferred_rows;
    snapshot.history_gap |= deferred_rows != 0;
    let store = self.store.clone();
    let session_id = self.session_id.clone();
    let terminal_id = self.terminal_id.clone();
    self.next_save = Instant::now() + SAVE_INTERVAL;
    self.dirty = false;
    self.write = Some(tokio::task::spawn_blocking(move || {
      store.save_window(&session_id, &terminal_id, &snapshot, deferred_rows)
    }));
  }
}
