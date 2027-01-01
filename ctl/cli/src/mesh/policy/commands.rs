use std::path::{Path, PathBuf};

use serde_json::json;
use uuid::Uuid;

use super::{Device, Error, Member, Role, Signed, State, Trust, identity};
use crate::mesh::{input, json, store};

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
  /// Print this profile's signed public device card. Verify its fingerprint separately.
  Identity,
  /// Start a signed mesh and save a new private recovery key for offline storage.
  ///
  /// This replaces unsigned peers, pairings and pending requests. Saved hosts
  /// and installed SSH keys remain. Revoke old grants before switching.
  Create {
    #[arg(long, value_name = "NEW_FILE")]
    recovery_key: PathBuf,
  },
  /// Replace the owner and reset all memberships using the offline recovery key.
  ///
  /// On an unsigned profile, recovery replaces local peers, pairings and pending
  /// requests. Deliver the new signed views to each remaining device.
  Recover {
    #[arg(long)]
    recovery_key: PathBuf,
    /// Higher than every previous owner generation.
    #[arg(long, value_parser = clap::value_parser!(u64).range(2..))]
    epoch: u64,
  },
  /// Admit a device or replace its roles and tags in one group (owner only).
  ///
  /// Supply all roles and tags. Changing the signed name, roles or tags withdraws
  /// the member's previous SSH grants when targets receive the new revision.
  Grant {
    group: String,
    /// Signed device card file, - for stdin, or self for the owner.
    card: PathBuf,
    #[arg(long, value_name = "SHA256:...")]
    fingerprint: Option<String>,
    #[arg(long = "role", value_delimiter = ',', required = true)]
    roles: Vec<Role>,
    #[arg(long = "tag", value_delimiter = ',')]
    tags: Vec<String>,
  },
  /// Sign a group revision without this member. Distribute the update to enforce it.
  Remove { group: String, member: Uuid },
  /// Show the mesh fingerprint, owner generation and visible group memberships.
  Groups {
    #[arg(long)]
    json: bool,
  },
}

fn display(state: &State, as_json: bool) -> Result<(), Error> {
  let trust = state.trust()?;
  let authority = &trust.authority.data;
  let fingerprint = authority.pin()?;
  let groups = trust
    .groups
    .iter()
    .map(|view| {
      json!({
        "group": view.name(),
        "revision": view.head.data.number,
        "confirmed": trust.confirmed.get(view.name()).cloned().unwrap_or_default(),
        "members": view.members,
      })
    })
    .collect::<Vec<_>>();
  if as_json {
    return json(&json!({
      "fingerprint":fingerprint, "epoch":authority.epoch,
      "owner":authority.owner.machine, "local":state.local,
      "groups":groups,
    }));
  }
  println!("Mesh  {fingerprint}");
  println!(
    "Owner  {}  {}  generation {}",
    authority.owner.machine.name, authority.owner.machine.machine_id, authority.epoch
  );
  for group in &trust.groups {
    println!("{}  revision {}", group.name(), group.head.data.number);
    for member in &group.members {
      let roles = member
        .roles
        .iter()
        .map(|r| format!("{r:?}").to_lowercase())
        .collect::<Vec<_>>()
        .join(",");
      let tags = member.tags.iter().cloned().collect::<Vec<_>>().join(",");
      let delivery = if member.id() == trust.local() {
        "local"
      } else if trust
        .confirmed
        .get(group.name())
        .is_some_and(|ids| ids.contains(&member.id()))
      {
        "confirmed"
      } else if trust.owner()
        || group
          .find(trust.local())
          .is_some_and(|m| m.has(Role::Replicate))
      {
        "unconfirmed"
      } else {
        ""
      };
      println!(
        "  {}  {}  {roles}  {tags}  {delivery}",
        member.id(),
        member.device.machine.name
      );
    }
  }
  Ok(())
}

fn save(state: &State, trust: Trust) -> Result<(), Error> {
  let next = state.with_trust(trust)?;
  store::save(Some(state), &next)?;
  display(&next, false)
}

fn grant(
  state: &State,
  group: String,
  card: &Path,
  fingerprint: Option<&str>,
  roles: Vec<Role>,
  tags: Vec<String>,
) -> Result<(), Error> {
  let mut trust = state.trust()?.clone();
  if !trust.owner() {
    return Err(Error::Permission);
  }
  let device = if card == Path::new("self") {
    if fingerprint.is_some() {
      return Err(Error::Invalid("Omit --fingerprint when granting to self."));
    }
    Device::local(&state.local, false)?
  } else {
    let card: Signed<Device> = input(card)?;
    card.check(fingerprint.ok_or(Error::Invalid(
      "Verify the device card and supply --fingerprint.",
    ))?)?;
    card.data
  };
  let member = Member {
    admission: Uuid::new_v4(),
    device,
    roles: roles.into_iter().collect(),
    tags: tags.into_iter().collect(),
  };
  member.validate()?;
  let mut members = trust
    .group(&group)
    .map(|g| g.members.clone())
    .unwrap_or_default();
  if let Some(old) = members.iter().find(|m| m.id() == member.id()) {
    if !old.device.matches(&member.device) {
      return Err(Error::Identity);
    }
    if old.device == member.device && old.roles == member.roles && old.tags == member.tags {
      return display(state, false);
    }
  }
  members.retain(|m| m.id() != member.id());
  members.push(member);
  trust.revise(group, members)?;
  save(state, trust)
}

pub fn run(state: &State, command: Command) -> Result<(), Error> {
  match command {
    Command::Identity => {
      let device = Device::local(&state.local, state.trust.is_none())?;
      if let Some(trust) = &state.trust
        && !trust.device.matches(&device)
      {
        return Err(Error::Identity);
      }
      eprintln!(
        "Verify this device fingerprint on the owner machine: {}",
        device.fingerprint()?
      );
      json(&device.card()?)
    }
    Command::Create { recovery_key } => {
      if state.trust.is_some() {
        return Err(Error::Invalid(
          "This profile already belongs to a signed mesh.",
        ));
      }
      let device = Device::local(&state.local, true)?;
      let root = identity::new_recovery(&recovery_key)?;
      save(state, Trust::create(device, &root, 1)?)
    }
    Command::Recover {
      recovery_key,
      epoch,
    } => {
      let root = identity::recovery(&recovery_key)?;
      if let Some(trust) = &state.trust
        && (identity::public(&root) != trust.authority.data.root
          || epoch <= trust.authority.data.epoch)
      {
        return Err(Error::Revision);
      }
      let device = Device::local(&state.local, state.trust.is_none())?;
      let mut next = Trust::create(device, &root, epoch)?;
      // Never re-authorize devices from a potentially stale backup.
      if let Some(old) = &state.trust {
        for view in &old.groups {
          next.revise(view.name().to_owned(), Vec::new())?;
        }
      }
      save(state, next)
    }
    Command::Grant {
      group,
      card,
      fingerprint,
      roles,
      tags,
    } => grant(state, group, &card, fingerprint.as_deref(), roles, tags),
    Command::Remove { group, member } => {
      let mut trust = state.trust()?.clone();
      let mut members = trust.group(&group)?.members.clone();
      if !members.iter().any(|m| m.id() == member) {
        return Err(Error::Invalid("No such group member."));
      }
      members.retain(|m| m.id() != member);
      trust.revise(group, members)?;
      save(state, trust)?;
      eprintln!(
        "Membership removed locally. Deliver this revision to every replica and target. Existing SSH sessions remain open."
      );
      Ok(())
    }
    Command::Groups { json } => display(state, json),
  }
}
