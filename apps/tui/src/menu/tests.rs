use super::*;
use crossterm::event::{KeyEvent, KeyModifiers, MouseEvent};

const SIZE: (u16, u16) = (80, 22);

fn key(code: KeyCode) -> Event {
  Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
  Event::Mouse(MouseEvent {
    kind,
    column,
    row,
    modifiers: KeyModifiers::NONE,
  })
}

fn open() -> Menu<u8> {
  let mut menu = Menu::new("host / 测试\x1b[2J".into());
  menu.add("Split right", "Alt+x %", 1);
  menu.add("Rename session", "Alt+x s r", 2);
  menu.details(vec![
    ("Folder", "/tmp/作業\x1b]0;injected\x07".into()),
    ("ID", "abcd".into()),
  ]);
  menu.destructive("Terminate session", "Alt+x s x", 3);
  menu
}

fn screen(menu: &Menu<u8>, size: (u16, u16)) -> String {
  let mut frame = Frame::new(size.0, size.1);
  menu.draw(&mut frame, size);
  frame.text_rows().join("\n")
}

#[test]
fn text_and_paste_only_filter_and_a_real_enter_is_required() {
  let mut menu = open();
  let first = screen(&menu, SIZE);
  assert!(first.contains("› Split right") && first.contains("Alt+x %"));
  assert!(first.contains("测试") && !first.contains('\x1b'));
  menu.event(&key(KeyCode::Char('r')), SIZE);
  assert!(screen(&menu, SIZE).contains("› Rename session"));
  menu.event(&key(KeyCode::Char('x')), SIZE);
  assert!(screen(&menu, SIZE).contains("No matching actions"));
  assert_eq!(menu.event(&key(KeyCode::Enter), SIZE), Outcome::Stay);
  menu.event(
    &Event::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
    SIZE,
  );
  assert_eq!(screen(&menu, SIZE), first);
  assert_eq!(
    menu.event(&Event::Paste("SeSs\nReN\r\t".into()), SIZE),
    Outcome::Stay
  );
  let filtered = screen(&menu, SIZE);
  assert!(filtered.contains("› Rename session") && !filtered.contains("Terminate session"));
  for kind in [KeyEventKind::Release, KeyEventKind::Repeat] {
    let event = Event::Key(KeyEvent::new_with_kind(
      KeyCode::Enter,
      KeyModifiers::NONE,
      kind,
    ));
    assert_eq!(menu.event(&event, SIZE), Outcome::Stay);
  }
  assert_eq!(menu.event(&key(KeyCode::Enter), SIZE), Outcome::Run(2));
}

#[test]
fn details_return_to_the_same_filter_and_mouse_hits_only_visible_actions() {
  let mut menu = open();
  let click = MouseEventKind::Down(MouseButton::Left);
  menu.event(&mouse(click, 0, 9), SIZE);
  assert_eq!(menu.selected, 0);
  menu.event(&mouse(click, 14, 10), SIZE);
  assert_eq!(menu.selected, 1);
  menu.event(&mouse(MouseEventKind::ScrollDown, 14, 10), SIZE);
  assert_eq!(menu.selected, 2);
  menu.event(&key(KeyCode::Enter), SIZE);
  let view = screen(&menu, SIZE);
  assert!(view.contains("Details") && view.contains("作業") && !view.contains(['\x1b', '\x07']));
  menu.event(&key(KeyCode::Esc), SIZE);
  assert!(screen(&menu, SIZE).contains("› View session details"));
  menu.event(&Event::Paste("details".into()), SIZE);
  let filtered = screen(&menu, SIZE);
  menu.event(&key(KeyCode::Enter), SIZE);
  menu.event(&key(KeyCode::Enter), SIZE);
  assert_eq!(screen(&menu, SIZE), filtered);
  assert_eq!(menu.event(&key(KeyCode::Esc), SIZE), Outcome::Close);
}

#[test]
fn details_wrap_unicode_and_windows_paths_on_directory_boundaries() {
  let mut menu = Menu::<u8>::new("host".into());
  menu.details(vec![
    ("Folder", "/home/开发/projects".into()),
    ("Folder", r"C:\Users\name\project".into()),
  ]);
  assert_eq!(
    menu.detail_rows(24),
    [
      "Folder   /home/开发/",
      "         projects",
      r"Folder   C:\Users\name\",
      "         project",
    ]
  );
  menu.event(&key(KeyCode::Enter), SIZE);
  let size = (26, 8);
  menu.event(&key(KeyCode::End), size);
  let result = screen(&menu, size);
  assert!(result.contains("project"), "{result}");
  menu.event(&key(KeyCode::Home), size);
  assert!(screen(&menu, size).contains("/home/开发/"));
}

#[test]
fn paging_resize_and_tiny_hosts_preserve_the_visible_selection() {
  let mut menu = Menu::new("context".into());
  for i in 0..27 {
    menu.add("Action", format!("key-{i}"), i);
  }
  menu.event(&key(KeyCode::PageDown), SIZE);
  assert_eq!(menu.selected, 16);
  menu.event(&key(KeyCode::End), SIZE);
  assert!(screen(&menu, SIZE).contains("key-26"));
  for size in [
    (0, 0),
    (1, 1),
    (5, 2),
    (21, 2),
    (26, 6),
    (30, 4),
    (41, 12),
    (97, 17),
    SIZE,
  ] {
    let result = screen(&menu, size);
    if size.0 >= 21 {
      assert!(result.contains("key-26"), "{result}");
    }
    assert!(result.lines().all(|row| row.width() <= usize::from(size.0)));
  }
  assert_eq!(menu.event(&key(KeyCode::Enter), SIZE), Outcome::Run(26));
}
