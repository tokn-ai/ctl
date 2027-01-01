//! A foreground, single-peer invitation for accounts without existing SSH
//! access. Only an explicit invite opens a listener. Neither the local contact
//! address nor any SSH binding is replicated.
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use tokio::{
  net::TcpListener,
  time::{Instant, timeout, timeout_at},
};

use super::{
  Error, INVITE, Machine, State,
  admission::{Begin, Commit, Offer},
  identity::{Signed, digest},
  policy::{self, Authority, Role},
  setup::{self, Membership},
  store,
};
use channel::Channel;
use code::Ticket;

mod channel;
mod code;
mod review;

const EXPIRED: Error =
  Error::Invalid("This invitation expired. Create a new invitation on the owner.");

#[derive(Debug, clap::Args)]
pub(crate) struct Invite {
  #[command(flatten)]
  membership: Membership,
  /// Listen on this local IP only. A terminal can prompt for an interface.
  #[arg(long, value_name = "IP")]
  bind: Option<IpAddr>,
  /// Local TCP port. By default the OS chooses an unused port.
  #[arg(long, default_value_t = 0)]
  port: u16,
  /// Lifetime of the single-use invitation, in seconds.
  #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..=600))]
  ttl: u64,
  /// Also display the private invitation as a QR code.
  #[arg(long)]
  qr: bool,
  /// Admit the first holder of the code without reviewing their device.
  #[arg(long)]
  yes: bool,
}

#[derive(Debug, clap::Args)]
pub(crate) struct Join {
  /// Local machine name for a new profile. Defaults to the device name.
  #[arg(long)]
  name: Option<String>,
  /// Use a 12-digit code instead of pasting the complete invitation.
  #[arg(long, value_name = "IP:PORT")]
  at: Option<SocketAddr>,
  /// Read the invitation or code from a private pipe instead of a hidden prompt.
  #[arg(long)]
  code_stdin: bool,
  /// Also require this independently verified mesh fingerprint.
  #[arg(long, value_name = "SHA256:...")]
  trust: Option<String>,
  /// Accept the inviting owner and roles without a prompt.
  #[arg(long)]
  yes: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Introduction {
  name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
  binding: String,
  begin: Begin,
  authority: Signed<Authority>,
  roles: BTreeSet<Role>,
  tags: BTreeSet<String>,
}

impl Invitation {
  fn describe(&self) -> String {
    let roles = policy::role_names(&self.roles).join(",");
    let tags = self.tags.iter().cloned().collect::<Vec<_>>().join(",");
    if tags.is_empty() {
      roles
    } else {
      format!("{roles} (tags {tags})")
    }
  }

  fn verify(&self, binding: &str, name: &str, pin: Option<&str>) -> Result<(), Error> {
    self.authority.check()?;
    if self.binding != binding
      || self.begin.name != name
      || self.begin.authority != digest(&self.authority)?
    {
      return Err(Error::Identity);
    }
    if let Some(expected) = pin
      && self.authority.data.pin()? != expected
    {
      return Err(Error::Signature);
    }
    if self.roles.is_empty()
      || self.tags.len() > 8
      || !self.tags.iter().all(|tag| policy::label(tag))
    {
      return Err(Error::Protocol);
    }
    Ok(())
  }

  fn verify_membership(&self, next: &State) -> Result<(), Error> {
    let view = next.trust()?.group(&self.begin.group)?;
    let member = view.find(next.local.machine_id).ok_or(Error::Identity)?;
    if member.device.machine != next.local || self.roles != member.roles || self.tags != member.tags
    {
      return Err(Error::Permission);
    }
    let number = view.head.data.number;
    if number == self.begin.number {
      if view.id()? != self.begin.revision {
        return Err(Error::Revision);
      }
    } else if self.begin.number.checked_add(1) != Some(number) {
      return Err(Error::Revision);
    }
    Ok(())
  }
}

pub(super) async fn invite(state: &State, args: Invite) -> Result<(), Error> {
  let session = args.membership.group(state)?;
  if !args.yes && !setup::interactive() {
    return Err(Error::Invalid(
      "Review the joining device in a terminal or use --yes to trust the invitation holder.",
    ));
  }
  let address = code::bind_ip(args.bind)?;
  let key = session.trust.device.signing_key()?;
  let listener = TcpListener::bind((address, args.port)).await?;
  let ticket = Ticket::new(listener.local_addr()?)?;
  let group = session.view.name();
  eprintln!(
    "Inviting one machine to {group} for {} seconds. Keep this invitation private.",
    args.ttl
  );
  if !args.yes {
    eprintln!("Mesh fingerprint  {}", session.trust.authority.data.pin()?);
  }
  eprintln!("Run ctl mesh join on the other machine and paste the line below.");
  eprintln!(
    "Or use ctl mesh join --at \"{}\" and enter only the digits.",
    ticket.address
  );
  let deadline = Instant::now() + Duration::from_secs(args.ttl);
  ticket.display(args.qr)?;
  let channel = timeout_at(deadline, Channel::accept(listener, &ticket.code))
    .await
    .map_err(|_| EXPIRED)??;
  drop(ticket);
  let mut recorded = false;
  let enrolled = timeout_at(
    deadline,
    enroll(state, &args, channel, &key, deadline, &mut recorded),
  )
  .await
  .unwrap_or(Err(EXPIRED));
  if recorded && enrolled.is_err() {
    eprintln!(
      "Membership saved locally. Delivery unconfirmed. Create a fresh invitation with the same roles, tags and machine name to retry."
    );
  }
  let (saved, name) = enrolled?;
  eprintln!("Added {name} to {group}. Delivery confirmed.");
  for hint in setup::delivery_hints(&saved, group)? {
    eprintln!("{hint}");
  }
  Ok(())
}

async fn enroll(
  state: &State,
  args: &Invite,
  mut channel: Channel,
  key: &SigningKey,
  deadline: Instant,
  recorded: &mut bool,
) -> Result<(State, String), Error> {
  let session = args.membership.group(state)?;
  let group = session.view.name();
  let hello: Introduction = channel.receive().await?;
  Machine::validate_name(&hello.name)?;
  // A retry can recover the original ID if the owner saved first. The
  // joining machine must still possess the same device and issuer keys.
  let expected = session
    .view
    .members
    .iter()
    .find(|m| m.device.machine.name == hello.name)
    .map(policy::Member::id);
  let plan = Invitation {
    binding: channel.binding.clone(),
    begin: Begin::new(state, group, INVITE, hello.name, expected)?,
    authority: session.trust.authority.clone(),
    roles: args.membership.roles.iter().copied().collect(),
    tags: args.membership.tags.iter().cloned().collect(),
  };
  let challenge = Signed::new(key, "invitation", plan)?;
  channel.send(&challenge).await?;
  let offer: Signed<Offer> = channel.receive().await?;
  let begin = &challenge.data.begin;
  let next = begin.admit(state, &offer, &challenge, true, &args.membership)?;
  let device = &offer.data.device;
  if !args.yes {
    eprintln!(
      "Compare the device fingerprint on both machines.\n{}",
      device.fingerprint()?
    );
    review::confirm(
      &channel,
      format!(
        "Admit {} to {group} with roles {}?",
        device.machine.name,
        challenge.data.describe()
      ),
    )
    .await?;
  }
  let commit = begin.commit(&next, &offer, key)?;
  // Credential-store calls can block the runtime.
  // Check the absolute deadline again before making the grant durable.
  if Instant::now() >= deadline {
    return Err(EXPIRED);
  }
  store::save(Some(state), &next)?;
  *recorded = true;
  channel.send(&commit).await?;
  let receipt: Signed<String> = channel.receive().await?;
  commit.verify_receipt(device, &receipt)?;
  let saved = super::confirm_delivery(&next, group, device.machine.machine_id)?;
  Ok((saved, device.machine.name.clone()))
}

fn local_name(previous: Option<&State>, args: &Join) -> Result<String, Error> {
  if let Some(previous) = previous {
    if !previous.enabled {
      return Err(Error::Disabled);
    }
    if previous.trust.as_ref().is_some_and(policy::Trust::owner) {
      return Err(Error::Invalid("This profile already owns a signed mesh."));
    }
    if previous.trust.is_none() && (!previous.peers.is_empty() || !previous.pending.is_empty()) {
      return Err(Error::Invalid(
        "This profile has unsigned peers or requests. Review them before using manual enrollment.",
      ));
    }
    if args
      .name
      .as_ref()
      .is_some_and(|name| *name != previous.local.name)
    {
      return Err(Error::Invalid(
        "This profile already has a name. Use ctl mesh rename to change it.",
      ));
    }
    return Ok(previous.local.name.clone());
  }
  let name = args
    .name
    .clone()
    .unwrap_or_else(|| setup::automatic_name("device"));
  Machine::validate_name(&name)?;
  Ok(name)
}

pub(super) async fn join(args: Join) -> Result<(), Error> {
  let previous = store::existing()?;
  let name = local_name(previous.as_ref(), &args)?;
  if !args.yes && !setup::interactive() {
    return Err(Error::Invalid(
      "Review the invitation in a terminal or use --yes to trust its owner.",
    ));
  }
  let ticket = Ticket::read(&args)?;
  let channel = Channel::connect(ticket.address, &ticket.code).await?;
  drop(ticket);
  timeout(
    Duration::from_secs(600),
    receive(previous.as_ref(), name, args, channel),
  )
  .await
  .map_err(|_| EXPIRED)?
}

async fn receive(
  previous: Option<&State>,
  name: String,
  args: Join,
  mut channel: Channel,
) -> Result<(), Error> {
  channel.send(&Introduction { name: name.clone() }).await?;
  let challenge: Signed<Invitation> = channel.receive().await?;
  let plan = &challenge.data;
  plan.verify(&channel.binding, &name, args.trust.as_deref())?;
  challenge.verify(&plan.authority.data.owner.key, "invitation")?;
  let begin = &plan.begin;
  if previous.is_none() && begin.expected.is_some() {
    eprintln!(
      "{name} already belongs to this group. Only its original signing keys can finish enrollment. For a different machine, use a new invitation and choose another name with --name."
    );
  }
  let state = begin.prepare(previous, INVITE)?;
  if !args.yes {
    eprintln!("Mesh fingerprint  {}", plan.authority.data.pin()?);
    review::confirm(
      &channel,
      format!(
        "Join {} on {} as {name} with roles {}?",
        begin.group,
        plan.authority.data.owner.machine.name,
        plan.describe()
      ),
    )
    .await?;
  }
  let (offer, key) = begin.offer(&state, &challenge)?;
  if !args.yes {
    eprintln!(
      "Device fingerprint  {}\nWaiting for the owner to confirm.",
      offer.data.device.fingerprint()?
    );
  }
  channel.send(&offer).await?;
  let commit: Signed<Commit> = channel.receive().await?;
  let (next, receipt) = begin.accept(&state, &offer, commit, &key)?;
  plan.verify_membership(&next)?;
  store::save(previous, &next)?;
  channel.send(&receipt).await.map_err(|_| Error::Invalid(
    "Joined the mesh locally. The receipt could not be delivered. Repeat with a fresh invitation."
  ))?;
  println!(
    "Joined {} as {name}. Check visible machines with ctl mesh status.",
    begin.group
  );
  println!("SSH credentials and routes stay local.");
  if plan.roles.contains(&Role::Control) {
    println!("With SSH access, pair a saved host with ctl mesh pair HOST --expect NAME.");
  }
  Ok(())
}
