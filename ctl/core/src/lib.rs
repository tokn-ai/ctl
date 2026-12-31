//! Shared foundations for ctl and ctmux components.

#[cfg(feature = "build-timestamp")]
pub mod build_timestamp;
#[path = "bundles/layout.rs"]
pub mod bundle_layout;
#[cfg(all(feature = "bundles", any(unix, windows)))]
pub mod bundles;
pub mod component;
pub mod component_update;
pub mod connection;
#[cfg(any(feature = "ctld-bundle-build", test))]
pub mod ctld_bundle_build;
#[cfg(feature = "development")]
pub mod development;
#[cfg(feature = "executable")]
pub mod executable;
#[cfg(all(feature = "bundles", any(unix, windows)))]
pub mod installations;
#[cfg(all(feature = "bundles", any(unix, windows)))]
pub mod installed_build_name;
pub mod paths;
pub mod presence;
#[cfg(all(feature = "private-fs", any(unix, windows)))]
pub mod private_fs;
#[cfg(feature = "background-process")]
pub mod process;
pub mod protocol;
#[cfg(feature = "vpn-vault")]
pub mod vpn_vault;
pub mod windows_shell;

#[cfg(any(test, feature = "test-fixtures"))]
pub mod test_fixtures;

#[cfg(feature = "observability")]
pub mod observability;
