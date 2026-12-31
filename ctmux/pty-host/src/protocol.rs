//! The private protocol is independent of `ctmux` and `ctmux_control`. Keep
//! terminal state, executable selection and client policy out of this module.
use super::{Slot, command::Launch, invalid, native};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
  collections::HashMap,
  fs::File,
  io::{self, Read, Write},
  os::windows::io::{AsRawHandle, OwnedHandle},
};

pub(super) const VERSION: u32 = 1;
const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Request {
  version: u32,
  operation: Operation,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Operation {
  Hello,
  Create {
    columns: u16,
    rows: u16,
    launch: Launch,
  },
  Resize {
    id: u64,
    columns: u16,
    rows: u16,
  },
  Close {
    id: u64,
  },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Response {
  Ok,
  Created(Slot),
  Error(String),
}

pub(super) enum Control {
  Remote { requests: File, responses: File },
  Embedded(Consoles),
}

impl Control {
  pub fn exchange(&mut self, operation: Operation) -> io::Result<Response> {
    let (requests, responses) = match self {
      Self::Remote {
        requests,
        responses,
      } => (requests, responses),
      Self::Embedded(owner) => return owner.handle(operation),
    };
    send(
      requests,
      &Request {
        version: VERSION,
        operation,
      },
    )?;
    match receive(responses)? {
      Some(Response::Error(message)) => Err(io::Error::other(message)),
      Some(reply) => Ok(reply),
      None => Err(io::Error::new(
        io::ErrorKind::BrokenPipe,
        "PTY host disconnected",
      )),
    }
  }

  pub fn expect_ok(&mut self, operation: Operation) -> io::Result<()> {
    match self.exchange(operation)? {
      Response::Ok => Ok(()),
      _ => Err(invalid("unexpected PTY host response")),
    }
  }
}

fn send(stream: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
  let bytes = serde_json::to_vec(message)?;
  if bytes.len() > MAX_MESSAGE_BYTES {
    return Err(invalid("PTY host message exceeds limit"));
  }
  let length = u32::try_from(bytes.len()).expect("bounded message");
  stream.write_all(&length.to_le_bytes())?;
  stream.write_all(&bytes)?;
  stream.flush()
}

fn receive<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<Option<T>> {
  let mut header = [0; 4];
  if stream.read(&mut header[..1])? == 0 {
    return Ok(None);
  }
  stream.read_exact(&mut header[1..])?;
  let len = u32::from_le_bytes(header) as usize;
  if !(1..=MAX_MESSAGE_BYTES).contains(&len) {
    return Err(invalid("invalid PTY host message length"));
  }
  let mut bytes = vec![0; len];
  stream.read_exact(&mut bytes)?;
  Ok(Some(serde_json::from_slice(&bytes)?))
}

struct HostedPane {
  // Close the host's own pipe endpoints before closing the pseudoconsole.
  reader: io::PipeReader,
  writer: io::PipeWriter,
  child: OwnedHandle,
  console: native::Console,
}

impl HostedPane {
  fn create(columns: u16, rows: u16, launch: Launch) -> io::Result<Self> {
    let (input, writer) = io::pipe()?;
    let (reader, output) = io::pipe()?;
    let console = native::Console::new(columns, rows, &input, &output)?;
    drop((input, output));
    let child = console.spawn(launch)?;
    Ok(Self {
      reader,
      writer,
      child,
      console,
    })
  }

  fn slot(&self, id: u64) -> io::Result<Slot> {
    Ok(Slot {
      id,
      child_pid: native::pid(&self.child)?,
      child: self.child.as_raw_handle() as usize,
      reader: self.reader.as_raw_handle() as usize,
      writer: self.writer.as_raw_handle() as usize,
    })
  }
}

#[derive(Default)]
pub(super) struct Consoles {
  next_id: u64,
  entries: HashMap<u64, HostedPane>,
}

impl Consoles {
  fn handle(&mut self, operation: Operation) -> io::Result<Response> {
    match operation {
      Operation::Hello => (),
      Operation::Create {
        columns,
        rows,
        launch,
      } => {
        self.next_id = self
          .next_id
          .checked_add(1)
          .ok_or_else(|| invalid("console id exhausted"))?;
        let console = HostedPane::create(columns, rows, launch)?;
        let slot = console.slot(self.next_id)?;
        self.entries.insert(self.next_id, console);
        return Ok(Response::Created(slot));
      }
      Operation::Resize { id, columns, rows } => {
        let pane = self
          .entries
          .get(&id)
          .ok_or_else(|| invalid("unknown console"))?;
        pane.console.resize(columns, rows)?;
      }
      Operation::Close { id } => {
        let pane = self
          .entries
          .remove(&id)
          .ok_or_else(|| invalid("unknown console"))?;
        // Older Windows versions can block ClosePseudoConsole while the
        // daemon drains final output. Keep other consoles responsive.
        std::thread::Builder::new()
          .name("ctmux-conpty-close".into())
          .spawn(move || drop(pane))?;
      }
    }
    Ok(Response::Ok)
  }
}

pub(super) fn serve() -> io::Result<()> {
  dispatch(io::stdin().lock(), io::stdout().lock())
}

fn dispatch(mut requests: impl Read, mut responses: impl Write) -> io::Result<()> {
  let mut consoles = Consoles::default();
  while let Some(request) = receive::<Request>(&mut requests)? {
    if request.version != VERSION {
      return Err(invalid("incompatible PTY host protocol"));
    }
    let response = consoles
      .handle(request.operation)
      .unwrap_or_else(|error| Response::Error(error.to_string()));
    send(&mut responses, &response)?;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  // A freshly installed daemon can talk to a host from an earlier build.
  // Pin both directions independently of the current Rust type definitions.
  #[test]
  fn v1_control_messages_remain_compatible() {
    use serde_json::json;

    assert_eq!(VERSION, 1);
    for operation in [
      json!("hello"),
      json!({"create": {"columns":80, "rows":24,
        "launch":{"exe":[120], "arguments":[120], "directory":null, "environment":[0]}}}),
      json!({"resize":{"id":7, "columns":100, "rows":36}}),
      json!({"close":{"id":7}}),
    ] {
      let wire = json!({"version":1, "operation":operation});
      let request: Request = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(request).unwrap(), wire);
    }
    for wire in [
      json!("ok"),
      json!({"created":{"id":7,"child_pid":11,"child":12,"reader":16,"writer":20}}),
      json!({"error":"invalid console dimensions"}),
    ] {
      let response: Response = serde_json::from_value(wire.clone()).unwrap();
      assert_eq!(serde_json::to_value(response).unwrap(), wire);
    }
  }

  #[test]
  fn incompatible_versions_are_rejected_before_dispatch() {
    let mut bytes = Vec::new();
    send(
      &mut bytes,
      &Request {
        version: 2,
        operation: Operation::Hello,
      },
    )
    .unwrap();
    let mut responses = Vec::new();
    let error = dispatch(bytes.as_slice(), &mut responses).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(responses, b"");
    bytes.clear();
    send(
      &mut bytes,
      &Request {
        version: VERSION,
        operation: Operation::Hello,
      },
    )
    .unwrap();
    dispatch(bytes.as_slice(), &mut responses).unwrap();
    assert_eq!(responses, b"\x04\0\0\0\"ok\"");
  }

  #[test]
  fn eof_is_distinct_from_truncated_or_oversized_control_frames() {
    assert!(receive::<Request>(&mut io::empty()).unwrap().is_none());
    for bytes in [&[1, 0][..], &[1, 0, 0, 0], &[0xff; 4]] {
      assert!(receive::<Request>(&mut &bytes[..]).is_err());
    }
  }
}
