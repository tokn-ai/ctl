fn main() {
  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
    println!("cargo:rerun-if-changed=Info.plist");
    let directory = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!(
      "cargo:rustc-link-arg-bin=ctream-preview=-Wl,-sectcreate,__TEXT,__info_plist,{directory}/Info.plist"
    );
  }
}
