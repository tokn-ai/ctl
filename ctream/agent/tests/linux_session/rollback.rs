use super::*;
use ctream_proto::live::LiveEvent;
use x11rb::protocol::xproto::ChangeWindowAttributesAux;

#[test]
#[ignore = "requires the disposable X11 session and Bun in docker/ctream"]
fn crashing_candidate_keeps_typescript_turn_and_native_viewer_connected()
-> Result<(), Box<dyn Error>> {
  let fixture = HostFixture::new("rollback")?;
  let candidate = fixture.caller("candidate")?.join("ctream-agent");
  fs::copy(AGENT, &candidate)?;
  let start = fixture
    .command()
    .args(["daemon", "upgrade", AGENT])
    .env("CTREAM_TEST_DAEMON_FAIL_STARTUP", &candidate)
    .output()?;
  assert!(
    start.status.success(),
    "{}",
    String::from_utf8_lossy(&start.stderr)
  );
  let display = std::env::var("CTREAM_TEST_X11")?;
  let target = Target::parse(&display)?;
  let (conn, screen) = x11rb::connect(Some(&display))?;
  let (xid, window) = fixture_window(
    &conn,
    &conn.setup().roots[screen],
    target,
    30,
    b"Daemon rollback",
  )?;
  conn
    .change_window_attributes(
      xid,
      &ChangeWindowAttributesAux::new()
        .event_mask(EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE),
    )?
    .check()?;

  let session = fixture.client()?.session(
    target,
    Some(ctream_proto::Window {
      id: window.clone(),
      ..Default::default()
    }),
  );
  let mut video = session.automation()?;
  assert_eq!(video.screenshot()?.size, [220, 100]);
  let (mut viewer, _connection) = session.viewer_observer("native-viewer")?.split();
  let attachment = viewer.viewer_attachment()?;
  let mut native_input = session.viewer_control("native-viewer", None, Some(&attachment))?;
  assert!(matches!(
    viewer.next_event()?,
    Some(LiveEvent::Snapshot { .. })
  ));
  assert!(matches!(
    viewer.next_event()?,
    Some(LiveEvent::Turn { holder: None, .. })
  ));

  let sdk = fixture
    .command_for(Path::new("timeout"))
    .args([
      "35s",
      "bun",
      concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sdk/tests/desktop-rollback.mts"
      ),
      AGENT,
      &display,
      &window,
      &xid.to_string(),
    ])
    .arg(&candidate)
    .env("CTREAM_TEST_DAEMON_FAIL_STARTUP", &candidate)
    .output()?;
  assert!(
    sdk.status.success(),
    "SDK fixture exited with {}: {}",
    sdk.status,
    String::from_utf8_lossy(&sdk.stderr)
  );
  let observed: Vec<LiveEvent> = serde_json::from_slice(&sdk.stdout)?;
  for label in ["sdk-writer", "sdk-watcher"] {
    let Some(LiveEvent::Joined { participant }) = viewer.next_event()? else {
      panic!("missing initial join for {label}");
    };
    assert_eq!(participant.agent_id, label);
  }
  for expected in observed {
    assert_eq!(viewer.next_event()?, Some(expected));
  }
  native_input.toggle_turn()?;
  native_input.toggle_turn()?;
  wait_for(
    "existing native capture sees resized window after rollback",
    || Ok((video.screenshot()?.size == [230, 100]).then_some(())),
  )?;
  conn.get_input_focus()?.reply()?;
  let mut physical = Vec::new();
  while let Some(event) = conn.poll_for_event()? {
    match event {
      Event::ButtonPress(ev) if ev.event == xid => physical.push((ev.detail, true)),
      Event::ButtonRelease(ev) if ev.event == xid => physical.push((ev.detail, false)),
      _ => {}
    }
  }
  assert_eq!(physical, [(1, true), (1, false), (1, true), (1, false)]);
  Ok(())
}
