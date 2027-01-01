//! Guided setup for signed groups and enrollment through saved SSH accounts.
//! Names and routing preferences stay off the remote command line.
use std::io::{self, IsTerminal as _};
use std::path::PathBuf;

use super::{
  Binding, Error, Machine, State,
  identity::{self, Device},
  policy::{self, Member, Role, Trust},
  store,
};
use crate::table;

#[derive(Debug, clap::Args)]
pub(crate) struct Create {
  /// First group. Omit only for the original, already initialized owner-only setup.
  group: Option<String>,
  /// Local name for a fresh profile. Defaults to the device name or "owner".
  #[arg(long, requires = "group")]
  name: Option<String>,
  /// New private recovery file. A terminal can prompt for its location.
  #[arg(long, value_name = "NEW_FILE")]
  recovery_key: Option<PathBuf>,
  /// Owner's initial roles in this group. Defaults to control,approve.
  #[arg(long = "role", value_delimiter = ',', requires = "group")]
  roles: Vec<Role>,
  /// Discard an existing unsigned directory, its routes and pending requests.
  #[arg(long, requires = "group")]
  replace_unsigned: bool,
}

#[derive(Debug, clap::Args)]
pub(crate) struct Add {
  /// Saved SSH host name or host ID.
  #[arg(value_name = "HOST")]
  saved_host: String,
  /// Name for a new remote profile, defaulting to the saved host name.
  #[arg(long)]
  pub name: Option<String>,
  #[command(flatten)]
  pub(super) membership: Membership,
  /// Saved methods in fallback order. Defaults to the preferred method on first use.
  #[arg(long = "route", value_name = "METHOD")]
  routes: Vec<String>,
  /// Confirm enrollment of this trusted SSH account without a prompt.
  #[arg(long)]
  yes: bool,
}

#[derive(Debug, clap::Args)]
pub(super) struct Membership {
  /// Select a group if this profile has more than one.
  #[arg(long)]
  pub group: Option<String>,
  /// Comma-separated roles for the new member.
  #[arg(long = "role", value_delimiter = ',', default_value = "target")]
  pub roles: Vec<Role>,
  /// Descriptive labels that grant no permissions.
  #[arg(long = "tag", value_delimiter = ',')]
  pub tags: Vec<String>,
  /// Also require this independently verified public device fingerprint.
  #[arg(long, value_name = "SHA256:...")]
  pub fingerprint: Option<String>,
}

impl Membership {
  pub fn group<'a>(&self, state: &'a State) -> Result<policy::Session<'a>, Error> {
    if !state.trust()?.owner() {
      return Err(Error::Permission);
    }
    if self.tags.len() > 8 || !self.tags.iter().all(|tag| policy::label(tag)) {
      return Err(Error::Invalid("Supply at most eight short tags."));
    }
    state
      .session(self.group.as_deref())?
      .ok_or(Error::Unmanaged)
  }
}

pub(super) fn automatic_name(fallback: &str) -> String {
  ctl_core::presence::local_identity("ctl", env!("CARGO_PKG_VERSION"))
    .device_name
    .filter(|name| Machine::validate_name(name).is_ok())
    .unwrap_or_else(|| fallback.to_owned())
}

pub(super) fn interactive() -> bool {
  io::stdin().is_terminal() && io::stderr().is_terminal()
}

pub(super) fn prompt<T>(result: io::Result<T>) -> Result<T, Error> {
  match result {
    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
      Err(Error::Invalid("Cancelled. No changes made."))
    }
    result => Ok(result?),
  }
}

fn recovery_file() -> Result<PathBuf, Error> {
  if !interactive() {
    return Err(Error::Invalid(
      "Supply --recovery-key NEW_FILE when creating a mesh without a terminal.",
    ));
  }
  eprintln!(
    "Anyone with this key can replace the owner. Choose a new file on private storage and keep it offline."
  );
  let path: String = prompt(
    cliclack::input("Private recovery key file")
      .validate(|value: &String| {
        if value.trim().is_empty() {
          Err("Enter a new file path.")
        } else if std::path::Path::new(value.trim()).exists() {
          Err("That path already exists. Choose a new file.")
        } else {
          Ok(())
        }
      })
      .interact(),
  )?;
  Ok(PathBuf::from(path.trim()))
}

fn initial_state(previous: Option<&State>, args: &Create) -> Result<State, Error> {
  if let Some(state) = previous {
    if !state.enabled {
      return Err(Error::Disabled);
    }
    if state.trust.is_some() {
      return Err(Error::Invalid(
        "This profile already belongs to a signed mesh.",
      ));
    }
    if args
      .name
      .as_ref()
      .is_some_and(|name| name != &state.local.name)
    {
      return Err(Error::Invalid(
        "This profile already has a name. Use ctl mesh rename to change it.",
      ));
    }
    if args.group.is_some() && !args.replace_unsigned && !state.peers.is_empty() {
      return Err(Error::Invalid(
        "This profile has unsigned peers. Review old grants and use --replace-unsigned to discard its pairings and requests.",
      ));
    }
    return Ok(state.clone());
  }
  if args.group.is_none() {
    return Err(Error::Disabled);
  }
  // OS device labels can contain punctuation, exceed 64 bytes or look like
  // UUID selectors. Only fall back for a name we picked automatically.
  let name = args.name.clone().unwrap_or_else(|| automatic_name("owner"));
  let state = State::new(name);
  state.validate()?;
  Ok(state)
}

pub(super) fn create(args: Create) -> Result<(), Error> {
  if args
    .group
    .as_deref()
    .is_some_and(|group| !policy::label(group))
  {
    return Err(Error::Invalid(
      "Use a short group name with letters, digits, dots, underscores or hyphens.",
    ));
  }
  let previous = store::existing()?;
  let state = initial_state(previous.as_ref(), &args)?;
  let path = match args.recovery_key {
    Some(path) => path,
    None => recovery_file()?,
  };
  // Do not enable unsigned mode as an intermediate step on a fresh account.
  store::root(true)?;
  let device = Device::local(&state.local, true)?;
  let root = identity::new_recovery(&path)?;
  let mut trust = Trust::create(device.clone(), &root, 1)?;
  if let Some(group) = &args.group {
    let roles = if args.roles.is_empty() {
      vec![Role::Control, Role::Approve]
    } else {
      args.roles
    };
    trust.grant(group, Member::new(device, roles, Vec::new()), false)?;
  }
  let next = state.with_trust(trust)?;
  store::save(previous.as_ref(), &next)?;
  if let Some(group) = args.group {
    println!("Created {group} on {}.", next.local.name);
    println!(
      "Keep {} private and offline.",
      table::text(&path.display().to_string())
    );
    println!("Add a saved SSH host with ctl mesh add HOST --role target.");
    println!("To enroll a controller without SSH, run ctl mesh invite --role control.");
    Ok(())
  } else {
    policy::run(&next, policy::Command::Groups { json: false })
  }
}

pub(super) async fn add(state: &State, args: Add) -> Result<(), Error> {
  let session = args.membership.group(state)?;
  if !args.yes && !interactive() {
    return Err(Error::Invalid(
      "Confirm enrollment in a terminal or pass --yes for a trusted saved SSH account.",
    ));
  }
  let mut binding = Binding::saved(&args.saved_host, &args.routes)?;
  let known = state.peers.iter().find(|p| {
    p.binding
      .as_ref()
      .is_some_and(|old| old.host_id == binding.host_id)
  });
  if let Some(peer) = known {
    let old = peer.binding()?;
    if old.remote_id.is_some() && old.remote_id != binding.remote_id {
      return Err(Error::Identity);
    }
    if args.routes.is_empty() {
      binding.method_ids.clone_from(&old.method_ids);
    }
  }
  let route = binding.select(Some(session)).await?;
  let name = args.name.as_ref().unwrap_or(&route.host_name);
  Machine::validate_name(name)
    .map_err(|_| Error::Invalid("Choose a short mesh machine name with --name."))?;
  if !args.yes {
    let roles = policy::role_names(&args.membership.roles).join(",");
    let question = format!(
      "Enroll saved host {} via {} in {} with roles {roles}?",
      table::text(&route.host_name),
      table::text(&route.method_name),
      session.view.name(),
    );
    if !prompt(cliclack::confirm(question).initial_value(false).interact())? {
      return Err(Error::Invalid("Enrollment cancelled. No changes made."));
    }
  }
  let expected = known.map(|p| p.machine.machine_id);
  let group = session.view.name();
  let (next, device) = route.enroll(state, group, args, binding, expected).await?;
  let saved = super::confirm_delivery(&next, group, device.machine_id)?;
  println!(
    "Added {} to {group} via {}.",
    device.name,
    table::text(&route.method_name)
  );
  for hint in delivery_hints(&saved, group)? {
    println!("{hint}");
  }
  Ok(())
}

pub(super) fn delivery_hints(saved: &State, group: &str) -> Result<Vec<String>, Error> {
  let trust = saved.trust()?;
  let view = trust.group(group)?;
  let mut pending = saved.peers.iter().filter(|p| {
    view.find(p.machine.machine_id).is_some() && !trust.is_confirmed(group, p.machine.machine_id)
  });
  let mut hints = Vec::new();
  if pending.clone().any(|p| p.binding.is_some()) {
    hints.push(format!(
      "Update the other paired members with ctl mesh sync --push --group {group}."
    ));
  }
  if pending.any(|p| p.binding.is_none()) {
    hints.push(format!(
      "Other unpaired members of {group} need a fresh invitation or a signed export."
    ));
  }
  Ok(hints)
}
