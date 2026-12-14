use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct TestDirectory {
  pub path: PathBuf,
}

impl TestDirectory {
  pub fn new() -> Self {
    // A nested Cargo target directory can exceed the Unix socket path limit
    // before the daemon even appends the control socket suffix.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
      .ancestors()
      .nth(2)
      .expect("daemon crate is under ctmux/")
      .join("target/ctmux-sockets");
    fs::create_dir_all(&root).expect("create socket test root");
    let path = root.join(&Uuid::new_v4().simple().to_string()[..12]);
    fs::DirBuilder::new()
      .mode(0o700)
      .create(&path)
      .expect("create private socket test directory");
    Self { path }
  }
}

impl Drop for TestDirectory {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.path);
  }
}
