//! First enrollment runs inside one strictly checked SSH login to a saved
//! account. Never enable the unsigned peer protocol on the way to joining.
//! Each signature commits to the preceding frame, starting with the version
//! and fresh challenge. Ordinary policy documents retain their 1.0.2 format.
use ctl_core::protocol::ProtocolVersion;
use uuid::Uuid;

use super::{Error, Remote, Route, State, receive, send, store};
use crate::mesh::{
  Binding, Machine, SETUP,
  admission::{Begin, Commit, Offer},
  identity::Signed,
  setup::Add,
};

#[derive(Debug, clap::Args)]
pub(crate) struct Bootstrap {
  #[arg(long)]
  protocol: ProtocolVersion,
  #[arg(long)]
  account: Option<Uuid>,
}

pub(in crate::mesh) async fn serve(args: Bootstrap) -> Result<(), Error> {
  if args.protocol != SETUP {
    return Err(Error::Protocol);
  }
  if let Some(account) = args.account {
    store::verify_account(account)?;
  }
  let mut input = tokio::io::stdin();
  let mut output = tokio::io::stdout();
  let begin: Begin = receive(&mut input).await?;
  let previous = store::existing()?;
  let state = begin.prepare(previous.as_ref(), SETUP)?;
  let (offer, key) = begin.offer(&state, &begin)?;
  send(&mut output, &offer).await?;
  let commit: Signed<Commit> = receive(&mut input).await?;
  let (next, receipt) = begin.accept(&state, &offer, commit, &key)?;
  if let Some(account) = args.account {
    store::verify_account(account)?;
  }
  store::save(previous.as_ref(), &next)?;
  send(&mut output, &receipt).await
}

fn pair(mut next: State, id: Uuid, binding: Binding) -> Result<State, Error> {
  let peer = next
    .peers
    .iter_mut()
    .find(|p| p.machine.machine_id == id)
    .ok_or(Error::Identity)?;
  if peer
    .binding
    .as_ref()
    .is_some_and(|old| old.host_id != binding.host_id)
  {
    return Err(Error::Invalid(
      "This machine already has a different saved host. Use ctl mesh pair to change it.",
    ));
  }
  peer.binding = Some(binding);
  next.validate()?;
  Ok(next)
}

impl Route {
  pub(in crate::mesh) async fn enroll(
    &self,
    state: &State,
    group: &str,
    args: Add,
    binding: Binding,
    expected: Option<Uuid>,
  ) -> Result<(State, Machine), Error> {
    let key = state.trust()?.device.signing_key()?;
    let name = args.name.clone().unwrap_or_else(|| self.host_name.clone());
    let begin = Begin::new(state, group, SETUP, name, expected)?;
    let mut recorded = false;
    let result = self
      .transfer(Remote::Bootstrap, async |input, output| {
        send(output, &begin).await?;
        let offer: Signed<Offer> = receive(input).await?;
        let next = begin.admit(state, &offer, &begin, args.name.is_some(), &args.membership)?;
        let device = &offer.data.device;
        let next = pair(next, device.machine.machine_id, binding)?;
        let commit = begin.commit(&next, &offer, &key)?;
        // Never release a signed revision until its single writer has
        // durably recorded it. A lost receipt can be retried without a fork.
        store::save(Some(state), &next)?;
        recorded = true;
        send(output, &commit).await?;
        let receipt: Signed<String> = receive(input).await?;
        commit.verify_receipt(device, &receipt)?;
        Ok((next, device.machine.clone()))
      })
      .await;
    if recorded && result.is_err() {
      eprintln!(
        "Membership saved locally. Delivery unconfirmed. Repeat the same ctl mesh add command to retry."
      );
    } else if matches!(result, Err(Error::Closed | Error::Protocol)) {
      return Err(Error::Invalid(
        "Could not start mesh enrollment. Check noninteractive SSH access and ctl_mesh 1.0.3 on the saved account. Use manual enrollment with 1.0.2.",
      ));
    }
    result
  }
}
