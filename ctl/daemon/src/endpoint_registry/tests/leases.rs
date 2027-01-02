use std::time::Duration;

use tokio::net::UnixListener;
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::*;
use crate::target_key;

impl Fixture {
  fn broker(&self, name: &str) -> Arc<State> {
    let socket = self.0.join(name);
    Arc::new(State {
      endpoint_registry: Registry {
        directory: Some(self.0.join("endpoints")),
        ..Registry::for_socket(&socket)
      },
      socket_path: Some(socket),
      ..State::default()
    })
  }

  fn listener(&self, target: &ctl_ipc::SshTarget) -> UnixListener {
    let endpoint = self.broker("ctld").managed_endpoint(target);
    prepare_directory(&self.0.join("masters")).unwrap();
    UnixListener::bind(endpoint.control_path).unwrap()
  }

  async fn commit(&self, target: &ctl_ipc::SshTarget) -> (UnixListener, PathBuf) {
    let state = self.broker("ctld");
    let endpoint = state.managed_endpoint(target);
    let listener = self.listener(target);
    let lease = state
      .private_lease_for_reuse(target, &endpoint)
      .await
      .unwrap();
    let (mut peer, _) = listener.accept().await.unwrap();
    state.adopt(target, &endpoint, None).unwrap();
    let record = state
      .endpoint_registry
      .lease_path(&target_key(target))
      .unwrap();
    assert!(!record.exists(), "adoption precedes authorization commit");
    let (_client, mut server) = ctl_ipc::Stream::pair().unwrap();
    crate::publish_reused_master_ready(&mut server, &state, target, &endpoint, lease, None)
      .await
      .unwrap();
    assert_eq!(fs::metadata(&record).unwrap().mode() & 0o777, 0o600);
    assert!(
      !fs::read_to_string(&record)
        .unwrap()
        .contains(&target.destination)
    );
    state.release_master_leases();
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    (listener, record)
  }
}

async fn recover(state: &Arc<State>) {
  let mut tasks = JoinSet::new();
  state.reclaim_private_masters(&mut tasks);
  while let Some(result) = tasks.join_next().await {
    result.unwrap();
  }
}

#[tokio::test]
async fn repeated_restarts_reclaim_only_committed_private_clients() {
  for configured in [false, true] {
    let mut target = target();
    target.use_ssh_config_master = Some(configured);
    let fixture = Fixture::new();
    let (listener, record) = fixture.commit(&target).await;
    for _ in 0..2 {
      let state = fixture.broker("ctld");
      let serve = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        answer_alive(&mut peer).await;
        peer
      };
      let (mut peer, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(serve, recover(&state))
      })
      .await
      .unwrap();
      let endpoint = state.existing_endpoint(&target).unwrap().unwrap();
      assert!(state.private_masters.lock().unwrap()[&target_key(&target)].matches(&endpoint));
      assert!(
        state
          .private_lease_for_reuse(&target, &endpoint)
          .await
          .unwrap()
          .is_none()
      );
      assert_eq!(
        peer.try_read(&mut [0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
      );
      state.release_master_leases();
      assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
      assert!(record.exists());
    }
  }
}

#[tokio::test]
async fn discovery_hints_and_uncommitted_leases_never_pin_a_master() {
  let fixture = Fixture::new();
  let target = target();
  let state = fixture.broker("ctld");
  let listener = fixture.listener(&target);
  let endpoint = state.managed_endpoint(&target);
  state.adopt(&target, &endpoint, None).unwrap();
  let pending = state
    .private_lease_for_reuse(&target, &endpoint)
    .await
    .unwrap();
  let _ = listener.accept().await.unwrap();
  drop(pending);
  for endpoint in [endpoint, fixture.endpoint()] {
    state.adopt(&target, &endpoint, None).unwrap();
    let next = fixture.broker("ctld");
    let mut tasks = JoinSet::new();
    next.reclaim_private_masters(&mut tasks);
    assert!(tasks.is_empty());
  }
}

#[tokio::test]
async fn missing_or_replaced_sockets_are_forgotten_without_contacting_a_new_owner() {
  for replace in [true, false] {
    let fixture = Fixture::new();
    let target = target();
    let (_old_listener, record) = fixture.commit(&target).await;
    let next = fixture.broker("ctld");
    fs::remove_file(next.private_control_path(&target)).unwrap();
    let listener = replace.then(|| fixture.listener(&target));
    recover(&next).await;
    assert!(next.private_masters.lock().unwrap().is_empty());
    assert!(!record.exists());
    if let Some(listener) = listener {
      assert!(listener.into_std().unwrap().accept().is_err());
    }
  }
}

#[tokio::test]
async fn a_valid_reply_cannot_reclaim_a_replaced_socket() {
  let fixture = Fixture::new();
  let target = target();
  let (listener, record) = fixture.commit(&target).await;
  let next = fixture.broker("ctld");
  let mut tasks = JoinSet::new();
  next.reclaim_private_masters(&mut tasks);
  let (mut peer, _) = timeout(Duration::from_secs(2), listener.accept())
    .await
    .unwrap()
    .unwrap();
  // Wait until the first identity check has passed, then race the reply.
  read_hello(&mut peer).await;
  fs::remove_file(next.private_control_path(&target)).unwrap();
  let replacement = fixture.listener(&target);
  reply_after_hello(&mut peer).await;
  tasks.join_next().await.unwrap().unwrap();
  assert!(next.private_masters.lock().unwrap().is_empty());
  assert!(!record.exists());
  assert!(replacement.into_std().unwrap().accept().is_err());
}

#[tokio::test]
async fn a_dead_listener_does_not_prevent_another_target_from_recovering() {
  let fixture = Fixture::new();
  let live = target();
  let mut dead = target();
  dead.port = Some(2222);
  let (listener, record) = fixture.commit(&live).await;
  let (closed, obsolete) = fixture.commit(&dead).await;
  drop(closed);
  let next = fixture.broker("ctld");
  let serve = async {
    let (mut peer, _) = listener.accept().await.unwrap();
    answer_alive(&mut peer).await;
    peer
  };
  let (_peer, ()) = timeout(Duration::from_secs(3), async {
    tokio::join!(serve, recover(&next))
  })
  .await
  .unwrap();
  assert!(record.exists());
  assert!(!obsolete.exists());
  let leases = next.private_masters.lock().unwrap();
  assert_eq!(leases.len(), 1);
  assert!(leases.contains_key(&target_key(&live)));
}

#[tokio::test]
async fn records_are_bound_to_the_daemon_and_reject_unsafe_or_corrupt_data() {
  let fixture = Fixture::new();
  let target = target();
  let (listener, record) = fixture.commit(&target).await;
  let other = fixture.broker("other");
  assert_ne!(
    other.private_control_path(&target),
    fixture.broker("ctld").private_control_path(&target)
  );
  let mut tasks = JoinSet::new();
  other.reclaim_private_masters(&mut tasks);
  assert!(tasks.is_empty());
  let copied = other
    .endpoint_registry
    .lease_path(&target_key(&target))
    .unwrap();
  fs::copy(&record, &copied).unwrap();
  recover(&other).await;
  assert!(other.private_masters.lock().unwrap().is_empty());
  let next = fixture.broker("ctld");
  fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap();
  recover(&next).await;
  fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
  fs::write(&record, b"not JSON").unwrap();
  recover(&next).await;
  fs::remove_file(&record).unwrap();
  std::os::unix::fs::symlink(&copied, &record).unwrap();
  recover(&next).await;
  assert!(next.private_masters.lock().unwrap().is_empty());
  assert!(listener.into_std().unwrap().accept().is_err());
}

#[tokio::test]
async fn a_disconnect_supersedes_an_in_progress_recovery() {
  let fixture = Fixture::new();
  let target = target();
  let (listener, record) = fixture.commit(&target).await;
  let next = fixture.broker("ctld");
  let mut tasks = JoinSet::new();
  next.reclaim_private_masters(&mut tasks);
  let (mut peer, _) = timeout(Duration::from_secs(2), listener.accept())
    .await
    .unwrap()
    .unwrap();
  read_hello(&mut peer).await;
  // Simulate the old master closing its listener as Disconnect arrives.
  fs::remove_file(next.private_control_path(&target)).unwrap();
  let (_client, mut server) = ctl_ipc::Stream::pair().unwrap();
  timeout(
    Duration::from_secs(1),
    crate::disconnect_master_inner(&mut server, &next, &target),
  )
  .await
  .unwrap()
  .unwrap();
  tasks.join_next().await.unwrap().unwrap();
  assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
  assert!(next.private_masters.lock().unwrap().is_empty());
  assert!(!record.exists());
  let after = fixture.broker("ctld");
  after.reclaim_private_masters(&mut tasks);
  assert!(tasks.is_empty());
}

#[tokio::test(start_paused = true)]
async fn silent_or_invalid_peers_are_never_retained() {
  for response in [
    vec![],
    vec![u32::MAX],
    vec![8, 1, 3],
    vec![8, 1, 4, 12, 0x8000_0005, 0, 0],
    vec![8, 1, 4, 12, 0x8000_0005, 42, 1],
  ] {
    let fixture = Fixture::new();
    let (listener, _) = fixture.commit(&target()).await;
    let next = fixture.broker("ctld");
    let mut tasks = JoinSet::new();
    next.reclaim_private_masters(&mut tasks);
    let (mut peer, _) = listener.accept().await.unwrap();
    read_hello(&mut peer).await;
    for value in response {
      peer.write_u32(value).await.unwrap();
    }
    tasks.join_next().await.unwrap().unwrap();
    assert!(next.private_masters.lock().unwrap().is_empty());
  }
}
