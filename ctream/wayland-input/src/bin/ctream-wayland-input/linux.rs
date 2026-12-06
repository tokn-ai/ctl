use super::keys::{Keycodes, keymap};
use std::{
  collections::BTreeSet,
  error::Error,
  io::{self, BufRead, Read, Write},
  os::fd::AsFd,
  time::Instant,
};
use wayland_client::{
  Connection, Dispatch, QueueHandle, delegate_noop,
  globals::{GlobalListContents, registry_queue_init},
  protocol::{wl_pointer, wl_registry, wl_seat},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
  zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as KeyboardManager,
  zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
  zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as PointerManager,
  zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
};
use xkbcommon::xkb;

const LINE_LIMIT: u64 = 128;
const BATCH_LIMIT: usize = 256;

struct Client;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
  fn event(
    _: &mut Self,
    _: &wl_registry::WlRegistry,
    _: wl_registry::Event,
    _: &GlobalListContents,
    _: &Connection,
    _: &QueueHandle<Self>,
  ) {
  }
}
delegate_noop!(Client: ignore wl_seat::WlSeat);
delegate_noop!(Client: ignore KeyboardManager);
delegate_noop!(Client: ignore PointerManager);
delegate_noop!(Client: ignore Keyboard);
delegate_noop!(Client: ignore Pointer);

struct Devices {
  pointer: Pointer,
  keyboard: Keyboard,
  state: xkb::State,
  keys: BTreeSet<xkb::Keycode>,
  buttons: BTreeSet<u32>,
  start: Instant,
}

impl Devices {
  fn key(&mut self, code: xkb::Keycode, pressed: bool) {
    if !(if pressed {
      self.keys.insert(code)
    } else {
      self.keys.remove(&code)
    }) {
      return;
    }
    self
      .keyboard
      .key(self.time(), code.raw() - 8, u32::from(pressed));
    self.state.update_key(
      code,
      if pressed {
        xkb::KeyDirection::Down
      } else {
        xkb::KeyDirection::Up
      },
    );
    self.keyboard.modifiers(
      self.state.serialize_mods(xkb::STATE_MODS_DEPRESSED),
      self.state.serialize_mods(xkb::STATE_MODS_LATCHED),
      self.state.serialize_mods(xkb::STATE_MODS_LOCKED),
      self.state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE),
    );
  }

  fn time(&self) -> u32 {
    self.start.elapsed().as_millis() as u32
  }

  fn button(&mut self, code: u32, pressed: bool) {
    if !(if pressed {
      self.buttons.insert(code)
    } else {
      self.buttons.remove(&code)
    }) {
      return;
    }
    self.pointer.button(
      self.time(),
      code,
      if pressed {
        wl_pointer::ButtonState::Pressed
      } else {
        wl_pointer::ButtonState::Released
      },
    );
    self.pointer.frame();
  }

  fn reset(&mut self) {
    for code in self.keys.clone() {
      self.key(code, false);
    }
    for code in self.buttons.clone() {
      self.button(code, false);
    }
  }

  fn event(&mut self, event: Event) {
    match event {
      Event::Reset => self.reset(),
      Event::Absolute(x, y, w, h) => {
        self.pointer.motion_absolute(self.time(), x, y, w, h);
        self.pointer.frame();
      }
      Event::Relative(dx, dy) => {
        self.pointer.motion(self.time(), dx, dy);
        self.pointer.frame();
      }
      Event::Key(code, pressed) => self.key(code, pressed),
      Event::Button(code, pressed) => self.button(code, pressed),
      Event::Scroll(axis, steps) => {
        self.pointer.axis_source(wl_pointer::AxisSource::Wheel);
        self
          .pointer
          .axis_discrete(self.time(), axis, 15.0 * f64::from(steps), steps);
        self.pointer.frame();
      }
      Event::Ignore => {}
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
  Reset,
  Absolute(u32, u32, u32, u32),
  Relative(f64, f64),
  Key(xkb::Keycode, bool),
  Button(u32, bool),
  Scroll(wl_pointer::Axis, i32),
  Ignore,
}

enum Command<'a> {
  Event(Event),
  UnsupportedKey(&'a str),
}

fn parse<'a>(line: &'a str, keycodes: &Keycodes) -> Result<Command<'a>, Box<dyn Error>> {
  let fields: Vec<_> = line.split_ascii_whitespace().collect();
  let event = match fields.as_slice() {
    ["reset"] => Event::Reset,
    ["move", x, y, w, h] => {
      let (x, y, w, h) = (x.parse()?, y.parse()?, w.parse()?, h.parse()?);
      if x >= w || y >= h {
        return Err("position outside frame".into());
      }
      Event::Absolute(x, y, w, h)
    }
    ["move-relative", dx, dy] => {
      // Wayland motion is signed 24.8 fixed point.
      let delta = |s: &str| {
        s.parse::<i32>()
          .map(|d| f64::from(d.clamp(-8388608, 8388607)))
      };
      Event::Relative(delta(dx)?, delta(dy)?)
    }
    ["key", name, state @ ("0" | "1")] => {
      let code = valid_key_name(name).then(|| keycodes.get(name)).flatten();
      match code {
        Some(code) => Event::Key(code, *state == "1"),
        _ => return Ok(Command::UnsupportedKey(name)),
      }
    }
    ["button", button, state @ ("0" | "1")] => {
      let pressed = *state == "1";
      match *button {
        "1" => Event::Button(0x110, pressed),
        "2" => Event::Button(0x112, pressed),
        "3" => Event::Button(0x111, pressed),
        "8" => Event::Button(0x113, pressed),
        "9" => Event::Button(0x114, pressed),
        "4" | "5" | "6" | "7" if pressed => {
          let axis = if matches!(*button, "4" | "5") {
            wl_pointer::Axis::VerticalScroll
          } else {
            wl_pointer::Axis::HorizontalScroll
          };
          let steps = if matches!(*button, "4" | "6") { -1 } else { 1 };
          Event::Scroll(axis, steps)
        }
        "4" | "5" | "6" | "7" => Event::Ignore,
        _ => return Err("unknown button".into()),
      }
    }
    _ => {
      // Classify the failed shape without echoing key names or arbitrary tokens.
      let detail = match fields.first().copied() {
        Some("sync") => "unexpected synchronization barrier",
        Some("move") => "absolute motion requires x, y, width and height",
        Some("move-relative") => "relative motion requires dx and dy",
        Some("key") => "invalid key fields",
        Some("button") => "invalid button fields",
        Some("reset") => "unexpected reset arguments",
        Some(_) => "unrecognized command",
        None => "empty command",
      };
      return Err(format!("unknown input event in Wayland input helper ({detail})").into());
    }
  };
  Ok(Command::Event(event))
}

fn valid_key_name(name: &str) -> bool {
  name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn serve_worker(
  mut input: impl BufRead,
  mut output: impl Write,
  keycodes: &Keycodes,
  mut apply: impl FnMut(&[Event]) -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
  let mut line = String::new();
  let mut events = Vec::new();
  let mut unsupported: Option<String> = None;
  let mut count = 0;
  loop {
    line.clear();
    let size = input.by_ref().take(LINE_LIMIT + 1).read_line(&mut line)? as u64;
    if size == 0 {
      // An unfenced batch is never injected, including on EOF.
      return Ok(());
    }
    if size > LINE_LIMIT || !line.ends_with('\n') {
      return Err("incomplete or oversized input line".into());
    }
    if line == "sync\n" {
      if let Some(name) = unsupported.take() {
        writeln!(output, "unsupported-key {name}")?;
      } else {
        apply(&events)?;
        output.write_all(b"ok\n")?;
      }
      output.flush()?;
      events.clear();
      count = 0;
      continue;
    }
    if count == BATCH_LIMIT {
      return Err("Wayland input batch too large".into());
    }
    count += 1;
    match parse(&line, keycodes)? {
      Command::Event(event) => events.push(event),
      Command::UnsupportedKey(name) => {
        if !valid_key_name(name) {
          return Err("invalid Wayland key name".into());
        }
        unsupported.get_or_insert_with(|| name.to_owned());
      }
    }
  }
}

pub(super) fn run() -> Result<(), Box<dyn Error>> {
  let synchronized = std::env::args().skip(1).eq(["--sync"]);
  let worker = synchronized && std::env::var("CTREAM_INPUT_WORKER").as_deref() == Ok("1");
  let conn = Connection::connect_to_env()?;
  let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
  let qh = queue.handle();
  if globals
    .contents()
    .with_list(|items| items.iter().filter(|g| g.interface == "wl_seat").count())
    != 1
  {
    return Err("Wayland control requires one unambiguous seat".into());
  }
  let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ())?;
  let pm: PointerManager = globals.bind(&qh, 1..=1, ())?;
  let km: KeyboardManager = globals.bind(&qh, 1..=1, ())?;
  let pointer = pm.create_virtual_pointer(Some(&seat), &qh, ());
  let keyboard = km.create_virtual_keyboard(&seat, &qh, ());
  let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
  let keymap = keymap(&context).ok_or("could not compile input keymap")?;
  let mut text = keymap
    .get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
    .into_bytes();
  text.push(0);
  let mut file = tempfile::tempfile()?;
  file.write_all(&text)?;
  keyboard.keymap(1, file.as_fd(), text.len().try_into()?);
  let keycodes = Keycodes::new(&keymap);
  let mut devices = Devices {
    keyboard,
    pointer,
    state: xkb::State::new(&keymap),
    keys: BTreeSet::new(),
    buttons: BTreeSet::new(),
    start: Instant::now(),
  };
  queue.roundtrip(&mut Client)?;
  let mut output = io::stdout().lock();
  output.write_all(b"ready\n")?;
  output.flush()?;
  let input = io::stdin().lock();
  let result = if worker {
    serve_worker(input, output, &keycodes, |events| {
      for &event in events {
        devices.event(event);
      }
      queue.roundtrip(&mut Client)?;
      Ok(())
    })
  } else {
    (|| {
      for line in input.lines() {
        let line = line?;
        if synchronized && line == "sync" {
          queue.roundtrip(&mut Client)?;
          output.write_all(b"ok\n")?;
          output.flush()?;
          continue;
        }
        match parse(&line, &keycodes)? {
          Command::Event(event) => devices.event(event),
          Command::UnsupportedKey(name) if synchronized => {
            return Err(format!("unsupported Wayland key {name:?}").into());
          }
          Command::UnsupportedKey(_) => {}
        }
        conn.flush()?;
        queue.dispatch_pending(&mut Client)?;
      }
      Ok(())
    })()
  };
  devices.reset();
  devices.pointer.destroy();
  devices.keyboard.destroy();
  queue.roundtrip(&mut Client)?;
  result
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rejected_shapes_identify_the_helper_without_echoing_payloads() {
    let map = test_keycodes();
    for (line, reason) in [
      (
        "move 123 456",
        "absolute motion requires x, y, width and height",
      ),
      ("sync", "unexpected synchronization barrier"),
      ("key private-name invalid", "invalid key fields"),
      ("private-command", "unrecognized command"),
    ] {
      let error = parse(line, &map).err().unwrap();
      assert_eq!(
        error.to_string(),
        format!("unknown input event in Wayland input helper ({reason})")
      );
    }
  }

  #[test]
  fn unsupported_key_refuses_the_batch_without_releasing_previously_held_input() {
    let map = test_keycodes();
    let code = map.get("a").unwrap();
    let mut applied = Vec::new();
    let mut output = Vec::new();
    let input =
      b"key a 1\nsync\nkey a 0\nkey CtreamUnknownKey 1\nreset\nsync\nkey a 0\nsync\nkey a 1\n";
    serve_worker(&input[..], &mut output, &map, |events| {
      applied.extend_from_slice(events);
      Ok(())
    })
    .unwrap();
    assert_eq!(output, b"ok\nunsupported-key CtreamUnknownKey\nok\n");
    assert_eq!(applied, [Event::Key(code, true), Event::Key(code, false)]);
  }

  #[test]
  fn malformed_or_oversized_batches_deliver_no_events() {
    let map = test_keycodes();
    for input in [
      "reset\nkey CtreamUnknownKey 1\nbutton 1 2\nsync\n".into(),
      "reset\nkey injection/invalid 1\nsync\n".into(),
      "reset\nkey malformed\0name 1\nsync\n".into(),
      "reset\n".repeat(BATCH_LIMIT + 1) + "sync\n",
      format!("reset\nkey {} 1\nsync\n", "x".repeat(LINE_LIMIT as usize)),
    ] {
      let mut output = Vec::new();
      assert!(
        serve_worker(input.as_bytes(), &mut output, &map, |_| {
          panic!("malformed batch reached Wayland");
        })
        .is_err()
      );
      assert!(output.is_empty());
    }
  }

  fn test_keycodes() -> Keycodes {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    Keycodes::new(&keymap(&context).unwrap())
  }
}
