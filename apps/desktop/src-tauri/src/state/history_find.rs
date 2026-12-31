//! Find borrows the verified history for one checkpoint. The disk writer
//! and the daemon still see the entire window. Only the GUI gets a suffix.
use crate::dto::HistoryFindPrefix;
use ctmux_client::history::decoded_rows_bytes;
use ctmux_proto::{TerminalHistoryManifest, TerminalHistoryRow, TerminalSize};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Semaphore, SemaphorePermit};

mod search;
#[cfg(test)]
mod tests;

// Charge the complete decoded allocation, including the suffix we share
// with the cache. A cancelled scan keeps its charge until the worker exits.
static BUDGET: Semaphore = Semaphore::const_new(16 * 1024 * 1024);
const MAX_WINDOW_BYTES: usize = 8 * 1024 * 1024;
const MAX_PAGE_ROWS: usize = 512;
const MAX_PAGE_CELLS: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct HistoryFind(Mutex<Option<Lease>>);

enum Lease {
  Requested {
    id: u32,
    depth: u64,
    cancelled: bool,
  },
  Waiting {
    id: u32,
    cancelled: bool,
    snapshot: String,
    total: u64,
    size: TerminalSize,
  },
  Active(Arc<Window>),
}

pub(crate) struct Window {
  id: u32,
  snapshot: String,
  prefix: usize,
  columns: usize,
  rows: Arc<[TerminalHistoryRow]>,
  _budget: SemaphorePermit<'static>,
}

impl HistoryFind {
  fn lock(&self) -> MutexGuard<'_, Option<Lease>> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  pub(crate) fn request(&self, depth: u64, id: Option<u32>) {
    *self.lock() = id.map(|id| Lease::Requested {
      id,
      depth,
      cancelled: false,
    });
  }

  pub(super) fn clear(&self) {
    *self.lock() = None;
  }

  pub(crate) fn release(&self, id: u32) {
    let mut lease = self.lock();
    match lease.as_mut() {
      // We cannot unsend a daemon request. Still clip its response on close
      // so dismissing Find never forces a large replay in the WebView.
      Some(
        Lease::Requested {
          id: key, cancelled, ..
        }
        | Lease::Waiting {
          id: key, cancelled, ..
        },
      ) if *key == id => *cancelled = true,
      Some(Lease::Active(window)) if window.id == id => *lease = None,
      _ => {}
    }
  }

  pub(super) fn replace(&self, size: &TerminalSize, manifest: Option<&TerminalHistoryManifest>) {
    let mut lease = self.lock();
    let (
      Some(Lease::Requested {
        id,
        depth,
        cancelled,
      }),
      Some(manifest),
    ) = (lease.take(), manifest)
    else {
      return;
    };
    // An automatic checkpoint may precede the requested larger window.
    if manifest.deferred_rows > 0 && manifest.total_rows < depth {
      *lease = Some(Lease::Requested {
        id,
        depth,
        cancelled,
      });
    } else if manifest.deferred_rows == 0 && manifest.total_rows <= manifest.scrollback_limit {
      *lease = Some(Lease::Waiting {
        id,
        cancelled,
        snapshot: manifest.snapshot_id.clone(),
        total: manifest.total_rows,
        size: size.clone(),
      });
    }
  }

  pub(super) fn ready(
    &self,
    snapshot_id: &str,
    rows: Arc<[TerminalHistoryRow]>,
  ) -> (Arc<[TerminalHistoryRow]>, Option<HistoryFindPrefix>) {
    let mut lease = self.lock();
    if !matches!(lease.as_ref(), Some(Lease::Waiting { snapshot, .. }) if snapshot == snapshot_id) {
      return (rows, None);
    }
    let Some(Lease::Waiting {
      id,
      cancelled,
      snapshot,
      total,
      size,
    }) = lease.take()
    else {
      unreachable!()
    };
    let Some(window) = Window::new(id, snapshot, total, &size, &rows) else {
      return (rows, None);
    };
    let prefix = window.prefix;
    if !cancelled {
      *lease = Some(Lease::Active(Arc::new(window)));
    }
    (
      Arc::from(&rows[prefix..]),
      Some(HistoryFindPrefix { id, rows: prefix }),
    )
  }

  pub(crate) fn window(&self, id: u32, snapshot_id: &str) -> Option<Arc<Window>> {
    match self.lock().as_ref()? {
      Lease::Active(window) if window.id == id && window.snapshot == snapshot_id => {
        Some(Arc::clone(window))
      }
      _ => None,
    }
  }
}

impl Window {
  fn new(
    id: u32,
    snapshot: String,
    total: u64,
    size: &TerminalSize,
    rows: &Arc<[TerminalHistoryRow]>,
  ) -> Option<Self> {
    let columns = usize::from(size.columns);
    let height = usize::from(size.rows);
    let tail = 256.max(height * 4);
    if columns < 2
      || height == 0
      || total != rows.len() as u64
      || total > ctmux_proto::MAX_HISTORY_ROWS
    {
      return None;
    }
    // Split only between logical lines. A wrapped match and both its word
    // boundaries must belong to exactly one scanner.
    let cut = rows.len().checked_sub(tail)?;
    let prefix = rows[..cut].iter().rposition(|row| !row.wrapped)? + 1;
    let keep = rows.len() - prefix;
    if keep > MAX_PAGE_ROWS || keep * columns > MAX_PAGE_CELLS {
      return None;
    }
    let bytes = decoded_rows_bytes(rows);
    if bytes > MAX_WINDOW_BYTES {
      return None;
    }
    let permit = BUDGET.try_acquire_many(u32::try_from(bytes).ok()?).ok()?;
    Some(Self {
      id,
      snapshot,
      prefix,
      columns,
      rows: Arc::clone(rows),
      _budget: permit,
    })
  }

  pub(crate) fn page(&self, first: usize, count: usize) -> Option<Vec<TerminalHistoryRow>> {
    if !(1..=MAX_PAGE_ROWS).contains(&count) || count * self.columns > MAX_PAGE_CELLS {
      return None;
    }
    self
      .rows
      .get(first..first.checked_add(count)?)
      .map(<[_]>::to_vec)
  }
}
