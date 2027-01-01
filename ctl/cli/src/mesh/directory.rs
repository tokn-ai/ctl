use std::collections::HashSet;

use ctl_core::protocol::ProtocolVersion;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Error, Request, VERSION, policy::Trust};

const MAX_PEERS: usize = 256;
const MAX_ROUTES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Machine {
  pub machine_id: Uuid,
  pub name: String,
}

impl Machine {
  pub fn validate(&self) -> Result<(), Error> {
    if self.machine_id.is_nil() {
      return Err(Error::Invalid("Use a nonempty machine ID."));
    }
    Self::validate_name(&self.name)
  }

  pub fn validate_name(name: &str) -> Result<(), Error> {
    if name.is_empty()
      || name.len() > 64
      || name.trim() != name
      || name.starts_with('-')
      || Uuid::parse_str(name).is_ok()
      || !name
        .chars()
        .all(|c| c.is_alphanumeric() || "-_. ".contains(c))
    {
      return Err(Error::Invalid(
        "Use a short machine name using letters, numbers, spaces, dots, underscores or hyphens.",
      ));
    }
    Ok(())
  }
}

// This is the entire replication boundary. Keep local host bindings, account
// identities, SSH keys and provider-specific identifiers out of this type.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Directory {
  pub protocol_version: ProtocolVersion,
  pub source: Machine,
  pub machines: Vec<Machine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
  pub host_id: String,
  pub method_ids: Vec<String>,
  pub remote_id: Option<String>,
}

impl Binding {
  pub fn validate(&self) -> Result<(), Error> {
    let mut ids = HashSet::new();
    if self.host_id.is_empty()
      || self.host_id == "local"
      || !(1..=MAX_ROUTES).contains(&self.method_ids.len())
      || self
        .method_ids
        .iter()
        .any(|id| id.is_empty() || !ids.insert(id))
    {
      return Err(Error::Invalid(
        "Choose one to eight distinct saved SSH methods.",
      ));
    }
    Ok(())
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Peer {
  pub machine: Machine,
  pub binding: Option<Binding>,
}

impl Peer {
  pub fn binding(&self) -> Result<&Binding, Error> {
    self.binding.as_ref().ok_or(Error::Invalid(
      "This machine has no local route. Use ctl mesh pair with a saved host and the expected machine ID.",
    ))
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
  schema: u8,
  pub enabled: bool,
  pub local: Machine,
  pub peers: Vec<Peer>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub pending: Vec<Request>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub trust: Option<Trust>,
}

fn validate_machines<'a>(
  source: &Machine,
  others: impl Iterator<Item = &'a Machine>,
) -> Result<(), Error> {
  source.validate()?;
  let mut ids = HashSet::from([source.machine_id]);
  for machine in others {
    machine.validate()?;
    if !ids.insert(machine.machine_id) || ids.len() > MAX_PEERS + 1 {
      return Err(Error::Invalid(
        "Duplicate machine ID or more than 256 mesh peers.",
      ));
    }
  }
  Ok(())
}

impl State {
  pub fn new(name: String) -> Self {
    Self {
      schema: 1,
      enabled: true,
      local: Machine {
        machine_id: Uuid::new_v4(),
        name,
      },
      peers: Vec::new(),
      pending: Vec::new(),
      trust: None,
    }
  }

  pub fn validate(&self) -> Result<(), Error> {
    if self.schema != 1 {
      return Err(Error::Invalid("Unsupported mesh store version."));
    }
    validate_machines(&self.local, self.peers.iter().map(|peer| &peer.machine))?;
    if let Some(trust) = &self.trust {
      trust.check()?;
      if trust.local() != self.local.machine_id {
        return Err(Error::Identity);
      }
    }
    let mut hosts = HashSet::new();
    for binding in self.peers.iter().filter_map(|peer| peer.binding.as_ref()) {
      binding.validate()?;
      if !hosts.insert(&binding.host_id) {
        return Err(Error::Invalid(
          "That saved host is already paired with another machine.",
        ));
      }
    }
    let mut requests = HashSet::new();
    for request in &self.pending {
      if let Some(trust) = &self.trust {
        request
          .authorize(trust)?
          .require(trust.local(), super::policy::Role::Approve)?;
      } else if request.group().is_some() {
        return Err(Error::Protocol);
      }
      let requester = request.requester.machine_id;
      request.validate(request.target_id)?;
      let target = self.peer(&request.target_id.to_string())?;
      if self.trust.is_none() {
        target.binding()?;
      }
      if requester == self.local.machine_id
        || !requests.insert((request.target_id, requester))
        || requests.len() > 32
      {
        return Err(Error::Invalid(
          "Invalid, duplicate or excessive pending key requests.",
        ));
      }
    }
    Ok(())
  }

  pub fn directory(&self) -> Directory {
    Directory {
      protocol_version: VERSION,
      source: self.local.clone(),
      machines: self.peers.iter().map(|peer| peer.machine.clone()).collect(),
    }
  }

  pub fn peer(&self, selector: &str) -> Result<&Peer, Error> {
    let id = Uuid::parse_str(selector).ok();
    let mut matches = self.peers.iter().filter(|peer| {
      id.map_or_else(
        || peer.machine.name == selector,
        |id| peer.machine.machine_id == id,
      )
    });
    let peer = matches
      .next()
      .ok_or(Error::Invalid("No such mesh peer. Run ctl mesh list."))?;
    if matches.next().is_some() || self.local.name == selector {
      return Err(Error::Invalid(
        "Ambiguous machine name. Use the machine ID.",
      ));
    }
    Ok(peer)
  }

  pub fn pending_index(&self, target: Uuid, requester: Uuid) -> Option<usize> {
    self
      .pending
      .iter()
      .position(|item| item.target_id == target && item.requester.machine_id == requester)
  }

  pub fn enqueue(&mut self, request: Request) -> Result<(), Error> {
    if let Some(index) = self.pending_index(request.target_id, request.requester.machine_id) {
      if self.pending[index] == request {
        return Ok(());
      }
      return Err(Error::Invalid(
        "A different key is awaiting review for this device. Review it first.",
      ));
    }
    self.pending.push(request);
    self.validate()
  }

  /// Only a directly verified peer can update its own name. Transitive
  /// records and offline files can only introduce unbound machines.
  pub fn merge(
    &mut self,
    directory: Directory,
    verified: Option<(Uuid, Binding)>,
  ) -> Result<(), Error> {
    if self.trust.is_some() {
      return Err(Error::Permission);
    }
    if directory.protocol_version != VERSION {
      return Err(Error::Protocol);
    }
    validate_machines(&directory.source, directory.machines.iter())?;
    if let Some((id, binding)) = verified {
      if directory.source.machine_id != id || id == self.local.machine_id {
        return Err(Error::Identity);
      }
      self.peers.retain(|peer| peer.machine.machine_id != id);
      self.peers.push(Peer {
        machine: directory.source,
        binding: Some(binding),
      });
    } else {
      self.learn(directory.source);
    }
    for machine in directory.machines {
      self.learn(machine);
    }
    self.peers.sort_by_key(|peer| peer.machine.machine_id);
    self.validate()
  }

  fn learn(&mut self, machine: Machine) {
    if machine.machine_id != self.local.machine_id
      && !self
        .peers
        .iter()
        .any(|peer| peer.machine.machine_id == machine.machine_id)
    {
      self.peers.push(Peer {
        machine,
        binding: None,
      });
    }
  }
}
