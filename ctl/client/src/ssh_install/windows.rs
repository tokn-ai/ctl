use super::{
  UpdaterUpload, checkout_layout_guard, managed_installation, require_updater_success,
  run_package_install_with_prefix, run_updater_command,
};
use crate::{
  CoreError, RemoteInstallEvent, RemotePlatform, SSH_PROGRAM, SshConnectionOptions, SshInteraction,
  configure_ssh_interaction, prepare_ssh_base_arguments, validate_ssh_target,
};
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use std::io::{self, Write as _};
use std::time::Duration;
use tokio::process::Command;

const INSTALL_SCRIPT: &str = include_str!("windows_install.ps1");
const MARKER: &[u8] = b"ctl-command-v1\n";

fn read_account_id_script() -> String {
  let limit = ctl_proto::MAX_REMOTE_ID_FILE_BYTES;
  let read_limit = limit + 1;
  format!(
    r"
$file = [IO.File]::OpenRead((Join-Path $env:USERPROFILE '.tokn\ctl\remote-id'))
try {{
  $reader = [IO.BinaryReader]::new($file)
  $bytes = $reader.ReadBytes({read_limit})
  if ($bytes.Length -gt {limit}) {{ throw 'Invalid ctl account identity.' }}
  $account = [Text.Encoding]::ASCII.GetString($bytes) -creplace '(?:\r?\n)+\z', ''
}} finally {{ $file.Dispose() }}
"
  )
}

pub(super) fn powershell_command(script: &str) -> io::Result<String> {
  let command = encoded_powershell_command(script);
  if command.len() < 8000 {
    return Ok(command);
  }
  // Windows OpenSSH commonly starts commands through cmd.exe. Compress long
  // scripts rather than exceeding its command-line limit or changing stdin,
  // which must remain the original binary installation stream.
  let mut compressor = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
  compressor.write_all(script.as_bytes())?;
  let encoded = base64::engine::general_purpose::STANDARD.encode(compressor.finish()?);
  let wrapper = format!(
    "$b=[Convert]::FromBase64String('{encoded}');$s=[IO.Compression.GZipStream]::new([IO.MemoryStream]::new($b),[IO.Compression.CompressionMode]::Decompress);$r=[IO.StreamReader]::new($s,[Text.Encoding]::UTF8);try{{&([ScriptBlock]::Create($r.ReadToEnd()));exit $LASTEXITCODE}}catch{{[Console]::Error.WriteLine($_);exit 1}}finally{{$r.Dispose()}}"
  );
  // This wrapper contains only fixed ASCII and base64. A single cmd.exe
  // quoted argument avoids doubling the compressed payload's encoding again.
  let command =
    format!(r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command "{wrapper}""#);
  if command.len() >= 8000 {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "Windows SSH command exceeds its size limit",
    ));
  }
  Ok(command)
}

fn encoded_powershell_command(script: &str) -> String {
  let bytes: Vec<_> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
  let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
  format!("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

pub(crate) async fn windows_ssh_command(
  destination: &str,
  options: &SshConnectionOptions,
  interaction: &SshInteraction,
  script: &str,
) -> Result<Command, CoreError> {
  validate_ssh_target(destination, options)?;
  if options.remote_platform != RemotePlatform::Windows {
    return Err(CoreError::InvalidSshOption("remote_platform".into()));
  }
  let mut command = Command::new(SSH_PROGRAM);
  let extra = configure_ssh_interaction(&mut command, interaction);
  command
    .args(extra)
    .args(prepare_ssh_base_arguments(destination, options, interaction).await?)
    .arg(
      powershell_command(script)
        .map_err(|error| CoreError::InvalidComponentBundle(error.to_string()))?,
    );
  Ok(command)
}

/// Detects the OS architecture of a Windows OpenSSH account.
///
/// # Errors
/// Reports SSH failures and unexpected Windows platform metadata.
pub async fn probe_ssh_windows_platform(
  destination: &str,
  options: &SshConnectionOptions,
  interaction: &SshInteraction,
) -> Result<crate::remote_bundle::Platform, CoreError> {
  let script = r#"
$arch = $env:PROCESSOR_ARCHITEW6432
if (!$arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
[Console]::Out.Write("ctl-command-v1`nctl-platform-v1`nWindows`n$arch`n")
"#;
  let command = windows_ssh_command(destination, options, interaction, script).await?;
  let output = crate::run_marked_fixed_command(command, &[], MARKER).await?;
  let output = std::str::from_utf8(&output).map_err(|_| CoreError::InvalidSshCommandOutput)?;
  crate::remote_bundle::Platform::parse_probe(output)
    .map_err(|_| CoreError::InvalidSshCommandOutput)
}

pub(crate) async fn read_remote_id(
  destination: &str,
  options: &SshConnectionOptions,
  interaction: &SshInteraction,
) -> Result<String, CoreError> {
  let read_account_id = read_account_id_script();
  let script = format!(
    "$ErrorActionPreference = 'Stop'\n{read_account_id}\n[Console]::Out.Write(\"ctl-command-v1`n\" + $account)"
  );
  let command = windows_ssh_command(destination, options, interaction, &script).await?;
  let output = tokio::time::timeout(
    Duration::from_secs(8),
    crate::run_marked_fixed_command(command, &[], MARKER),
  )
  .await
  .map_err(|_| CoreError::InvalidSshCommandOutput)??;
  ctl_proto::parse_remote_id_file(&output)
    .map(str::to_owned)
    .ok_or(CoreError::InvalidSshCommandOutput)
}

pub(crate) fn account_guard(expected: Option<&str>) -> Result<String, CoreError> {
  let Some(expected) = expected else {
    return Ok(String::new());
  };
  if !ctl_proto::valid_remote_id(expected) {
    return Err(CoreError::InvalidSshCommandOutput);
  }
  let read_account_id = read_account_id_script();
  Ok(format!(
    "{read_account_id}\nif (![string]::Equals($account, '{expected}', [StringComparison]::Ordinal)) {{ throw 'The Windows SSH account identity changed.' }}"
  ))
}

pub(super) async fn install(
  destination: &str,
  options: &SshConnectionOptions,
  interaction: &SshInteraction,
  upload: UpdaterUpload<'_>,
  on_progress: impl Fn(RemoteInstallEvent) + Send + Sync,
) -> Result<(), CoreError> {
  let UpdaterUpload {
    updater,
    bundle_id,
    archive,
    expected_account,
    origin,
    keep_default,
  } = upload;
  let (manifest, layout) = managed_installation(archive, bundle_id)?;
  if manifest.target_triple != crate::remote_bundle::WINDOWS_TARGET
    || updater.is_empty()
    || updater.len() > ctl_core::bundle_layout::MAX_FILE_BYTES
  {
    return Err(CoreError::InvalidComponentBundle(
      "expected a complete Windows bundle and updater".into(),
    ));
  }
  let digest = hex::encode(Sha256::digest(updater));
  let account_guard = account_guard(expected_account)?;
  let preparation = updater_preparation(origin, keep_default)?;
  let preflight = preflight_script(
    &manifest.bundle_id,
    &digest,
    &account_guard,
    &preparation,
    keep_default,
  );
  on_progress(RemoteInstallEvent::CheckingRemoteInstallation);
  let command = windows_ssh_command(destination, options, interaction, &preflight).await?;
  let (status, stdout, stderr) = run_updater_command(command, &[], |_| {}).await?;
  let (prefix, require_installed) = match status.code() {
    Some(0) => {
      require_updater_success(status, &stdout, &stderr, b"ctl-install-v1\n")?;
      on_progress(RemoteInstallEvent::Reused);
      return Ok(());
    }
    Some(10) => (&[][..], false),
    Some(11) => (updater, false),
    // The runtime is missing, and the receiver can reuse its installed updater.
    Some(12) => (&[][..], true),
    _ => return require_updater_success(status, &stdout, &stderr, b"ctl-install-v1\n"),
  };
  let script = install_script(
    &digest,
    prefix.len(),
    updater.len(),
    require_installed,
    &account_guard,
    &preparation,
    keep_default,
  );
  let command = windows_ssh_command(destination, options, interaction, &script).await?;
  run_package_install_with_prefix(command, prefix, archive, layout.names(), on_progress).await
}

fn preflight_script(
  bundle_id: &str,
  digest: &str,
  account_guard: &str,
  preparation: &str,
  keep_default: bool,
) -> String {
  let updater_staging = super::updater_staging(RemotePlatform::Windows);
  let keep_default = powershell_boolean(keep_default);
  format!(
    r#"$ErrorActionPreference = 'Stop'
{account_guard}
{updater_staging}
$manager = Find-InstalledUpdater
if (!$manager) {{ exit 11 }}
$reuse = Use-InstalledUpdater $manager {keep_default}
if (!$reuse -and ((& $manager updater-digest) -ne '{digest}')) {{ exit 11 }}
{preparation}
$confirmation = & $manager activate-installed '{bundle_id}' @originArgs
$code = $LASTEXITCODE
if ($code -eq 0) {{
  if ($confirmation -cne 'ctl-install-v1') {{ throw 'ctlup did not confirm activation.' }}
  [Console]::Out.Write("ctl-install-v1`n")
}}
if ($code -eq 10 -and $reuse) {{ exit 12 }}
exit $code"#
  )
}

fn updater_preparation(
  origin: Option<&ctl_core::installations::CatalogOrigin>,
  keep_default: bool,
) -> Result<String, CoreError> {
  let checkout_guard = checkout_layout_guard(RemotePlatform::Windows);
  let mut preparation = format!(
    r#"{checkout_guard}
Assert-CheckoutLayout $manager
$originArgs = @()
$savedPreference = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$preparation = & $manager prepare-install 2>&1
$preparationCode = $LASTEXITCODE
$ErrorActionPreference = $savedPreference
if ($preparationCode -ne 0 -and $preparationCode -ne 2) {{
  throw ('ctlup installation preparation failed: ' + ($preparation -join "`n"))
}}"#
  );
  if keep_default {
    preparation.push_str("\nif (!(Test-KeepDefaultUpdater $manager)) { throw 'Install a current ctlup on the SSH account before retaining builds there.' }\n$originArgs += '--keep-default'");
  }
  let Some(origin) = origin else {
    return Ok(preparation);
  };
  let encoded = crate::installation::encode_catalog_origin(origin)
    .map_err(|error| CoreError::InvalidComponentBundle(error.to_string()))?;
  Ok(format!(
    r#"{preparation}
$origin = '{encoded}'
$savedPreference = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$probe = & $manager catalog-json 2>&1
$probeCode = $LASTEXITCODE
$ErrorActionPreference = $savedPreference
if ($probeCode -eq 0) {{ $originArgs += @('--origin-hex', $origin) }}
elseif ($probeCode -ne 2) {{ throw ('ctlup catalog probe failed: ' + ($probe -join "`n")) }}"#
  ))
}

fn install_script(
  digest: &str,
  prefix_size: usize,
  updater_size: usize,
  require_installed: bool,
  account_guard: &str,
  preparation: &str,
  keep_default: bool,
) -> String {
  INSTALL_SCRIPT
    .replace(
      "__UPDATER_STAGING__",
      super::updater_staging(RemotePlatform::Windows),
    )
    .replace("__ACCOUNT_GUARD__", account_guard)
    .replace("__UPDATER_PREFIX_BYTES__", &prefix_size.to_string())
    .replace("__UPDATER_SIZE__", &updater_size.to_string())
    .replace("__UPDATER_SHA256__", digest)
    .replace("__KEEP_DEFAULT__", powershell_boolean(keep_default))
    .replace(
      "__REQUIRE_INSTALLED_UPDATER__",
      powershell_boolean(require_installed),
    )
    .replace("__UPDATE_PREPARATION__", preparation)
}

fn powershell_boolean(value: bool) -> &'static str {
  if value { "$true" } else { "$false" }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::io::Read as _;

  #[test]
  fn installer_fits_in_the_default_windows_ssh_shell_command_line() {
    let guard = account_guard(Some("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa")).unwrap();
    let script = install_script(
      &"a".repeat(64),
      ctl_core::bundle_layout::MAX_FILE_BYTES,
      ctl_core::bundle_layout::MAX_FILE_BYTES,
      false,
      &guard,
      &updater_preparation(None, false).unwrap(),
      false,
    );
    let command = powershell_command(&script).unwrap();
    assert!(command.len() < 8000);
    assert!(!script.contains("__"));
  }

  #[test]
  fn maximal_provenance_uses_lossless_compression_without_changing_installer_input() {
    let origin = ctl_core::installations::CatalogOrigin {
      channel: "pr-18446744073709551615".into(),
      publication_id: Some("a".repeat(256)),
      built_at: Some("2026-01-02T03:04:05.123456789Z".into()),
    };
    let guard = account_guard(Some("aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa")).unwrap();
    let digest = "a".repeat(64);
    let preparation = updater_preparation(Some(&origin), true).unwrap();
    let preflight = preflight_script(&digest, &digest, &guard, &preparation, true);
    assert!(preflight.contains("if ($code -eq 10 -and $reuse) { exit 12 }"));
    assert!(preflight.contains("$originArgs += '--keep-default'"));
    assert!(powershell_command(&preflight).unwrap().len() < 8000);
    let script = install_script(
      &digest,
      0,
      ctl_core::bundle_layout::MAX_FILE_BYTES,
      true,
      &guard,
      &preparation,
      true,
    );
    assert!(encoded_powershell_command(&script).len() >= 8000);
    assert!(script.contains("$remaining = 0"));
    assert!(
      script.contains("if ($true) { throw 'The installed ctlup changed during the operation.' }")
    );
    assert!(script.contains("Copy-RetainedUpdater $stage $size $sha"));
    let command = powershell_command(&script).unwrap();
    assert!(command.len() < 8000);
    let compressed = command
      .split_once("FromBase64String('")
      .unwrap()
      .1
      .split_once('\'')
      .unwrap()
      .0;
    let compressed = base64::engine::general_purpose::STANDARD
      .decode(compressed)
      .unwrap();
    let mut decoded = String::new();
    flate2::read::GzDecoder::new(compressed.as_slice())
      .read_to_string(&mut decoded)
      .unwrap();
    assert_eq!(decoded, script);
  }
}
