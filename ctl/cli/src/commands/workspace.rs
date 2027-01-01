use super::{CliError, CtlConnector};
use ctl_client::hosts::{ConnectionTargetDto, HostCatalogDocument, HostError};
use std::collections::BTreeMap;

pub(super) async fn run(prefix: &str) -> Result<i32, CliError> {
  let catalog = ctl_client::hosts::load_catalog(&crate::target::catalog_path()?)?;
  let saved = routes(catalog)
    .into_iter()
    .map(|(id, name)| {
      ctmux_cli::workspace_host(name, move || {
        let id = id.clone();
        async move {
          let resolved = crate::target::resolve(Some(&id), None, None).await?;
          // A catalog edit can remove the ID and leave a different host with
          // that display name. Never follow that name to a new destination.
          if resolved.host_id.as_deref() != Some(&id) {
            return Err(HostError::new(
              "host_changed",
              "Host changed. Reopen the workspace.",
            ));
          }
          let mut connector = CtlConnector::new(resolved.target.to_core(), resolved.target);
          connector.update_command = crate::remote::update_command(Some(&id), None, None);
          Ok(connector)
        }
      })
    })
    .collect();
  let local = ConnectionTargetDto::Local;
  let connector = CtlConnector::new(local.to_core(), local);
  ctmux_cli::run_workspace(&connector, prefix, saved).await?;
  Ok(0)
}

fn routes(catalog: HostCatalogDocument) -> Vec<(String, String)> {
  let mut counts = BTreeMap::from([(String::from("local"), 1)]);
  #[cfg(windows)]
  counts.insert("wsl".into(), 1);
  for host in &catalog.hosts {
    *counts.entry(host.name.to_lowercase()).or_default() += 1;
  }
  let mut routes = Vec::new();
  #[cfg(windows)]
  routes.push(("local-wsl".into(), "WSL".into()));
  for host in catalog.hosts {
    let label = if counts[&host.name.to_lowercase()] > 1 {
      format!("{} ({})", host.name, host.host_id)
    } else {
      host.name
    };
    routes.push((host.host_id, label));
  }
  routes
}
