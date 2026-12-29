use super::*;
use crate::ssh_auth::{cancel, respond};
use tokio::sync::mpsc;

const PROMPT: &str = "The authenticity of host '[example]:2222' can't be established.\r\n\
  ED25519 key fingerprint is SHA256:example.\r\n\
  This key is not known by any other names.\r\n\
  Are you sure you want to continue connecting (yes/no/[fingerprint])? ";

async fn ask(socket: &std::path::Path, token: &str, message: &str) -> Option<bool> {
  let mut pipe = ctl_ipc::connect_existing_at(socket).await.unwrap();
  ctl_ipc::write_frame(&mut pipe, &(token, message))
    .await
    .unwrap();
  ctl_ipc::read_frame(&mut pipe).await.ok().flatten()
}

#[tokio::test]
async fn only_authenticated_host_questions_pause_the_connection_and_reach_the_window() {
  let (tx, mut rx) = mpsc::unbounded_channel();
  let channel = Channel::new(move |body| {
    tx.send(body.deserialize::<serde_json::Value>().unwrap())
      .unwrap();
    Ok(())
  });
  let id = uuid::Uuid::new_v4().to_string();
  let connect = run(
    "connect".into(),
    id.clone(),
    channel,
    Operation::Connect,
    std::future::ready(Ok(())),
    |interaction, context| async move {
      let SshInteraction::Askpass { socket, token, .. } = interaction else {
        panic!()
      };
      assert_eq!(ask(&socket, "wrong token", PROMPT).await, None);
      assert_eq!(
        ask(&socket, &token, "user@example's password: ").await,
        None
      );
      assert_eq!(ask(&socket, &token, PROMPT).await, Some(true));
      assert!(!context.prompt_pending());
      Ok(socket)
    },
  );
  let approve = async {
    let prompt = rx.recv().await.unwrap();
    assert_eq!(prompt["kind"], "confirm");
    assert_eq!(prompt["message"], PROMPT);
    let prompt_id = prompt["prompt_id"].as_str().unwrap();
    // Waiting for a fingerprint comparison may exceed the ten-second startup limit.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(15)).await;
    tokio::time::resume();
    assert!(respond("unrelated", &id, prompt_id, Some("yes".into())).is_err());
    respond("connect", &id, prompt_id, Some("yes".into())).unwrap();
    assert!(respond("connect", &id, prompt_id, Some("yes".into())).is_err());
  };
  let (result, ()) = tokio::join!(connect, approve);
  let socket = result.unwrap();
  assert!(rx.try_recv().is_err());
  assert_eq!(
    respond("connect", &id, "late", None).unwrap_err().code,
    "ssh_attempt_expired"
  );
  // Windows retires the cancelled overlapped accept on the IO completion port.
  timeout(Duration::from_secs(2), async {
    loop {
      tokio::time::sleep(Duration::from_millis(10)).await;
      if ctl_ipc::connect_existing_at(&socket).await.is_err() {
        return;
      }
    }
  })
  .await
  .unwrap();
}

#[tokio::test]
async fn route_startup_precedes_the_ssh_deadline_and_can_be_cancelled() {
  for operation in [Operation::Connect, Operation::Install] {
    let id = uuid::Uuid::new_v4().to_string();
    let attempt = run::<(), _>(
      "vpn".into(),
      id.clone(),
      Channel::new(|_| panic!("unexpected SSH prompt")),
      operation,
      async {
        cancel("vpn", &id);
        std::future::pending().await
      },
      |_, _| async { panic!("launched SSH during VPN setup") },
    );
    let error = timeout(Duration::from_secs(3), attempt)
      .await
      .unwrap()
      .unwrap_err();
    assert_eq!(error.code, "ssh_cancelled");

    let error = run::<(), _>(
      "vpn".into(),
      id,
      Channel::new(|_| panic!("unexpected SSH prompt")),
      operation,
      async {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(20)).await;
        tokio::time::resume();
        Err(CommandErrorDto::new("vpn_sign_in_required", "Sign in"))
      },
      |_, _| async { panic!("launched SSH after VPN failure") },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "vpn_sign_in_required");
  }
}

#[tokio::test]
async fn cancelling_or_declining_an_install_never_approves_a_key() {
  for answer in [None, Some("no"), Some("invalid")] {
    let id = uuid::Uuid::new_v4().to_string();
    let attempt_id = id.clone();
    let channel = Channel::new(move |body| {
      let prompt = body.deserialize::<serde_json::Value>().unwrap();
      if let Some(answer) = answer {
        respond(
          "install",
          &id,
          prompt["prompt_id"].as_str().unwrap(),
          Some(answer.into()),
        )
        .unwrap();
      } else {
        cancel("install", &id);
      }
      Ok(())
    });
    let install = run(
      "install".into(),
      attempt_id,
      channel,
      Operation::Install,
      std::future::ready(Ok(())),
      |interaction, _| async move {
        let SshInteraction::Askpass { socket, token, .. } = interaction else {
          panic!()
        };
        assert_ne!(ask(&socket, &token, PROMPT).await, Some(true));
        std::future::pending::<CommandResult<()>>().await
      },
    );
    let error = timeout(Duration::from_secs(5), install)
      .await
      .unwrap()
      .unwrap_err();
    assert_eq!(error.code, "ssh_cancelled");
  }
}
