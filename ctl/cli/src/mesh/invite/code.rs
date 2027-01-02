//! A local contact address and single-use secret. This value is never a CLI
//! argument, a saved route, a log field or part of the replicated directory.
use std::collections::BTreeMap;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::net::{IpAddr, SocketAddr};

use qrcode::{QrCode, render::unicode::Dense1x2};
use zeroize::Zeroizing;

use super::{Error, INVITE, Join, setup};

const INPUT: Error =
  Error::Invalid("Paste the invitation line, or use --at IP:PORT and enter the 12-digit code.");
const ENDPOINT: Error = Error::Invalid("Choose a specific unicast IP address for this invitation.");

fn usable(ip: IpAddr) -> bool {
  !ip.is_unspecified()
    && !ip.is_multicast()
    && match ip {
      IpAddr::V4(v4) => !v4.is_broadcast(),
      IpAddr::V6(v6) => !v6.is_unicast_link_local() && v6.to_ipv4_mapped().is_none(),
    }
}

pub(super) fn bind_ip(explicit: Option<IpAddr>) -> Result<IpAddr, Error> {
  if let Some(ip) = explicit {
    return usable(ip).then_some(ip).ok_or(ENDPOINT);
  }
  if !setup::interactive() {
    return Err(Error::Invalid(
      "Choose a local IP address with --bind when inviting without a terminal.",
    ));
  }
  let mut addresses = BTreeMap::new();
  for interface in if_addrs::get_if_addrs()? {
    let ip = interface.ip();
    if usable(ip) && interface.is_oper_up() && !interface.is_loopback() {
      addresses.insert(ip, crate::table::text(&interface.name));
    }
  }
  let mut select = cliclack::select("Choose an address the joining machine can reach");
  for (ip, label) in addresses {
    select = select.item(ip, ip.to_string(), label);
  }
  let local = IpAddr::from([127, 0, 0, 1]);
  setup::prompt(
    select
      .item(local, local.to_string(), "This computer or a local tunnel")
      .interact(),
  )
}

pub(super) struct Ticket {
  pub address: SocketAddr,
  pub code: Zeroizing<String>,
}

impl Ticket {
  pub fn new(address: SocketAddr) -> Result<Self, Error> {
    let mut code = Zeroizing::new(String::with_capacity(12));
    // Reject the last six byte values so every digit is equally likely.
    let mut random = Zeroizing::new([0u8; 16]);
    while code.len() < 12 {
      getrandom::fill(random.as_mut())
        .map_err(|_| Error::Invalid("Could not create an invitation code."))?;
      for &byte in random.iter() {
        if byte < 250 && code.len() < 12 {
          code.push(char::from(b'0' + byte % 10));
        }
      }
    }
    Ok(Self { address, code })
  }

  fn parse(input: &str, at: Option<SocketAddr>) -> Result<Self, Error> {
    let input = input.trim();
    let (address, digits) = if let Some(ticket) = input.strip_prefix("ctl-mesh/") {
      let (version, ticket) = ticket.split_once('/').ok_or(INPUT)?;
      if version != INVITE.to_string() {
        return Err(Error::Invalid(
          "Incompatible invitation. Both machines need ctl_mesh 1.0.4.",
        ));
      }
      let (endpoint, digits) = ticket.split_once('/').ok_or(INPUT)?;
      let address = endpoint.parse::<SocketAddr>().map_err(|_| INPUT)?;
      if at.is_some_and(|other| other != address) {
        return Err(Error::Invalid("The invitation address differs from --at."));
      }
      (address, digits)
    } else {
      (at.ok_or(INPUT)?, input)
    };
    if !usable(address.ip()) || address.port() == 0 {
      return Err(ENDPOINT);
    }
    if digits.len() != 12
      && !(digits.len() == 14 && digits.as_bytes()[4] == b'-' && digits.as_bytes()[9] == b'-')
    {
      return Err(INPUT);
    }
    let code = Zeroizing::new(digits.replace('-', ""));
    if code.len() != 12 || !code.bytes().all(|b| b.is_ascii_digit()) {
      return Err(INPUT);
    }
    Ok(Self { address, code })
  }

  pub fn read(args: &Join) -> Result<Self, Error> {
    let input = if args.code_stdin {
      if io::stdin().is_terminal() {
        return Err(Error::Invalid(
          "Omit --code-stdin to enter the invitation privately in a terminal.",
        ));
      }
      // Consume a single line. A pipe from a running inviter stays open until
      // enrollment completes, so waiting for EOF would deadlock both ends.
      let mut line = Zeroizing::new(String::new());
      io::stdin()
        .lock()
        .take(129)
        .read_line(&mut line)
        .map_err(|_| INPUT)?;
      if line.len() > 128 {
        return Err(INPUT);
      }
      line
    } else {
      if !setup::interactive() {
        return Err(Error::Invalid(
          "Use --code-stdin to read the invitation from a private pipe.",
        ));
      }
      let label = if args.at.is_some() {
        "One-time code"
      } else {
        "Paste the invitation line"
      };
      Zeroizing::new(setup::prompt(cliclack::password(label).interact())?)
    };
    Self::parse(&input, args.at)
  }

  pub fn display(&self, qr: bool) -> Result<(), Error> {
    let line = Zeroizing::new(format!(
      "ctl-mesh/{INVITE}/{}/{}-{}-{}",
      self.address,
      &self.code[..4],
      &self.code[4..8],
      &self.code[8..],
    ));
    if qr {
      let image = QrCode::new(line.as_bytes())
        .map_err(|_| Error::Invalid("Could not render the invitation QR code."))?
        .render::<Dense1x2>()
        .build();
      for row in image.lines() {
        if io::stderr().is_terminal() {
          eprintln!("\x1b[30;107m{row}\x1b[0m");
        } else {
          eprintln!("{row}");
        }
      }
    }
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", line.as_str())?;
    stdout.flush()?;
    Ok(())
  }
}
