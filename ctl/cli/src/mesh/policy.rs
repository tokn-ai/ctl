//! One writer per mesh. A group revision commits to all its member records.
//! A recipient needs only its visible records. A target can check the caller's
//! record against the same signed revision without learning other controllers.
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use super::{
  Error, MANAGED, State,
  directory::Peer,
  identity::{self, Device, Signed, digest},
};
use ctl_core::protocol::ProtocolVersion;

mod commands;
pub(crate) use commands::{Command, run};

#[derive(
  Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Role {
  Control,
  Target,
  Replicate,
  Route,
  Approve,
}

pub(super) fn role_names<'a>(roles: impl IntoIterator<Item = &'a Role>) -> Vec<String> {
  roles
    .into_iter()
    .map(|r| format!("{r:?}").to_lowercase())
    .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
  // A removal followed by re-admission must invalidate the old grants even
  // on a target which skipped the intermediate revision.
  pub admission: Uuid,
  pub device: Device,
  pub roles: BTreeSet<Role>,
  pub tags: BTreeSet<String>,
}

impl Member {
  pub fn new(device: Device, roles: Vec<Role>, tags: Vec<String>) -> Self {
    Self {
      admission: Uuid::new_v4(),
      device,
      roles: roles.into_iter().collect(),
      tags: tags.into_iter().collect(),
    }
  }

  pub fn id(&self) -> Uuid {
    self.device.machine.machine_id
  }

  pub fn has(&self, role: Role) -> bool {
    self.roles.contains(&role)
  }

  fn validate(&self) -> Result<(), Error> {
    self.device.validate()?;
    if self.admission.is_nil()
      || self.roles.is_empty()
      || self.tags.len() > 8
      || !self.tags.iter().all(|tag| label(tag))
    {
      return Err(Error::Invalid("Supply roles and at most eight short tags."));
    }
    Ok(())
  }

  fn sees(&self, other: &Self) -> bool {
    self.id() == other.id()
      || self.has(Role::Replicate)
      || (self.has(Role::Control)
        && (other.has(Role::Target)
          || other.has(Role::Route)
          || other.has(Role::Approve)
          || other.has(Role::Replicate)))
      || (self.has(Role::Approve) && (other.has(Role::Target) || other.has(Role::Control)))
      || (self.has(Role::Target) && other.has(Role::Approve))
  }
}

pub(super) fn label(value: &str) -> bool {
  (1..=32).contains(&value.len())
    && value.as_bytes()[0].is_ascii_alphanumeric()
    && value
      .bytes()
      .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
  pub root: String,
  pub epoch: u64,
  pub owner: Device,
}

impl Authority {
  pub fn pin(&self) -> Result<String, Error> {
    Ok(format!("SHA256:{}", digest(&self.root)?))
  }
}

impl Signed<Authority> {
  pub(super) fn check(&self) -> Result<(), Error> {
    self.verify(&self.data.root, "authority")?;
    self.data.owner.validate()?;
    if self.data.epoch == 0 || self.data.root == self.data.owner.key {
      return Err(Error::Identity);
    }
    Ok(())
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
  pub group: String,
  pub number: u64,
  // Digest of the recovery-signed authority, including its generation.
  authority: String,
  slots: BTreeMap<String, Slot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
  claim: String,
  // A relay must supply all and only the permitted records.
  visible: usize,
}

impl Revision {
  fn slot(&self, id: Uuid) -> Result<String, Error> {
    digest(&(&self.authority, &self.group, id))
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
  pub head: Signed<Revision>,
  pub members: Vec<Member>,
}

impl View {
  pub fn name(&self) -> &str {
    &self.head.data.group
  }

  pub fn id(&self) -> Result<String, Error> {
    digest(&self.head)
  }

  #[cfg(unix)]
  pub fn includes(&self, claim: &str) -> bool {
    self
      .head
      .data
      .slots
      .values()
      .any(|slot| slot.claim == claim)
  }

  pub fn find(&self, id: Uuid) -> Option<&Member> {
    self.members.iter().find(|member| member.id() == id)
  }

  // IDs also address a removed member, for example when exporting a revocation.
  pub fn member_id(&self, selector: &str) -> Result<Uuid, Error> {
    self.resolve(selector, None)
  }

  fn resolve(&self, selector: &str, owner: Option<&Device>) -> Result<Uuid, Error> {
    if let Ok(id) = Uuid::parse_str(selector) {
      return Ok(id);
    }
    let mut matches = self
      .members
      .iter()
      .map(|m| &m.device)
      .chain(owner.filter(|d| self.find(d.machine.machine_id).is_none()))
      .filter(|d| d.machine.name == selector);
    let member = matches
      .next()
      .ok_or(Error::Invalid("No such group member."))?;
    if matches.next().is_some() {
      return Err(Error::Invalid(
        "Ambiguous machine name. Use the machine ID.",
      ));
    }
    Ok(member.machine.machine_id)
  }

  pub fn require(&self, id: Uuid, role: Role) -> Result<&Member, Error> {
    self
      .find(id)
      .filter(|member| member.has(role))
      .ok_or(Error::Permission)
  }

  // Also used for a caller revealed only for the duration of a request.
  pub fn check_member(&self, member: &Member) -> Result<(), Error> {
    let head = &self.head.data;
    if head
      .slots
      .get(&head.slot(member.id())?)
      .map(|slot| &slot.claim)
      != Some(&digest(member)?)
    {
      return Err(Error::Permission);
    }
    member.validate()
  }

  fn check(&self, authority: &Signed<Authority>, local: &Device) -> Result<(), Error> {
    self.head.verify(&authority.data.owner.key, "group")?;
    let head = &self.head.data;
    if head.authority != digest(authority)?
      || head.number == 0
      || !label(&head.group)
      || head.slots.len() > 64
    {
      return Err(Error::Invalid(
        "Invalid group. Use a short group name and at most 64 members.",
      ));
    }
    let id = local.machine.machine_id;
    let owner = authority.data.owner.matches(local);
    let me = self.find(id);
    let slot = head.slots.get(&head.slot(id)?);
    let expected = if owner {
      head.slots.len()
    } else {
      slot.map_or(0, |s| s.visible)
    };
    if slot.is_some() != me.is_some()
      || me.is_some_and(|m| !m.device.matches(local))
      || expected != self.members.len()
      || self
        .members
        .windows(2)
        .any(|pair| pair[0].id() >= pair[1].id())
    {
      return Err(Error::Identity);
    }
    for member in &self.members {
      self.check_member(member)?;
      if !(owner || me.is_some_and(|m| m.sees(member))) {
        return Err(Error::Permission);
      }
    }
    Ok(())
  }

  fn sign(
    authority: &Signed<Authority>,
    key: &SigningKey,
    group: String,
    number: u64,
    mut members: Vec<Member>,
  ) -> Result<Self, Error> {
    members.sort_by_key(Member::id);
    let mut head = Revision {
      group,
      number,
      authority: digest(authority)?,
      slots: BTreeMap::new(),
    };
    for member in &members {
      let slot = Slot {
        claim: digest(member)?,
        visible: members.iter().filter(|m| member.sees(m)).count(),
      };
      head.slots.insert(head.slot(member.id())?, slot);
    }
    let view = Self {
      head: Signed::new(key, "group", head)?,
      members,
    };
    // Leave room for the authority, caller and signed frame envelope.
    if serde_json::to_vec(&view)?.len() > 56 * 1024 {
      return Err(Error::Invalid(
        "This group exceeds the signed mesh frame limit.",
      ));
    }
    Ok(view)
  }

  fn project(&self, recipient: Uuid, owner: bool) -> Self {
    let viewer = self.find(recipient);
    let members = self
      .members
      .iter()
      .filter(|m| owner || viewer.is_some_and(|v| v.sees(m)))
      .cloned()
      .collect();
    Self {
      head: self.head.clone(),
      members,
    }
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
  pub protocol_version: ProtocolVersion,
  pub authority: Signed<Authority>,
  pub recipient: Uuid,
  pub view: View,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trust {
  pub authority: Signed<Authority>,
  pub device: Device,
  pub groups: Vec<View>,
  // Locally observed signed acknowledgements. Never replicated.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub confirmed: BTreeMap<String, BTreeSet<Uuid>>,
  // One-use, short-lived references to a completed, authenticated shell request.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub tickets: BTreeMap<Uuid, i64>,
}

impl Trust {
  pub(super) fn create(device: Device, root: &SigningKey, epoch: u64) -> Result<Self, Error> {
    let authority = Signed::new(
      root,
      "authority",
      Authority {
        root: identity::public(root),
        epoch,
        owner: device.clone(),
      },
    )?;
    Ok(Self {
      authority,
      device,
      groups: Vec::new(),
      confirmed: BTreeMap::new(),
      tickets: BTreeMap::new(),
    })
  }

  pub fn local(&self) -> Uuid {
    self.device.machine.machine_id
  }

  pub fn owner(&self) -> bool {
    self.device.matches(&self.authority.data.owner)
  }

  pub fn is_confirmed(&self, group: &str, id: Uuid) -> bool {
    self
      .confirmed
      .get(group)
      .is_some_and(|ids| ids.contains(&id))
  }

  pub fn group(&self, name: &str) -> Result<&View, Error> {
    self
      .groups
      .iter()
      .find(|g| g.name() == name)
      .ok_or(Error::Invalid("Unknown mesh group."))
  }

  pub fn select(&self, group: Option<&str>) -> Result<&View, Error> {
    match (group, self.groups.as_slice()) {
      (Some(name), _) => self.group(name),
      (None, [only]) => Ok(only),
      _ => Err(Error::Invalid("Select a signed mesh group with --group.")),
    }
  }

  pub fn device(&self, id: Uuid) -> Result<&Device, Error> {
    if self.authority.data.owner.machine.machine_id == id {
      return Ok(&self.authority.data.owner);
    }
    self
      .groups
      .iter()
      .find_map(|g| g.find(id))
      .map(|m| &m.device)
      .ok_or(Error::Permission)
  }

  pub fn check(&self) -> Result<(), Error> {
    self.authority.check()?;
    self.device.validate()?;
    if self.groups.len() > 32 || self.tickets.len() > 32 {
      return Err(Error::Invalid(
        "Too many mesh groups or pending shell tickets.",
      ));
    }
    let mut groups = BTreeSet::new();
    let mut devices = BTreeMap::<Uuid, &Device>::new();
    let mut keys = BTreeMap::new();
    for device in [&self.device, &self.authority.data.owner]
      .into_iter()
      .chain(
        self
          .groups
          .iter()
          .flat_map(|g| g.members.iter().map(|m| &m.device)),
      )
    {
      let id = device.machine.machine_id;
      if devices
        .insert(id, device)
        .is_some_and(|old| !device.matches(old))
        || keys.insert(&device.key, id).is_some_and(|old| old != id)
        || keys.insert(&device.issuer, id).is_some_and(|old| old != id)
      {
        return Err(Error::Identity);
      }
    }
    for view in &self.groups {
      if !groups.insert(view.name()) {
        return Err(Error::Revision);
      }
      view.check(&self.authority, &self.device)?;
    }
    Ok(())
  }

  pub fn export(&self, group: &str, recipient: Uuid) -> Result<Update, Error> {
    let view = self.group(group)?;
    if !self.owner() {
      view.require(self.local(), Role::Replicate)?;
    }
    Ok(Update {
      protocol_version: MANAGED,
      authority: self.authority.clone(),
      recipient,
      view: view.project(
        recipient,
        recipient == self.authority.data.owner.machine.machine_id,
      ),
    })
  }

  // Repeating an identical grant preserves its admission and all receipts.
  pub(super) fn grant(
    &mut self,
    group: &str,
    member: Member,
    replace: bool,
  ) -> Result<bool, Error> {
    if !self.owner() {
      return Err(Error::Permission);
    }
    member.validate()?;
    let mut members = self
      .group(group)
      .map(|g| g.members.clone())
      .unwrap_or_default();
    if let Some(old) = members.iter().find(|m| m.id() == member.id()) {
      if !old.device.matches(&member.device) {
        return Err(Error::Identity);
      }
      if old.device == member.device && old.roles == member.roles && old.tags == member.tags {
        return Ok(false);
      }
      if !replace {
        return Err(Error::Invalid(
          "This machine already belongs to the group with different settings. Use ctl mesh grant to change its signed name, roles or tags.",
        ));
      }
    }
    members.retain(|m| m.id() != member.id());
    members.push(member);
    self.revise(group.to_owned(), members)?;
    Ok(true)
  }

  fn revise(&mut self, group: String, members: Vec<Member>) -> Result<(), Error> {
    if !self.owner() {
      return Err(Error::Permission);
    }
    let number = self
      .group(&group)
      .map_or(0, |v| v.head.data.number)
      .checked_add(1)
      .ok_or(Error::Revision)?;
    let view = View::sign(
      &self.authority,
      &self.device.signing_key()?,
      group,
      number,
      members,
    )?;
    self.replace(view);
    Ok(())
  }

  fn replace(&mut self, view: View) {
    self.confirmed.remove(view.name());
    self.groups.retain(|v| v.name() != view.name());
    self.groups.push(view);
    self.groups.sort_by(|a, b| a.name().cmp(b.name()));
    self.tickets.clear();
  }
}

impl State {
  pub fn session(&self, group: Option<&str>) -> Result<Option<Session<'_>>, Error> {
    let Some(trust) = &self.trust else {
      return if group.is_some() {
        Err(Error::Unmanaged)
      } else {
        Ok(None)
      };
    };
    let view = trust.select(group)?;
    if !trust.owner() && view.find(trust.local()).is_none() {
      return Err(Error::Permission);
    }
    Ok(Some(Session {
      trust,
      view,
      peers: &self.peers,
    }))
  }

  pub fn trust(&self) -> Result<&Trust, Error> {
    self.trust.as_ref().ok_or(Error::Unmanaged)
  }

  pub fn machine_id(&self, selector: &str, session: Option<Session<'_>>) -> Result<Uuid, Error> {
    if let Some(session) = session {
      return session
        .view
        .resolve(selector, Some(&session.trust.authority.data.owner));
    }
    if let Ok(id) = Uuid::parse_str(selector) {
      return Ok(id);
    }
    Ok(self.peer(selector)?.machine.machine_id)
  }

  pub fn selected_peer(
    &self,
    selector: &str,
    session: Option<Session<'_>>,
  ) -> Result<&Peer, Error> {
    let Some(session) = session else {
      return self.peer(selector);
    };
    let id = self.machine_id(selector, Some(session))?;
    session.peer(id)?;
    self.peer(&id.to_string())
  }

  // Only retain a local route when the same device is still visible. Admission
  // never inherits bindings from unsigned directories or creates a saved host.
  pub(super) fn with_trust(&self, trust: Trust) -> Result<Self, Error> {
    trust.check()?;
    let mut next = self.clone();
    let mut peers = BTreeMap::new();
    for device in std::iter::once(&trust.authority.data.owner).chain(
      trust
        .groups
        .iter()
        .flat_map(|view| view.members.iter().map(|m| &m.device)),
    ) {
      let id = device.machine.machine_id;
      if id != trust.local() {
        let binding = self
          .trust
          .as_ref()
          .and_then(|old| old.device(id).ok())
          .filter(|old| old.matches(device))
          .and_then(|_| {
            self
              .peers
              .iter()
              .find(|p| p.machine.machine_id == id)?
              .binding
              .clone()
          });
        peers.insert(
          id,
          Peer {
            machine: device.machine.clone(),
            binding,
          },
        );
      }
    }
    next.peers = peers.into_values().collect();
    next.pending.retain(|request| {
      request
        .authorize(&trust)
        .and_then(|v| v.require(trust.local(), Role::Approve))
        .is_ok()
        && next
          .peers
          .iter()
          .any(|p| p.machine.machine_id == request.target_id)
    });
    next.trust = Some(trust);
    Ok(next)
  }

  pub fn update(&self, update: Update, pin: Option<&str>) -> Result<Self, Error> {
    if update.protocol_version != MANAGED || update.recipient != self.local.machine_id {
      return Err(Error::Identity);
    }
    update.authority.check()?;
    let authority = &update.authority.data;
    if pin.is_some_and(|expected| authority.pin().as_deref().ok() != Some(expected)) {
      return Err(Error::Signature);
    }
    let mut trust = if let Some(current) = &self.trust {
      let old = &current.authority.data;
      if old.root != authority.root
        || authority.epoch < old.epoch
        || (old.epoch == authority.epoch && current.authority != update.authority)
      {
        return Err(Error::Revision);
      }
      let mut trust = current.clone();
      if authority.epoch > old.epoch {
        trust.authority = update.authority;
        trust.groups.clear();
        trust.confirmed.clear();
      }
      trust
    } else {
      if pin.is_none() || update.view.find(self.local.machine_id).is_none() {
        return Err(Error::Invalid(
          "Join with an invitation for this device and the verified mesh fingerprint.",
        ));
      }
      Trust {
        device: Device::local(&self.local, false)?,
        authority: update.authority,
        groups: Vec::new(),
        confirmed: BTreeMap::new(),
        tickets: BTreeMap::new(),
      }
    };
    update.view.check(&trust.authority, &trust.device)?;
    if let Ok(previous) = trust.group(update.view.name()) {
      if previous == &update.view {
        return Ok(self.clone());
      }
      if update.view.head.data.number <= previous.head.data.number {
        return Err(Error::Revision);
      }
    }
    trust.replace(update.view);
    self.with_trust(trust)
  }
}

#[derive(Clone, Copy)]
pub struct Session<'a> {
  pub peers: &'a [Peer],
  pub trust: &'a Trust,
  pub view: &'a View,
}

impl Session<'_> {
  pub fn require(&self, role: Role) -> Result<(), Error> {
    self.view.require(self.trust.local(), role)?;
    Ok(())
  }

  pub fn peer(&self, id: Uuid) -> Result<&Device, Error> {
    if id != self.trust.authority.data.owner.machine.machine_id && self.view.find(id).is_none() {
      return Err(Error::Permission);
    }
    self.trust.device(id)
  }
}
