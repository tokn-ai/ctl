//! Client-local preferences shared by every terminal UI launcher.

use serde::Deserialize;

/// Terminal UI preferences. Omitted fields use their defaults.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
  pub selection: SelectionSettings,
}

/// Selection preferences apply to live pane history and archived output alike.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SelectionSettings {
  pub mouse_release: MouseRelease,
  pub after_copy: AfterCopy,
}

/// What releasing a completed mouse drag does.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MouseRelease {
  /// Complete the selection without changing either clipboard.
  #[default]
  Select,
  /// Copy, then apply the configured `after_copy` behavior.
  Copy,
}

/// What happens after either an explicit copy key or a configured mouse copy.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AfterCopy {
  /// Preserve the highlight and scroll position.
  #[default]
  KeepSelection,
  /// Clear the highlight while preserving the scroll position.
  ClearSelection,
  /// Return a live pane to its output, or close the archive copy view.
  ExitCopyMode,
}

impl Settings {
  /// Read `~/.tokn/ctl/ctmux/config.json`, or the file named by `CTMUX_CONFIG_FILE`.
  /// A missing default file uses defaults; an explicit override must exist.
  /// This never creates or rewrites the configuration file.
  ///
  /// # Errors
  /// Returns an error identifying an unreadable, oversized, or invalid configuration.
  pub fn load() -> crate::Result<Self> {
    Ok(ctmux_client::settings::load()?)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn omitted_preferences_keep_the_select_only_default() {
    for json in ["{}", r#"{"selection":{}}"#] {
      assert_eq!(
        serde_json::from_str::<Settings>(json).unwrap(),
        Settings::default()
      );
    }
    let settings: Settings =
      serde_json::from_str(r#"{"selection":{"mouse_release":"copy"}}"#).unwrap();
    assert_eq!(settings.selection.mouse_release, MouseRelease::Copy);
    assert_eq!(settings.selection.after_copy, AfterCopy::KeepSelection);
  }

  #[test]
  fn parses_each_supported_copy_policy() {
    for (name, expected) in [
      ("keep-selection", AfterCopy::KeepSelection),
      ("clear-selection", AfterCopy::ClearSelection),
      ("exit-copy-mode", AfterCopy::ExitCopyMode),
    ] {
      let json = format!(r#"{{"selection":{{"after_copy":"{name}"}}}}"#);
      let settings: Settings = serde_json::from_str(&json).unwrap();
      assert_eq!(settings.selection.after_copy, expected);
      assert_eq!(settings.selection.mouse_release, MouseRelease::Select);
    }
  }

  #[test]
  fn rejects_invalid_values_for_known_keys() {
    for json in [
      r#"{"selection":{"mouse_release":"paste"}}"#,
      r#"{"selection":{"after_copy":"exit"}}"#,
      r#"{"selection":null}"#,
      r#"{"selection":{"mouse_release":true}}"#,
      r#"{"selection":{"mouse_release":"copy","mouse_release":"select"}}"#,
    ] {
      assert!(serde_json::from_str::<Settings>(json).is_err(), "{json}");
    }
  }

  #[test]
  fn ignores_independent_sections_and_unknown_selection_keys() {
    let settings: Settings = serde_json::from_str(
      r#"{"history":{"total_limit_bytes":0},"future":true,"selection":{
        "mouse_release":"copy","future_selection":true
      }}"#,
    )
    .unwrap();
    assert_eq!(settings.selection.mouse_release, MouseRelease::Copy);
    assert_eq!(settings.selection.after_copy, AfterCopy::KeepSelection);
  }
}
