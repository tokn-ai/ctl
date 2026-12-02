use super::{
  host::{HostFixture, Process, TEST_SSH},
  wait_for,
};
use std::{
  env,
  error::Error,
  io::{BufRead, BufReader, Write},
  path::Path,
  process::Stdio,
  time::Instant,
};
use x11rb::{
  COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE,
  connection::Connection,
  protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, WindowClass},
};

#[test]
#[ignore = "requires the disposable X11 session, FFmpeg and Bun in docker/ctream"]
fn local_takeover_releases_held_keys_and_keeps_sdk_sessions_connected() -> Result<(), Box<dyn Error>>
{
  let fixture = HostFixture::new("takeover")?;
  let _daemon = fixture.daemon()?;
  let display = env::var("CTREAM_TEST_X11")?;
  let (conn, screen) = x11rb::connect(Some(&display))?;
  let setup = conn.setup();
  let screen = &setup.roots[screen];
  let patch = conn.generate_id()?;
  conn
    .create_window(
      COPY_DEPTH_FROM_PARENT,
      patch,
      screen.root,
      0,
      0,
      80,
      80,
      0,
      WindowClass::INPUT_OUTPUT,
      COPY_FROM_PARENT,
      &CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(screen.black_pixel),
    )?
    .check()?;
  conn.map_window(patch)?.check()?;
  conn
    .warp_pointer(NONE, screen.root, 0, 0, 0, 0, 300, 230)?
    .check()?;
  let pointer = || -> Result<_, Box<dyn Error>> {
    let p = conn.query_pointer(screen.root)?.reply()?;
    Ok((p.root_x, p.root_y))
  };
  let map = conn
    .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)?
    .reply()?;
  let keys = [0xffe1, 0xffe3].map(|symbol| {
    // Shift_L and Control_L
    map
      .keysyms
      .chunks_exact(usize::from(map.keysyms_per_keycode))
      .position(|symbols| symbols.contains(&symbol))
      .expect("fixture key must be mapped")
      + usize::from(setup.min_keycode)
  });
  let held = || -> Result<_, Box<dyn Error>> {
    let state = conn.query_keymap()?.reply()?.keys;
    Ok(keys.map(|key| state[key / 8] & (1 << (key % 8)) != 0))
  };
  assert_eq!(held()?, [false, false]);

  let mut sdk = Process::start(
    fixture
      .command_for(Path::new("timeout"))
      .args([
        "28s",
        "bun",
        concat!(
          env!("CARGO_MANIFEST_DIR"),
          "/../sdk/tests/desktop-takeover.mts"
        ),
        env!("CARGO_BIN_EXE_ctream-agent"),
        &display,
      ])
      .env("CTREAM_TEST_HOST_STATE", fixture.state())
      .env("CTREAM_TEST_SSH", TEST_SSH)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped()),
  )?;
  let mut phases = BufReader::new(sdk.0.stdout.take().unwrap()).lines();
  assert_eq!(phases.next().transpose()?.as_deref(), Some("holding"));
  assert_eq!(
    pointer()?,
    (321, 217),
    "relative motion must use native screen pixels"
  );
  wait_for("both physical keys down before takeover", || {
    Ok((held()? == [true, true]).then_some(()))
  })?;
  let command = |operation| -> Result<(), Box<dyn Error>> {
    let output = fixture.command().args(["daemon", operation]).output()?;
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
  };
  let start = Instant::now();
  command("stop-input")?;
  assert_eq!(
    held()?,
    [false, false],
    "stop completed before releasing the physical chord"
  );
  assert!(
    start.elapsed().as_secs() < 5,
    "stop waited for the requested 25-second hold"
  );
  conn
    .change_window_attributes(
      patch,
      &ChangeWindowAttributesAux::new().background_pixel(screen.white_pixel),
    )?
    .check()?;
  conn.clear_area(false, patch, 0, 0, 0, 0)?.check()?;
  sdk.0.stdin.as_mut().unwrap().write_all(b"stopped\n")?;
  assert_eq!(phases.next().transpose()?.as_deref(), Some("resume"));
  assert_eq!(pointer()?, (321, 217), "a stopped peer moved the pointer");
  command("resume-input")?;
  sdk.0.stdin.take().unwrap().write_all(b"resumed\n")?;
  assert!(
    sdk.0.wait()?.success(),
    "SDK sessions did not recover after host resume"
  );
  assert_eq!(held()?, [false, false]);
  assert_eq!(pointer()?, (316, 224));

  // Close only the controlling CLI's stdin. Its relay, daemon and the
  // selected X11 display are still running when the host releases the chord.
  let agent = env!("CARGO_BIN_EXE_ctream-agent");
  let mut relay = Process::start(
    fixture
      .command_for(&Path::new(agent).with_file_name("ctream"))
      .args([
        "--host",
        "fixture-display",
        "--agent",
        agent,
        "--ssh-program",
        "sh",
        "--ssh-arg",
        "-c",
        "--ssh-arg",
        TEST_SSH,
        "--ssh-arg",
        "fixture-ssh",
        "session",
        &display,
        "--agent-id",
        "closing-peer",
        "--protocol",
        "1.0.7",
      ])
      .env("CTREAM_TEST_HOST_STATE", fixture.state())
      .stdin(Stdio::piped())
      .stdout(Stdio::null()),
  )?;
  writeln!(
    relay.0.stdin.as_mut().unwrap(),
    r#"{{"operation":"hold_keys","protocol":"1.0.9","keys":["Shift_L","Control_L"],"duration_ms":25000}}"#
  )?;
  wait_for("disconnected session's chord pressed", || {
    Ok((held()? == [true, true]).then_some(()))
  })?;
  let start = Instant::now();
  {
    // Queue several legal records behind the active hold. A producer blocked
    // forwarding this backlog cannot observe its own stdin's trailing EOF.
    let mut input = relay.0.stdin.take().unwrap();
    for _ in 0..6 {
      input.write_all(b"{\"operation\":\"capabilities\"}")?;
      input.write_all(&[b' '; 48 * 1024])?;
      input.write_all(b"\n")?;
    }
  }
  wait_for(
    "physical chord released with pipelined input and EOF",
    || Ok((held()? == [false, false]).then_some(())),
  )?;
  assert!(
    start.elapsed().as_secs() < 5,
    "pipelined reads delayed release"
  );
  wait_for("public session CLI exited", || Ok(relay.0.try_wait()?))?;
  Ok(())
}
