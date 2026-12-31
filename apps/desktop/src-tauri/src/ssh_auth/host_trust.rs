//! A Windows OpenSSH askpass invocation is a short-lived copy of this desktop
//! executable. Only OpenSSH's first-use host question may reach the window.

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use ctl_client::SshInteraction;
use ctl_client::caller_auth::host_key_fingerprint;
use tauri::ipc::Channel;
use tokio::time::timeout;

use super::{
  PROMPT_TIMEOUT, PromptContext, SshPromptDto, SshPromptKind, begin_attempt, connection,
  request_response,
};
use crate::error::{CommandErrorDto, CommandResult};

const PIPE_PREFIX: &str = r"\\.\pipe\ctmux-ssh-host-";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Handle the private OpenSSH callback before initializing Tauri or a `WebView`.
#[must_use]
pub fn askpass_exit_code() -> Option<i32> {
  if std::env::var("CTL_SSH_ASKPASS").as_deref() != Ok("1") {
    return None;
  }
  let approved = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .is_ok_and(|runtime| runtime.block_on(askpass()).unwrap_or(false));
  // Never relay arbitrary UI responses to SSH or answer a secret prompt.
  if !approved {
    return Some(1);
  }
  Some(i32::from(writeln!(io::stdout().lock(), "yes").is_err()))
}

async fn askpass() -> Option<bool> {
  if std::env::var_os("SSH_ASKPASS_PROMPT").is_some() {
    return None;
  }
  let message = std::env::args_os().nth(1)?.into_string().ok()?;
  host_key_fingerprint(&message)?;
  let path = std::env::var("CTL_SSH_ASKPASS_SOCKET").ok()?;
  uuid::Uuid::try_parse(path.strip_prefix(PIPE_PREFIX)?).ok()?;
  let token = std::env::var("CTL_SSH_ASKPASS_TOKEN").ok()?;
  uuid::Uuid::try_parse(&token).ok()?;
  let mut pipe = timeout(REQUEST_TIMEOUT, async {
    let mut pipe = ctl_ipc::connect_existing_at(std::path::Path::new(&path))
      .await
      .ok()?;
    ctl_ipc::write_frame(&mut pipe, &(token, message))
      .await
      .ok()?;
    Some(pipe)
  })
  .await
  .ok()??;
  timeout(
    PROMPT_TIMEOUT + REQUEST_TIMEOUT,
    ctl_ipc::read_frame(&mut pipe),
  )
  .await
  .ok()?
  .ok()?
}

#[derive(Clone, Copy)]
pub(crate) enum Operation {
  Connect,
  Install,
}

/// Only explicit operations get a listener. The owner-only named pipe and
/// independent token expire with this attempt, including on cancellation.
pub(crate) async fn run<T, F>(
  window: String,
  attempt_id: String,
  channel: Channel<SshPromptDto>,
  operation: Operation,
  prepare: impl Future<Output = CommandResult<()>>,
  start: impl FnOnce(SshInteraction, PromptContext) -> F,
) -> CommandResult<T>
where
  F: Future<Output = CommandResult<T>>,
{
  let (_guard, context, mut cancelled) = begin_attempt(window, attempt_id, channel)?;
  let connect = async {
    // The VPN has its own startup deadline. Start the SSH clock and expose
    // the askpass endpoint only once the selected route is ready.
    prepare.await?;
    with_prompts(context, operation, start).await
  };
  tokio::select! {
    biased;
    _ = cancelled.changed() => Err(CommandErrorDto::new("ssh_cancelled", "SSH connection cancelled.")),
    result = connect => result,
  }
}

async fn with_prompts<T, F>(
  context: PromptContext,
  operation: Operation,
  start: impl FnOnce(SshInteraction, PromptContext) -> F,
) -> CommandResult<T>
where
  F: Future<Output = CommandResult<T>>,
{
  let socket = PathBuf::from(format!("{PIPE_PREFIX}{}", uuid::Uuid::new_v4()));
  let listener = ctl_ipc::Listener::bind(&socket).map_err(CommandErrorDto::backend)?;
  let token = uuid::Uuid::new_v4().to_string();
  let interaction = SshInteraction::Askpass {
    program: std::env::current_exe().map_err(CommandErrorDto::backend)?,
    socket,
    token: token.clone(),
  };
  let work = start(interaction, context.clone());
  let serve = async {
    loop {
      // Only a verified host prompt suspends the service startup deadline.
      // Installations use their own progress monitor.
      let next = read_prompt(&listener, &token);
      let (mut pipe, message) = match operation {
        Operation::Connect => connection::remote_service(next).await?,
        Operation::Install => next.await?,
      };
      let answer = request_response(Some(&context), SshPromptKind::Confirm, message, None).await;
      let approved = answer.is_some_and(|value| value.as_str() == "yes");
      ctl_ipc::write_frame(&mut pipe, &approved)
        .await
        .map_err(CommandErrorDto::backend)?;
      if !approved {
        return Err(CommandErrorDto::new(
          "ssh_cancelled",
          "SSH host key was not approved.",
        ));
      }
    }
  };
  tokio::select! {
    biased;
    result = work => result,
    result = serve => result,
  }
}

async fn read_prompt(
  listener: &ctl_ipc::Listener,
  expected: &str,
) -> CommandResult<(ctl_ipc::Stream, String)> {
  loop {
    let (mut pipe, ()) = listener.accept().await.map_err(CommandErrorDto::backend)?;
    let request = timeout(
      REQUEST_TIMEOUT,
      ctl_ipc::read_frame::<_, (String, String)>(&mut pipe),
    )
    .await;
    if let Ok(Ok(Some((token, message)))) = request
      && token == expected
      && host_key_fingerprint(&message).is_some()
    {
      return Ok((pipe, message));
    }
  }
}

#[cfg(test)]
mod tests;
