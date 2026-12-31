use std::env;

fn main() {
  println!("cargo:rerun-if-changed=build.rs");
  #[cfg(feature = "tailscale")]
  if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
    // The Windows backend in tsnet checks the process manifest before
    // using WinHTTP. Without supportedOS, Windows reports version 6.2.
    embed_manifest::embed_manifest(embed_manifest::new_manifest("vpnd"))
      .expect("embedding the Windows compatibility manifest");
  }
  if cfg!(feature = "openvpn")
    && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
    && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
  {
    // MinGW must see libuuid after the optimized OpenVPN Core objects
    // that reference GUID_DEVCLASS_NET. rustc-link-lib places it first.
    println!("cargo:rustc-link-arg=-luuid");

    // OpenVPN's C++ code needs GCC's emulated TLS. Resolve its pthread
    // references with OpenVPN's winpthread import library before Rust's
    // late libpthread.a can pull in a second copy of the same functions.
    println!("cargo:rustc-link-lib=gcc_eh");
    println!("cargo:rustc-link-arg=-Wl,--undefined=__emutls_get_address");
  }
}
