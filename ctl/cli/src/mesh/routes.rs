use ctl_client::hosts::{self, ConnectionTargetDto, HostCatalogDocument};
use ctl_client::ssh_reachability::{self, SshReachabilityReason, SshReachabilityState};
use ctl_client::tailscale;
use uuid::Uuid;

use super::{
  Binding, Error,
  policy::{Role, Session},
};

pub(super) struct Route {
  pub target: ConnectionTargetDto,
  pub host_name: String,
  pub method_id: String,
  pub method_name: String,
}

impl Binding {
  pub fn saved(selector: &str, routes: &[String]) -> Result<Self, Error> {
    let catalog = hosts::load_catalog(&hosts::storage::path()?)?;
    let host = &catalog.hosts[crate::host::host_index(&catalog, selector)?];
    let method_id = |name| -> Result<String, Error> {
      Ok(
        host.connection_methods[crate::host::method_index(host, name)?]
          .method_id
          .clone(),
      )
    };
    let method_ids = if routes.is_empty() {
      vec![method_id(None)?]
    } else {
      routes
        .iter()
        .map(|name| method_id(Some(name.as_str())))
        .collect::<Result<_, _>>()?
    };
    let binding = Self {
      host_id: host.host_id.clone(),
      method_ids,
      remote_id: host.remote_info.as_ref().map(|info| info.remote_id.clone()),
    };
    binding.validate()?;
    Ok(binding)
  }

  pub async fn select(&self, session: Option<Session<'_>>) -> Result<Route, Error> {
    let catalog = hosts::load_catalog(&hosts::storage::path()?)?;
    self.resolve(&catalog, session).await
  }

  async fn resolve(
    &self,
    catalog: &HostCatalogDocument,
    session: Option<Session<'_>>,
  ) -> Result<Route, Error> {
    let host = catalog
      .hosts
      .iter()
      .find(|host| host.host_id == self.host_id)
      .ok_or(Error::StaleRoute)?;
    if let Some(expected) = &self.remote_id
      && host
        .remote_info
        .as_ref()
        .is_none_or(|info| info.remote_id != *expected)
    {
      return Err(Error::Identity);
    }
    // Never reinterpret a deleted stable ID as a name, DNS address or SSH alias.
    let methods = self
      .method_ids
      .iter()
      .map(|id| {
        host
          .connection_methods
          .iter()
          .find(|method| method.method_id == *id)
          .ok_or(Error::StaleRoute)
      })
      .collect::<Result<Vec<_>, _>>()?;

    let mut devices = None;
    let mut skipped = Vec::new();
    for method in methods {
      let mut resolved = hosts::resolve(catalog, &self.host_id, Some(&method.method_id))?;
      if let Some(session) = session
        && !session.permits_hops(&resolved.target)
      {
        skipped.push(format!(
          "{} (requires a paired gateway with the route role)",
          crate::table::text(&method.name)
        ));
        continue;
      }
      if resolved.requires_tailscale() {
        let devices = if let Some(devices) = &devices {
          devices
        } else {
          let mut current = tailscale::discover_devices().await.devices;
          current.retain(|device| device.online != Some(false));
          devices.insert(current)
        };
        if let Err(error) = resolved.resolve_tailscale(devices) {
          if error.code != "tailscale_unavailable" {
            return Err(error.into());
          }
          skipped.push(format!(
            "{} (Tailscale unavailable)",
            crate::table::text(&method.name)
          ));
          continue;
        }
      }
      // An inconclusive check (including an authenticated gateway) keeps
      // its place. Once SSH starts, no failure can trigger another login.
      let check = ssh_reachability::probe_for_connection(&resolved.target.to_ssh_target()?).await;
      if check.state == SshReachabilityState::Unavailable
        || check.reason == Some(SshReachabilityReason::VpnDisconnected)
      {
        skipped.push(format!(
          "{} ({})",
          crate::table::text(&method.name),
          crate::table::text(check.message.as_deref().unwrap_or("offline"))
        ));
        continue;
      }
      if !skipped.is_empty() {
        eprintln!(
          "ctl mesh: skipped {}. Using {}.",
          skipped.join(", "),
          crate::table::text(&method.name)
        );
      }
      return Ok(Route {
        target: resolved.target,
        host_name: host.name.clone(),
        method_id: method.method_id.clone(),
        method_name: method.name.clone(),
      });
    }
    Err(Error::Offline(skipped.join(", ")))
  }
}

impl Route {
  pub fn account(&self) -> Result<Option<Uuid>, Error> {
    self
      .target
      .agent_identity()
      .map(|info| Uuid::parse_str(&info.remote_id).map_err(|_| Error::Identity))
      .transpose()
  }
}

impl Session<'_> {
  // Saved host hops, including nested hops, keep the stable host/method IDs
  // assigned by the catalog resolver. Local VPN transport is independent.
  fn permits_hops(&self, target: &ConnectionTargetDto) -> bool {
    let ConnectionTargetDto::Ssh { gateways, .. } = target else {
      return false;
    };
    gateways.iter().all(|hop| {
      hop.kind == ctl_ipc::GatewayKind::Vpn
        || self.peers.iter().any(|peer| {
          let Some(binding) = &peer.binding else {
            return false;
          };
          self
            .view
            .require(peer.machine.machine_id, Role::Route)
            .is_ok()
            && binding
              .method_ids
              .iter()
              .any(|method| hop.gateway_id == format!("host:{}:{method}", binding.host_id))
            && binding.remote_id.as_ref().is_none_or(|pin| {
              hop
                .remote_info
                .as_ref()
                .is_some_and(|info| *pin == info.remote_id)
            })
        })
    })
  }
}
