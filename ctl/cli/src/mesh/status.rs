//! Report only this profile's view. A reachable SSH greeting is independent
//! of both authentication and the last owner-signed revision acknowledged.
use std::sync::Arc;
use std::time::Duration;

use ctl_client::{hosts, ssh_reachability::SshReachabilityState};
use serde::Serialize;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::{
  Error, Machine, State, json,
  policy::{Role, Trust, View},
  routes::{Discovery, Mode, Route},
};

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
  /// Limit the report to one signed group.
  #[arg(long)]
  group: Option<String>,
  /// Show configured routes without contacting endpoints or discovering VPN devices.
  #[arg(long)]
  no_probe: bool,
  #[arg(long)]
  json: bool,
}

#[derive(Serialize)]
struct Report {
  group: Option<String>,
  revision: Option<u64>,
  members: Vec<Row>,
}

#[derive(Serialize)]
struct Row {
  #[serde(flatten)]
  machine: Machine,
  roles: Vec<String>,
  tags: Vec<String>,
  status: &'static str,
  route: Option<String>,
  delivery: Option<&'static str>,
}

impl Row {
  fn new(machine: &Machine, local: Uuid) -> Self {
    Self {
      machine: machine.clone(),
      roles: Vec::new(),
      tags: Vec::new(),
      status: if machine.machine_id == local {
        "local"
      } else {
        "unbound"
      },
      route: None,
      delivery: None,
    }
  }

  fn resolved(&mut self, result: Result<Route, Error>) {
    self.status = match result {
      Ok(route) => {
        self.route = Some(route.method_name);
        match route.reachability {
          Some(SshReachabilityState::Available) => "online",
          Some(SshReachabilityState::Unavailable) => "offline",
          Some(_) => "unknown",
          None => "paired",
        }
      }
      Err(Error::Offline(_)) => "offline",
      Err(Error::Permission) => "blocked",
      Err(Error::Timeout) => "unknown",
      Err(_) => "stale",
    };
  }
}

fn signed_group(state: &State, trust: &Trust, view: &View) -> Report {
  let owner = &trust.authority.data.owner.machine;
  let can_push = trust.owner() || view.require(trust.local(), Role::Replicate).is_ok();
  let mut members = Vec::new();
  for member in &view.members {
    let mut row = Row::new(&member.device.machine, trust.local());
    row.roles = super::policy::role_names(&member.roles);
    row.tags = member.tags.iter().cloned().collect();
    if member.id() != trust.local() && can_push {
      row.delivery = Some(if trust.is_confirmed(view.name(), member.id()) {
        "confirmed"
      } else {
        "unconfirmed"
      });
    }
    members.push(row);
  }
  if view.find(owner.machine_id).is_none() {
    members.push(Row::new(owner, trust.local()));
  }
  if !trust.owner() && view.find(trust.local()).is_none() {
    let mut row = Row::new(&state.local, trust.local());
    row.status = "removed";
    members.push(row);
  }
  for row in &mut members {
    if row.machine.machine_id == owner.machine_id {
      row.roles.insert(0, "owner".into());
    }
    if row.machine.machine_id == trust.local() {
      row.machine.clone_from(&state.local);
    }
  }
  members.sort_by(|a, b| {
    (a.machine.machine_id != trust.local(), &a.machine.name)
      .cmp(&(b.machine.machine_id != trust.local(), &b.machine.name))
  });
  Report {
    group: Some(view.name().into()),
    revision: Some(view.head.data.number),
    members,
  }
}

fn groups(state: &State, group: Option<&str>) -> Result<Vec<Report>, Error> {
  if let Some(trust) = &state.trust {
    if let Some(name) = group {
      return Ok(vec![signed_group(state, trust, trust.group(name)?)]);
    }
    return Ok(
      trust
        .groups
        .iter()
        .map(|v| signed_group(state, trust, v))
        .collect(),
    );
  }
  if group.is_some() {
    return Err(Error::Unmanaged);
  }
  let members = std::iter::once(&state.local)
    .chain(state.peers.iter().map(|p| &p.machine))
    .map(|m| Row::new(m, state.local.machine_id))
    .collect();
  Ok(vec![Report {
    group: None,
    revision: None,
    members,
  }])
}

async fn check_routes(state: State, groups: &mut [Report], mode: Mode) -> Result<(), Error> {
  if !state.peers.iter().any(|p| p.binding.is_some()) {
    return Ok(());
  }
  let state = Arc::new(state);
  let catalog = Arc::new(hosts::load_catalog(&hosts::storage::path()?)?);
  let discovery = Arc::new(Discovery::new());
  let mut checks = JoinSet::new();
  for (i, group) in groups.iter().enumerate() {
    for (j, row) in group.members.iter().enumerate() {
      let id = row.machine.machine_id;
      let Some(binding) = state
        .peers
        .iter()
        .find(|p| p.machine.machine_id == id)
        .and_then(|p| p.binding.clone())
      else {
        continue;
      };
      let state = Arc::clone(&state);
      let catalog = Arc::clone(&catalog);
      let discovery = Arc::clone(&discovery);
      let name = group.group.clone();
      // The shared reachability service bounds simultaneous connections.
      // Include all ordered fallback attempts in a single per-row deadline.
      checks.spawn(async move {
        let inspect = async {
          let session = state.session(name.as_deref())?;
          binding.resolve(&catalog, session, mode, &discovery).await
        };
        let result = tokio::time::timeout(Duration::from_secs(10), inspect)
          .await
          .unwrap_or(Err(Error::Timeout));
        (i, j, result)
      });
    }
  }
  while let Some(result) = checks.join_next().await {
    let (i, j, route) =
      result.map_err(|_| Error::Invalid("A route check stopped unexpectedly."))?;
    groups[i].members[j].resolved(route);
  }
  Ok(())
}

pub(super) async fn show(state: State, options: Options) -> Result<(), Error> {
  let mut groups = groups(&state, options.group.as_deref())?;
  let local = state.local.clone();
  let mode = if options.no_probe {
    Mode::Saved
  } else {
    Mode::Probe
  };
  check_routes(state, &mut groups, mode).await?;
  if options.json {
    return json(&serde_json::json!({ "local": local, "groups": groups }));
  }
  if groups.is_empty() {
    println!("No groups yet. Use ctl mesh grant GROUP self --role control.");
  }
  for group in groups {
    if let (Some(name), Some(revision)) = (&group.group, group.revision) {
      println!("Mesh  {name}  revision {revision}");
    } else {
      println!("Unsigned mesh");
    }
    let rows = group.members.iter().map(|row| {
      [
        row.machine.name.clone(),
        row.roles.join(","),
        row.tags.join(","),
        row.status.into(),
        row.route.clone().unwrap_or_else(|| "-".into()),
        row.delivery.unwrap_or("-").into(),
      ]
    });
    println!(
      "{}",
      crate::table::format(
        ["MACHINE", "ROLES", "TAGS", "STATUS", "ROUTE", "DELIVERY"],
        rows,
      )
    );
    if let Some(name) = group.group
      && group
        .members
        .iter()
        .any(|row| row.delivery == Some("unconfirmed") && row.status != "unbound")
    {
      println!("Push pending updates with ctl mesh sync --push --group {name}.");
    }
  }
  Ok(())
}
