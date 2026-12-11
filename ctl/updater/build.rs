fn main() {
  let built_at = ctl_core::build_timestamp::emit();
  let version = env!("CARGO_PKG_VERSION");
  let separator = if version.contains('+') { '.' } else { '+' };
  // Older desktops expect one SemVer token from ctlup --version.
  let stamp = built_at.replace(':', "");
  println!("cargo:rustc-env=CTLUP_VERSION={version}{separator}built.{stamp}");
  ctl_core::ctld_bundle_build::write(std::path::Path::new("ctl/updater"));
}
