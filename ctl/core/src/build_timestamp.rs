use std::env::{self, VarError};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Emits and returns the executable package's UTC build timestamp as `CTL_BUILT_AT`.
///
/// # Panics
///
/// Panics if the timestamp cannot be represented as RFC 3339.
#[expect(
  clippy::must_use_candidate,
  reason = "build scripts may need only the Cargo directives written to stdout"
)]
pub fn emit() -> String {
  println!("cargo:rerun-if-changed=src");
  println!("cargo:rerun-if-changed=Cargo.toml");
  println!("cargo:rerun-if-env-changed=CTL_BUILD_EPOCH");
  // The release timestamp only needs to invalidate our executables. Native
  // dependencies can track SOURCE_DATE_EPOCH as an input to their own builds.
  let (variable, value) = match env::var("CTL_BUILD_EPOCH") {
    Err(VarError::NotPresent) => {
      println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
      ("SOURCE_DATE_EPOCH", env::var("SOURCE_DATE_EPOCH"))
    }
    value => ("CTL_BUILD_EPOCH", value),
  };
  let built_at = match value {
    Ok(value) => {
      let epoch = value
        .parse::<u64>()
        .ok()
        .and_then(|seconds| i64::try_from(seconds).ok())
        .unwrap_or_else(|| panic!("{variable} must be a nonnegative Unix timestamp in seconds"));
      OffsetDateTime::from_unix_timestamp(epoch)
        .unwrap_or_else(|_| panic!("{variable} is outside the supported date range"))
    }
    Err(VarError::NotPresent) => OffsetDateTime::now_utc(),
    Err(VarError::NotUnicode(_)) => panic!("{variable} must be valid UTF-8"),
  };
  let built_at = built_at
    .replace_nanosecond(0)
    .expect("zero is a valid nanosecond")
    .format(&Rfc3339)
    .expect("build timestamp must fit RFC 3339");
  println!("cargo:rustc-env=CTL_BUILT_AT={built_at}");
  built_at
}
