use ctl_core::component::{ComponentInfo, ProtocolContract};
use std::io::{self, Write as _};

/// Contracts consumed by this executable, from the same definitions used in negotiation.
pub const CONTRACTS: [ProtocolContract; 13] = ProtocolContract::join(&[
  &ctl_proto::AGENT_CONTRACTS,
  &ctl_ipc::lifecycle::DAEMON_CORE_CONTRACTS,
  &ctmux_ipc::COMPONENT_CONTRACTS,
  &[
    ctl_task_proto::CONTRACT,
    ctl_task_proto::control::CONTRACT,
    ctl_ipc::remote_vpn::CONTRACT,
  ],
]);

/// Writes this build's component metadata to standard output as JSON.
///
/// # Errors
/// Returns an error if the metadata cannot be serialized or written.
pub fn print() -> io::Result<()> {
  let component = ComponentInfo::from_contracts(&CONTRACTS);
  print_json(&component)
}

/// Writes component metadata and the calling executable's build date as JSON.
/// # Errors
/// Returns an error if the metadata cannot be serialized or written.
pub fn print_with_build_date(built_at: &str) -> io::Result<()> {
  print_contracts(&CONTRACTS, built_at)
}

/// Writes the calling executable's contracts and build date as JSON.
///
/// # Errors
/// Returns an error if the metadata cannot be serialized or written.
pub fn print_contracts(contracts: &[ProtocolContract], built_at: &str) -> io::Result<()> {
  let component = ComponentInfo::from_contracts(contracts);
  print_json(&component.with_build_date(built_at))
}

fn print_json(component: &impl serde::Serialize) -> io::Result<()> {
  let mut output = io::stdout().lock();
  serde_json::to_writer(&mut output, component)?;
  writeln!(output)
}
