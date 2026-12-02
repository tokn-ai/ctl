use super::{host::HostFixture, *};
use ctream_driver_codec::raw::FrameReader;
use ctream_proto::{CaptureFormat, ORIGINAL_SCREENSHOT_VERSION};

#[test]
#[ignore = "requires the disposable Sway and GTK window in docker/ctream"]
fn wayland_original_matches_the_compositor_display_and_window_frames() -> Result<(), Box<dyn Error>>
{
  let fixture = HostFixture::new("wayland-still")?;
  let _daemon = fixture.daemon()?;
  let client = fixture.client()?;
  let socket = env::var("WAYLAND_DISPLAY").expect("fixture Wayland display");
  let target = Target::parse(&socket)?;
  let window = client
    .windows(target)?
    .into_iter()
    .find(|window| window.title == "Ctream Wayland fixture")
    .expect("mapped fixture window");
  for selected in [None, Some(window)] {
    let session = client.session(target, selected.clone());
    let mut raw = session.capture()?;
    let mut reference = Frame::default();
    raw.read_frame(&mut reference)?;
    let output = fixture
      .command()
      .args([ORIGINAL_SCREENSHOT_VERSION, "original-screenshot", &socket])
      .args(selected.as_ref().map(|w| &w.id))
      .output()?;
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
    let mut pixels = FrameReader::new(output.stdout.as_slice(), CaptureFormat::Ppm);
    let mut original = Frame::default();
    assert!(pixels.try_read_frame(&mut original)?);
    assert!(!pixels.try_read_frame(&mut Frame::default())?);
    assert_eq!(original.size, reference.size);
    assert_eq!(original.pixels.len(), reference.pixels.len());
    // The entry can blink between captures. The rest of this fixture, including
    // its button and margins, stays still while the raw capture remains active.
    let [width, height] = original.size;
    let stable = (height / 4) * width * 3;
    assert!(original.pixels[stable..] == reference.pixels[stable..]);
  }
  Ok(())
}
