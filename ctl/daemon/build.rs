use std::path::PathBuf;

fn main() {
  ctl_core::build_timestamp::emit();
  println!("cargo:rerun-if-changed=build.rs");
  // Packages keep the existing ctld executable slot and carry the matching
  // workers. Plain cargo builds can also run a sibling vpnd.
  bundle("CTL_BUNDLE_VPND", "ctld_embedded_vpnd");
  bundle("CTL_BUNDLE_VPND_WSL", "ctld_embedded_wsl");
}

fn bundle(variable: &str, cfg: &str) {
  println!("cargo:rustc-check-cfg=cfg({cfg})");
  println!("cargo:rerun-if-env-changed={variable}");
  let Some(path) = std::env::var_os(variable).map(PathBuf::from) else {
    return;
  };
  assert!(
    path.is_absolute() && path.is_file(),
    "{variable} must name an absolute path to a built vpnd"
  );
  println!("cargo:rerun-if-changed={}", path.display());
  println!("cargo:rustc-env={variable}={}", path.display());
  println!("cargo:rustc-cfg={cfg}");
}
