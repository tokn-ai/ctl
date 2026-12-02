use super::{super::host::Process, *};
use ctream_client::media::{Frame, VideoSource};
use ctream_proto::{VideoOptions, VideoQuality, Window};
use x11rb::protocol::xproto::{CreateGCAux, Rectangle};

#[test]
#[ignore = "requires the disposable X11 session, FFmpeg and Bun in docker/ctream"]
fn sdk_original_screenshots_match_repainted_display_and_window_pixels() -> Result<(), Box<dyn Error>>
{
  let fixture = HostFixture::new("original")?;
  let _daemon = fixture.daemon()?;
  let display = std::env::var("CTREAM_TEST_X11")?;
  let target = Target::parse(&display)?;
  let (conn, screen) = x11rb::connect(Some(&display))?;
  let screen = &conn.setup().roots[screen];
  let (xid, window) = fixture_window(&conn, screen, target, 30, b"Original pixels")?;
  let geometry = conn.get_geometry(xid)?.reply()?;
  let origin = conn
    .translate_coordinates(xid, screen.root, 0, 0)?
    .reply()?;
  let mut colors = Vec::new();
  for [red, green, blue] in [[65535, 0, 0], [0, 0, 65535]] {
    let color = conn
      .alloc_color(screen.default_colormap, red, green, blue)?
      .reply()?;
    let gc = conn.generate_id()?;
    conn
      .create_gc(gc, xid, &CreateGCAux::new().foreground(color.pixel))?
      .check()?;
    colors.push(gc);
  }
  let paint = |inverted: bool| -> Result<(), Box<dyn Error>> {
    for (index, &gc) in colors.iter().enumerate() {
      let start = index ^ usize::from(inverted);
      let stripes: Vec<_> = (start..usize::from(geometry.width))
        .step_by(2)
        .map(|x| Rectangle {
          x: x as i16,
          y: 0,
          width: 1,
          height: geometry.height,
        })
        .collect();
      conn.poly_fill_rectangle(xid, gc, &stripes)?.check()?;
    }
    Ok(())
  };
  paint(false)?;

  let client = fixture.client()?;
  let preview = client.session(
    target,
    Some(Window {
      id: window.clone(),
      ..Default::default()
    }),
  );
  let mut preview = preview.capture_with_options(
    "linux.x11.composite",
    VideoOptions {
      quality: VideoQuality::Low,
      ..Default::default()
    },
  )?;
  assert!(preview.video().is_some(), "fixture needs an encoded viewer");
  let mut frame = Frame::default();
  preview.read_frame(&mut frame)?;
  assert_eq!(
    frame.size,
    [geometry.width, geometry.height].map(usize::from)
  );
  assert_ne!(
    &frame.pixels[..6],
    &[255, 0, 0, 0, 0, 255],
    "encoded preview preserved both one-pixel chroma samples"
  );

  let mut sdk = Process::start(
    fixture
      .command_for(Path::new("timeout"))
      .args([
        "35s",
        "bun",
        concat!(
          env!("CARGO_MANIFEST_DIR"),
          "/../sdk/tests/desktop-original.mts"
        ),
        AGENT,
        &display,
        &window,
        &screen.width_in_pixels.to_string(),
        &screen.height_in_pixels.to_string(),
        &origin.dst_x.to_string(),
        &origin.dst_y.to_string(),
        &geometry.width.to_string(),
        &geometry.height.to_string(),
      ])
      .env("CTREAM_TEST_HOST_STATE", fixture.state())
      // The desktop daemon owns the display connection. A new SSH login may
      // have no Xauthority for the active desktop.
      .env(
        "CTREAM_TEST_SSH",
        format!("export XAUTHORITY=\"$CTREAM_TEST_HOST_STATE/missing-authority\"\n{TEST_SSH}"),
      )
      .stdin(Stdio::piped())
      .stdout(Stdio::piped()),
  )?;
  let mut signal = String::new();
  BufReader::new(sdk.0.stdout.take().unwrap()).read_line(&mut signal)?;
  assert_eq!(
    signal.trim_end(),
    "repaint",
    "SDK did not verify the initial pattern"
  );
  paint(true)?;
  sdk.0.stdin.take().unwrap().write_all(b"painted\n")?;
  assert!(
    sdk.0.wait()?.success(),
    "SDK did not verify the changed pattern"
  );
  preview.read_frame(&mut frame)?;
  Ok(())
}
