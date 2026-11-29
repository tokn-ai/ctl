use ctl_core::installations::{DefaultSelection, Installations, RuntimeDefault};
use serde::Serialize;
use std::{
  io,
  path::{Path, PathBuf},
};

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use super::app::{self, DesktopDefault};

#[derive(Serialize)]
struct Status {
  selector: Option<String>,
  runtime: Option<RuntimeDefault>,
  #[cfg(any(target_os = "macos", target_os = "linux", windows))]
  desktop: Option<DesktopDefault>,
}

pub(super) async fn run(home: PathBuf, selector: Option<String>, json: bool) -> io::Result<()> {
  let status = tokio::task::spawn_blocking(move || {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    app::recover_default_desktop(&home)?;
    let store = Installations::new(&home);
    let selected = match selector {
      Some(selector) => select(&home, &store, &selector)?,
      None => store.default_selection()?,
    };
    Ok::<_, io::Error>(Status {
      selector: selected.selector,
      runtime: selected.runtime,
      #[cfg(any(target_os = "macos", target_os = "linux", windows))]
      desktop: app::default_display(&home, selected.desktop)?,
    })
  })
  .await
  .map_err(io::Error::other)??;
  if json {
    return super::print_json(&status);
  }
  if let Some(selector) = status.selector {
    println!("Default installation {selector}");
  } else {
    println!("No shared default selected");
  }
  if let Some(runtime) = status.runtime {
    let build = runtime
      .origin
      .publication_id
      .as_deref()
      .or(runtime.version.as_deref())
      .unwrap_or(&runtime.bundle_id);
    let availability = if runtime.version.is_none() {
      " (missing)"
    } else {
      ""
    };
    println!(
      "  Runtime {build} ({}){availability}",
      runtime.origin.channel
    );
  } else {
    println!("  Runtime not installed");
  }
  #[cfg(any(target_os = "macos", target_os = "linux", windows))]
  report_desktop(status.desktop);
  Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn select(home: &Path, store: &Installations, selector: &str) -> io::Result<DefaultSelection> {
  app::with_default_desktop(home, selector, |current, selected, publish| {
    let expected = store.default_selection()?;
    if expected.desktop.as_ref() != current {
      return Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "the desktop selection changed during preparation. Retry ctlup default.",
      ));
    }
    store.switch_default(selector, &expected, selected.cloned(), publish)
  })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn select(_: &Path, store: &Installations, selector: &str) -> io::Result<DefaultSelection> {
  store.switch_default(selector, &store.default_selection()?, None, |_| Ok(()))
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn report_desktop(desktop: Option<DesktopDefault>) {
  use ctl_core::installations::DesktopSource;
  let Some(desktop) = desktop else {
    println!("  Desktop not installed");
    return;
  };
  let build = desktop
    .bundle_id
    .as_deref()
    .or(desktop.version.as_deref())
    .or(desktop.publication_id.as_deref())
    .unwrap_or(&desktop.content_id);
  let source = match &desktop.source {
    DesktopSource::Channel { channel } => channel.clone(),
    DesktopSource::Release { .. } => "release".into(),
    DesktopSource::PullRequest { number } => format!("PR #{number}"),
    DesktopSource::Provided => "provided".into(),
    DesktopSource::Checkout => "local".into(),
  };
  let availability = if desktop.missing { " (missing)" } else { "" };
  println!("  Desktop {build} ({source}){availability}");
}
