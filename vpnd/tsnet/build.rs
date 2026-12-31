use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
  for path in [
    "bridge.go",
    "exit.go",
    "node.go",
    "socket.go",
    "state.go",
    "go.mod",
    "go.sum",
  ] {
    println!("cargo:rerun-if-changed={path}");
  }
  let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
  let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
  let goos = match os.as_str() {
    "macos" => "darwin",
    other => other,
  };
  let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
  let goarch = match arch.as_str() {
    "x86_64" => "amd64",
    "aarch64" => "arm64",
    "x86" => "386",
    other => other,
  };
  let target_cc = format!("CC_{}", env::var("TARGET").unwrap().replace('-', "_"));
  for var in [&target_cc[..], "CC", "GOFLAGS", "GO"] {
    println!("cargo:rerun-if-env-changed={var}");
  }
  let mut go = Command::new(env::var_os("GO").unwrap_or_else(|| "go".into()));
  if let Some(cc) = env::var_os(target_cc) {
    go.env("CC", cc);
  }
  let archive = out.join("libvpnd_tsnet.a");
  let status = go
    .env("GOOS", goos)
    .env("GOARCH", goarch)
    .env("CGO_ENABLED", "1")
    .env("GOWORK", "off")
    .args([
      "build",
      "-mod=readonly",
      "-buildmode=c-archive",
      "-buildvcs=false",
      "-trimpath",
      "-tags=ts_omit_logtail",
      "-ldflags=-s -w",
      "-o",
    ])
    .arg(&archive)
    .arg(".")
    .status()
    .expect("vpnd's tailscale feature requires Go (see vpnd/README.md)");
  assert!(
    status.success(),
    "could not compile the embedded tsnet library"
  );
  if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
    // Match the name and read-only flags of MSVC's CRT initializers.
    // Otherwise link.exe places Go's writable .ctors outside __xc_a..__xc_z
    // and the first cgo call waits forever for runtime initialization.
    println!("cargo:rerun-if-env-changed=OBJCOPY");
    let converted = Command::new(env::var_os("OBJCOPY").unwrap_or_else(|| "objcopy".into()))
      .args([
        "--rename-section",
        ".ctors=.CRT$XCU,alloc,load,readonly,data,contents",
      ])
      .arg(archive)
      .arg(out.join("vpnd_tsnet.lib"))
      .status()
      .expect("the MSVC build of tsnet needs MinGW objcopy");
    assert!(converted.success(), "could not convert tsnet initializers");
  }
  println!("cargo:rustc-link-search=native={}", out.display());
  println!("cargo:rustc-link-lib=static=vpnd_tsnet");
  if os == "macos" {
    for framework in ["CoreFoundation", "Security"] {
      println!("cargo:rustc-link-lib=framework={framework}");
    }
  }
}
