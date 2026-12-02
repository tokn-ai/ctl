use super::{
  attribution::fixture_window,
  host::{HostFixture, Process, TEST_SSH, activity_details},
  wait_for,
};
use std::{
  env,
  error::Error,
  io::{BufRead, BufReader, Write},
  path::Path,
  process::Stdio,
};
use x11rb::{
  COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE,
  connection::Connection,
  protocol::{
    Event,
    xproto::{ConnectionExt as _, CreateWindowAux, KeyButMask, WindowClass},
  },
};

#[test]
#[ignore = "requires the disposable X11 session and Bun in docker/ctream"]
fn sdk_mouse_button_holds_across_observations_and_releases_on_interruption()
-> Result<(), Box<dyn Error>> {
  let fixture = HostFixture::new("mouse-button")?;
  let _daemon = fixture.daemon()?;
  let display = env::var("CTREAM_TEST_X11")?;
  let (conn, screen) = x11rb::connect(Some(&display))?;
  let screen = &conn.setup().roots[screen];
  // Keep every press on a fixture surface so window-manager bindings cannot
  // open a menu or grab the pointer while the test is measuring device state.
  let canvas = conn.generate_id()?;
  conn
    .create_window(
      COPY_DEPTH_FROM_PARENT,
      canvas,
      screen.root,
      120,
      100,
      560,
      360,
      0,
      WindowClass::INPUT_OUTPUT,
      COPY_FROM_PARENT,
      &CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(screen.white_pixel),
    )?
    .check()?;
  conn.map_window(canvas)?.check()?;
  conn
    .warp_pointer(NONE, screen.root, 0, 0, 0, 0, 300, 230)?
    .check()?;
  let left = KeyButMask::BUTTON1;
  let middle = KeyButMask::BUTTON2;
  let right = KeyButMask::BUTTON3;
  let up = KeyButMask::default();
  let pointer = || -> Result<_, Box<dyn Error>> {
    let state = conn.query_pointer(screen.root)?.reply()?;
    Ok((
      (state.root_x, state.root_y),
      state.mask & (left | middle | right),
    ))
  };
  let manage = |operation| -> Result<(), Box<dyn Error>> {
    let output = fixture.command().args(["daemon", operation]).output()?;
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
  };
  let mut sdk = Process::start(
    fixture
      .command_for(Path::new("timeout"))
      .args([
        "25s",
        "bun",
        concat!(
          env!("CARGO_MANIFEST_DIR"),
          "/../sdk/tests/desktop-mouse-button.mts"
        ),
        env!("CARGO_BIN_EXE_ctream-agent"),
        &display,
        &screen.width_in_pixels.to_string(),
        &screen.height_in_pixels.to_string(),
      ])
      .env("CTREAM_TEST_HOST_STATE", fixture.state())
      .env("CTREAM_TEST_SSH", TEST_SSH)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped()),
  )?;
  let mut phases = BufReader::new(sdk.0.stdout.take().unwrap()).lines();
  let mut resume = sdk.0.stdin.take().unwrap();
  for (phase, coords, button) in [
    ("down", (300, 230), left),
    ("first move", (319, 219), left),
    ("screenshot", (319, 219), left),
    ("contended move", (319, 219), left),
    ("second move", (313, 234), left),
    ("up", (313, 234), up),
    ("throw", (313, 234), right),
    ("caught", (313, 234), up),
    ("turn expiry", (313, 234), left),
    ("after expiry", (315, 235), up),
    ("stop", (315, 235), middle),
    ("resume", (315, 235), up),
    ("after resume", (312, 237), up),
    ("close session", (312, 237), left),
    ("closed", (312, 237), up),
    ("disconnect", (312, 237), right),
  ] {
    assert_eq!(phases.next().transpose()?.as_deref(), Some(phase));
    assert_eq!(
      pointer()?,
      (coords, button),
      "physical X11 pointer at {phase}"
    );
    match phase {
      "turn expiry" => wait_for("button release at the explicit turn deadline", || {
        Ok((pointer()? == (coords, up)).then_some(()))
      })?,
      "stop" => {
        manage("stop-input")?;
        assert_eq!(
          pointer()?,
          (coords, up),
          "takeover acknowledged before release"
        );
      }
      "resume" => manage("resume-input")?,
      _ => {}
    }
    writeln!(resume, "continue")?;
  }
  assert!(sdk.0.wait()?.success(), "mouse scope SDK fixture failed");
  wait_for("SDK process exit released its mouse button", || {
    Ok((pointer()? == ((312, 237), up)).then_some(()))
  })?;
  Ok(())
}

#[test]
#[ignore = "requires the disposable X11 session and Bun in docker/ctream"]
fn sdk_window_mouse_button_initializes_position_and_routes_held_motion()
-> Result<(), Box<dyn Error>> {
  let fixture = HostFixture::new("mouse-window")?;
  let _daemon = fixture.daemon()?;
  let display = env::var("CTREAM_TEST_X11")?;
  let (conn, screen) = x11rb::connect(Some(&display))?;
  let screen = &conn.setup().roots[screen];
  let (xid, window) = fixture_window(
    &conn,
    screen,
    ctream_proto::Target::parse(&display)?,
    40,
    b"Mouse window",
  )?;
  conn.warp_pointer(NONE, xid, 0, 0, 0, 0, 65, 34)?.check()?;
  let output = fixture
    .command_for(Path::new("timeout"))
    .args([
      "15s",
      "bun",
      concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sdk/tests/desktop-mouse-window.mts"
      ),
      env!("CARGO_BIN_EXE_ctream-agent"),
      &display,
      &window,
    ])
    .env("CTREAM_TEST_HOST_STATE", fixture.state())
    .env("CTREAM_TEST_SSH", TEST_SSH)
    .output()?;
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );

  conn.get_input_focus()?.reply()?;
  let mut events = Vec::new();
  while let Some(event) = conn.poll_for_event()? {
    let (kind, destination, coords, held) = match event {
      Event::ButtonPress(e) if e.detail == 1 => ("down", e.event, (e.event_x, e.event_y), e.state),
      Event::MotionNotify(e) if e.state.contains(KeyButMask::BUTTON1) => {
        ("drag", e.event, (e.event_x, e.event_y), e.state)
      }
      Event::ButtonRelease(e) if e.detail == 1 => ("up", e.event, (e.event_x, e.event_y), e.state),
      _ => continue,
    };
    assert_eq!(destination, xid);
    events.push((kind, coords, held.contains(KeyButMask::BUTTON1)));
  }
  // X11 Press reports the state before pressing; Release still includes the button.
  assert_eq!(
    events,
    [
      ("down", (65, 34), false),
      ("drag", (82, 25), true),
      ("up", (82, 25), true)
    ]
  );
  let pointer = conn.query_pointer(xid)?.reply()?;
  assert_eq!((pointer.win_x, pointer.win_y), (65, 34));
  assert!(!pointer.mask.contains(KeyButMask::BUTTON1));
  Ok(())
}

#[test]
#[ignore = "requires the disposable X11 session in docker/ctream"]
fn sdk_mouse_button_releases_on_eof_while_its_down_receipt_is_blocked() -> Result<(), Box<dyn Error>>
{
  let fixture = HostFixture::new("mouse-eof")?;
  let _daemon = fixture.daemon()?;
  let display = env::var("CTREAM_TEST_X11")?;
  let (conn, screen) = x11rb::connect(Some(&display))?;
  let root = conn.setup().roots[screen].root;
  let held = || -> Result<bool, Box<dyn Error>> {
    Ok(
      conn
        .query_pointer(root)?
        .reply()?
        .mask
        .contains(KeyButMask::BUTTON1),
    )
  };
  assert!(!held()?);
  // Fill stdout exactly before starting the relay. Its first receipt will
  // block until the reader drains, even after it receives stdin EOF.
  let (undrained, mut output) = std::io::pipe()?;
  let capacity = nix::fcntl::fcntl(&output, nix::fcntl::FcntlArg::F_GETPIPE_SZ)?;
  output.write_all(&vec![0; usize::try_from(capacity)?])?;
  let mut relay = Process::start(
    fixture
      .command()
      .args([
        ctream_proto::DAEMON_VERSION,
        "turn-session",
        &display,
        "blocked-output",
      ])
      .stdin(Stdio::piped())
      .stdout(output),
  )?;
  let mut input = relay.0.stdin.take().unwrap();
  writeln!(
    input,
    "{}",
    serde_json::json!({
      "operation": "button_down", "protocol": "1.0.10", "gesture_id": uuid::Uuid::new_v4(), "button": "left"
    })
  )?;
  wait_for("physical down while receipt is blocked", || {
    Ok(held()?.then_some(()))
  })?;
  wait_for(
    "daemon recorded the down before closing the public input",
    || {
      let journal = activity_details(fixture.state())?;
      Ok(
        journal
          .iter()
          .any(|row| row["operation"] == "button_down" && row["status"] == "succeeded")
          .then_some(()),
      )
    },
  )?;
  drop(input);
  wait_for(
    "stdin EOF released button while stdout remains undrained",
    || Ok((!held()?).then_some(())),
  )?;
  drop(undrained);
  wait_for("blocked-output relay exited", || Ok(relay.0.try_wait()?))?;
  Ok(())
}
