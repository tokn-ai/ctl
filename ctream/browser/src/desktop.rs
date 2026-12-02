//! Bind one authenticated WebRTC participant to the host-selected desktop source.
mod capture;
mod video;
#[cfg(test)]
mod xvfb;

use ctream_agent::{
  daemon::{SourceControl, SourceObserver},
  protocol::ObserverEvents,
};
use ctream_client::{
  Client, Session,
  sdk::{Mutation, TurnCommand},
  transport::Local,
};
use ctream_proto::{Element, Target, Window, live};
use serde_json::{Value, json};
use std::{io, path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

#[derive(Clone)]
pub struct Source {
  pub agent: PathBuf,
  pub target: Target,
  pub window: Option<String>,
  pub allow_control: bool,
}

pub struct Screenshot {
  pub width: u32,
  pub height: u32,
  pub png: Vec<u8>,
  // A slow SCTP receiver retains a full PNG until its final chunk drains.
  _permit: tokio::sync::SemaphorePermit<'static>,
}

impl Source {
  fn local(&self) -> Local {
    Local {
      agent: self.agent.clone(),
    }
  }

  pub(super) fn selection(&self) -> Session<Local> {
    let window = self.window.as_ref().map(|id| Window {
      id: id.clone(),
      ..Default::default()
    });
    Client::new(self.local()).session(self.target, window)
  }

  fn command(&self, version: &str, operation: &str) -> io::Result<Command> {
    let mut command = Command::from(self.local().command(&self.agent)?);
    command
      .args([version, operation, &self.target.to_string()])
      .args(&self.window)
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .kill_on_drop(true);
    Ok(command)
  }

  pub async fn attach(
    &self,
    agent_id: &str,
  ) -> io::Result<(SourceObserver, Option<SourceControl>)> {
    self.selection().validate_target()?;
    let observer = SourceObserver::connect_with_events(
      &self.agent,
      agent_id,
      &[(self.target, self.window.clone())],
      ObserverEvents::MouseButtons,
    )
    .await?;
    let control = if self.allow_control {
      Some(
        observer
          .control(self.target, self.window.as_deref())
          .await?,
      )
    } else {
      None
    };
    Ok((observer, control))
  }

  /// All source and identity fields come from the host attachment. Only the operation
  /// and its strictly typed parameters come from the browser.
  pub async fn request(&self, control: &mut Option<SourceControl>, request: Value) -> Value {
    match self.dispatch(control, request).await {
      Ok(reply) => reply,
      Err(error) => failure_reply(&error),
    }
  }

  async fn dispatch(
    &self,
    control: &mut Option<SourceControl>,
    mut request: Value,
  ) -> io::Result<Value> {
    let operation = request
      .get("operation")
      .and_then(Value::as_str)
      .ok_or_else(|| io::Error::other("expected a session operation"))?;
    if matches!(operation, "capabilities" | "elements") {
      if request.as_object().is_none_or(|object| object.len() != 1) {
        return Err(io::Error::other("observation takes no arguments"));
      }
      let selection = self.selection();
      let result = if operation == "capabilities" {
        json!({
          "capture": true,
          "input": self.allow_control && selection.supports_input(),
          "semantics": selection.supports_semantics(),
        })
      } else {
        if !selection.supports_semantics() {
          return Err(io::Error::other(
            "elements require a supported Wayland window",
          ));
        }
        timeout(Duration::from_secs(10), self.elements()).await??
      };
      return Ok(json!({ "ok": true, "result": result }));
    }
    let control = control
      .as_mut()
      .filter(|_| self.allow_control)
      .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "view-only session"))?;
    if matches!(operation, "acquire_turn" | "release_turn") {
      let result = match serde_json::from_value(request)? {
        TurnCommand::AcquireTurn { ttl_ms } => json!({ "turn_id": control.acquire(ttl_ms).await? }),
        TurnCommand::ReleaseTurn { turn_id } => {
          control.release(&turn_id).await?;
          Value::Null
        }
      };
      return Ok(json!({ "ok": true, "result": result }));
    }
    let turn_id: Option<String> = request
      .as_object_mut()
      .and_then(|object| object.remove("turn_id"))
      .map(serde_json::from_value)
      .transpose()?;
    let action: Mutation = serde_json::from_value(request)?;
    let id = control.execute(turn_id.as_deref(), action).await?;
    Ok(json!({ "ok": true, "result": null, "action_id": id }))
  }

  async fn elements(&self) -> io::Result<Value> {
    // Leave room for the request ID and envelope in the 64 KiB control message.
    const LIMIT: usize = 63 * 1024;
    let mut child = self
      .command(ctream_proto::BOUNDS_VERSION, "elements")?
      .spawn()?;
    let mut bytes = Vec::new();
    child
      .stdout
      .take()
      .expect("piped output")
      .take((LIMIT + 1) as u64)
      .read_to_end(&mut bytes)
      .await?;
    if bytes.len() > LIMIT {
      return Err(io::Error::other(
        "elements exceed the control channel limit",
      ));
    }
    if !child.wait().await?.success() {
      return Err(io::Error::other("desktop element query failed"));
    }
    let elements: Vec<Element> = serde_json::from_slice(&bytes)?;
    Ok(serde_json::to_value(elements)?)
  }
}

fn failure_reply(error: &io::Error) -> Value {
  let failure = error
    .get_ref()
    .and_then(|e| e.downcast_ref::<live::ActionFailure>());
  let turn = failure
    .map(|f| &f.source)
    .unwrap_or(error)
    .get_ref()
    .and_then(|e| e.downcast_ref::<live::TurnError>());
  let mut reply = json!({ "ok": false, "error": error.to_string() });
  if let Some(failure) = failure {
    reply["action_id"] = json!(failure.action_id);
  }
  if let Some(turn) = turn {
    reply["code"] = json!(turn.code);
    if let Some(owner) = &turn.owner_id {
      reply["owner_id"] = json!(owner);
    }
  }
  reply
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn observer_cannot_elevate_permissions_or_change_source() {
    let source = Source {
      agent: PathBuf::from("unused"),
      target: Target::X11(1),
      window: None,
      allow_control: false,
    };
    let caps = source
      .request(&mut None, json!({ "operation": "capabilities" }))
      .await;
    assert_eq!(caps["result"]["input"], false);
    for request in [
      json!({ "operation": "acquire_turn" }),
      json!({ "operation": "click" }),
      json!({ "operation": "elements", "window": "another" }),
      json!({ "operation": "capabilities", "turn_id": "another" }),
    ] {
      assert_eq!(source.request(&mut None, request).await["ok"], false);
    }
  }
}
