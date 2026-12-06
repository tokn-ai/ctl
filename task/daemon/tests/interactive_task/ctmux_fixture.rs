use std::{
  io,
  path::{Path, PathBuf},
  process::{ExitStatus, Stdio},
  time::Duration,
};

#[cfg(windows)]
use process_wrap::tokio::{ChildWrapper, CommandWrap, JobObject, KillOnDrop};
use tokio::{process::Command, time::timeout};

const SOCKET: &str = "CTL_TASK_TEST_CTMUX_SOCKET";
const EXIT_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct CtmuxFixture {
  #[cfg(windows)]
  child: Box<dyn ChildWrapper>,
  #[cfg(not(windows))]
  child: tokio::process::Child,
}

impl CtmuxFixture {
  pub(super) fn spawn(socket: &Path, profile: &Path) -> Self {
    let mut command =
      Command::new(std::env::current_exe().expect("interactive task test executable"));
    command
      .args([
        "--exact",
        "ctmux_fixture::serve_daemon_fixture",
        "--ignored",
        "--nocapture",
      ])
      .env(SOCKET, socket)
      .env("CTL_DATA_DIR", profile)
      .stdin(Stdio::null())
      .stdout(Stdio::inherit())
      .stderr(Stdio::inherit())
      .kill_on_drop(true);
    #[cfg(windows)]
    let child = CommandWrap::from(command)
      .wrap(KillOnDrop)
      .wrap(JobObject)
      .spawn()
      .expect("start ctmuxd fixture job");
    #[cfg(not(windows))]
    let child = command.spawn().expect("start ctmuxd fixture process");
    Self { child }
  }

  pub(super) fn is_finished(&mut self) -> bool {
    self
      .child
      .try_wait()
      .expect("inspect ctmuxd fixture process")
      .is_some()
  }

  pub(super) async fn wait(&mut self) {
    let Ok(status) = timeout(EXIT_TIMEOUT, self.wait_for_process()).await else {
      let _ = self.child.start_kill();
      let _ = timeout(Duration::from_secs(5), self.wait_for_process()).await;
      panic!("ctmuxd fixture process did not exit within {EXIT_TIMEOUT:?}");
    };
    let status = status.expect("wait for ctmuxd fixture process");
    assert!(status.success(), "ctmuxd fixture process failed: {status}");
  }

  async fn wait_for_process(&mut self) -> io::Result<ExitStatus> {
    #[cfg(windows)]
    return self.child.inner_mut().wait().await;
    #[cfg(not(windows))]
    self.child.wait().await
  }
}

impl Drop for CtmuxFixture {
  fn drop(&mut self) {
    let _ = self.child.start_kill();
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "owned ctmuxd process for interactive task integration tests"]
async fn serve_daemon_fixture() {
  let socket_path = PathBuf::from(std::env::var_os(SOCKET).expect("ctmuxd fixture socket path"));
  ctmuxd::run(ctmuxd::DaemonConfig {
    socket_path,
    startup_idle_timeout: Duration::from_secs(30),
    ..Default::default()
  })
  .await
  .expect("ctmuxd fixture daemon failed");
}
