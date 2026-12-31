//! Terminal state and attachment logic shared by interactive ctmux viewers.

pub mod copy;
pub mod deadline;
pub mod model;
pub mod pane;
pub mod transport;

#[cfg(all(test, unix))]
use ctmuxd::test_fixtures as test_daemon;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// What releasing a completed mouse drag does.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MouseRelease {
  /// Complete the selection without changing either clipboard.
  #[default]
  Select,
  /// Copy, then apply the configured `after_copy` behavior.
  Copy,
}
