//! A private ctl service broker backed by a second test daemon.
use super::{ClientMessage, JoinSet, Result, ServerMessage, UnixListener};
use std::path::{Path, PathBuf};
use std::sync::{
  Arc,
  atomic::{AtomicUsize, Ordering},
};
use tokio::io::AsyncWriteExt as _;
use tokio::net::UnixStream;

pub(super) const HOST: &str = "fixture-remote";

#[derive(Default)]
struct Observations {
  interactive: AtomicUsize,
  services: AtomicUsize,
}

pub(super) struct Broker {
  task: tokio::task::JoinHandle<()>,
  observed: Arc<Observations>,
}

impl Broker {
  pub(super) fn interactive(&self) -> usize {
    self.observed.interactive.load(Ordering::Acquire)
  }

  pub(super) fn services(&self) -> usize {
    self.observed.services.load(Ordering::Acquire)
  }

  pub(super) async fn shutdown(mut self) {
    self.task.abort();
    if let Err(error) = (&mut self.task).await {
      assert!(error.is_cancelled(), "fixture broker panicked: {error}");
    }
  }

  pub(super) fn start(socket: &Path, upstream: PathBuf, remote_id: String) -> Result<Self> {
    let listener = UnixListener::bind(socket)?;
    let identity = Arc::new(ctl_proto::RemoteIdentity {
      remote_id,
      agent_version: "fixture".into(),
      build: None,
      ctmux_restart_supported: false,
      bundle: None,
      protocols: ctl_proto::agent_protocols(),
    });
    let observed = Arc::<Observations>::default();
    let measurements = observed.clone();
    let task = tokio::spawn(async move {
      let mut clients = JoinSet::new();
      loop {
        tokio::select! {
          accepted = listener.accept() => {
            let (stream, _) = accepted.expect("accept fixture broker connection");
            let identity = Arc::clone(&identity);
            let upstream = upstream.clone();
            let counts = measurements.clone();
            clients.spawn(async move { serve(stream, &upstream, &identity, &counts).await });
          }
          joined = clients.join_next(), if !clients.is_empty() => {
            let result = joined.expect("fixture request exists").expect("fixture request panicked");
            // Leaving the overview cancels in-flight one-shot observations,
            // including clients which have not read the entire reply yet.
            if let Err(error) = result {
              use std::io::{Error, ErrorKind};
              let io = error.downcast_ref::<Error>()
                .or_else(|| error.source()?.downcast_ref::<Error>());
              assert!(io.is_some_and(|io| {
                matches!(io.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset)
              }), "fixture broker request failed: {error:?}");
            }
          }
        }
      }
    });
    Ok(Self { task, observed })
  }
}

impl Drop for Broker {
  fn drop(&mut self) {
    self.task.abort();
  }
}

async fn serve(
  mut stream: UnixStream,
  upstream: &Path,
  identity: &ctl_proto::RemoteIdentity,
  counts: &Observations,
) -> Result<()> {
  let Some(first) = ctl_ipc::read_frame::<_, ClientMessage>(&mut stream).await? else {
    // A quiet connection can be cancelled before its first write.
    return Ok(());
  };
  assert!(matches!(first, ClientMessage::Handshake { .. }));
  ctl_ipc::write_frame(
    &mut stream,
    &ServerMessage::HandshakeAccepted {
      protocol_version: ctl_ipc::PROTOCOL_VERSION,
    },
  )
  .await?;
  while let Some(request) = ctl_ipc::read_frame::<_, ClientMessage>(&mut stream).await? {
    if matches!(request, ClientMessage::EnsureMaster { .. }) {
      counts.interactive.fetch_add(1, Ordering::Release);
    }
    let reply = match request {
      ClientMessage::MasterStatus { target }
      | ClientMessage::EnsureMaster { target }
      | ClientMessage::EnsureMasterQuiet { target } => {
        assert_eq!(target.destination, HOST);
        ServerMessage::MasterReady {
          control_path: "/fixture/remote-master".into(),
        }
      }
      ClientMessage::WatchRecovery { target } => {
        assert_eq!(target.destination, HOST);
        ServerMessage::RecoveryRegistered
      }
      ClientMessage::OpenService {
        target, service, ..
      } => {
        assert_eq!(target.destination, HOST);
        assert_eq!(service, ctl_proto::transport::Service::Ctmux);
        counts.services.fetch_add(1, Ordering::Release);
        ctl_ipc::write_frame(&mut stream, &ServerMessage::ServiceOpened).await?;
        stream.write_all(ctl_proto::IDENTITY_PREFACE).await?;
        {
          let (mut reader, mut writer) = stream.split();
          ctl_proto::accept_identity_contract_with_client(&mut reader, &mut writer).await?;
          ctl_proto::write_identity(&mut writer, identity).await?;
        }
        let mut service = UnixStream::connect(upstream).await?;
        tokio::io::copy_bidirectional(&mut stream, &mut service).await?;
        return Ok(());
      }
      _ => return Err("unexpected mock broker request".into()),
    };
    ctl_ipc::write_frame(&mut stream, &reply).await?;
  }
  Ok(())
}
