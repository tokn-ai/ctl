use super::*;
use crossterm::event::MouseEvent;
use std::collections::BTreeSet;

const FULL: (u16, u16) = (80, 24);
const SMALL: (u16, u16) = (37, 9);

fn key(guide: &mut Guide, code: KeyCode, size: (u16, u16)) -> bool {
  guide.event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), size)
}

fn mouse(kind: MouseEventKind, column: u16) -> Event {
  Event::Mouse(MouseEvent {
    kind,
    column,
    row: 0,
    modifiers: KeyModifiers::NONE,
  })
}

fn screen(guide: &Guide, size: (u16, u16)) -> String {
  guide.frame(size).text_rows().join("\n")
}

#[test]
fn each_page_fits_a_standard_terminal_and_covers_prompt_completion() {
  let mut guide = Guide::workspace("Alt+x");
  for page in 0..guide.pages.len() {
    guide.switch(page);
    let rendered = screen(&guide, FULL);
    assert!(rendered.contains("Alt+x"));
    assert!(!rendered.contains('…'));
    key(&mut guide, KeyCode::End, FULL);
    assert_eq!(guide.offset, 0, "{rendered}");
  }
  let names: BTreeSet<_> = catalog::commands("Alt+x")
    .columns
    .into_iter()
    .flatten()
    .flat_map(|group| group.entries)
    .map(|(name, _)| name)
    .collect();
  assert_eq!(
    names,
    crate::prompt::COMMAND_NAMES.iter().copied().collect()
  );
}

#[test]
fn tabs_wrap_and_respect_launch_context_and_mouse_hit_testing() {
  let mut guide = Guide::terminal("Ctrl+z", false, false);
  let direct = screen(&guide, FULL);
  assert!(direct.contains("Detach and keep running") && !direct.contains("Workspace"));
  key(&mut guide, KeyCode::BackTab, FULL);
  assert!(screen(&guide, FULL).contains("Type after Ctrl+z :"));
  key(&mut guide, KeyCode::Right, FULL);
  assert_eq!(screen(&guide, FULL), direct);
  let copy = u16::try_from(direct.find("Copy mode").unwrap()).unwrap();
  guide.event(&mouse(MouseEventKind::Down(MouseButton::Left), copy), FULL);
  assert_eq!(
    screen(&guide, FULL),
    screen(&Guide::terminal("Ctrl+z", false, true), FULL)
  );
  key(&mut guide, KeyCode::Left, FULL);
  assert_eq!(screen(&guide, FULL), direct);
}

#[test]
fn search_is_literal_for_single_keys_and_groups_actions_across_tabs() {
  let mut guide = Guide::workspace("Ctrl+a");
  key(&mut guide, KeyCode::PageDown, SMALL);
  let before = screen(&guide, SMALL);
  for (query, expected, excluded) in [
    ("R", "Toggle resize control", "Redraw screen"),
    ("r", "Redraw screen", "Toggle resize control"),
    ("P", "Browse and search panes", "Next / previous session"),
    ("p", "Next / previous session", "Browse and search panes"),
    ("Ctrl+a R", "Toggle resize control", "Refresh host details"),
    ("session /", "Search by name or ID", "Select / open session"),
    ("Shift+PgUp", "Open history", "Split right"),
    ("/", "Search forward", "Next / previous session"),
    ("?", "Search backward", "Jump to the next alert"),
    ("resize", "Type after Ctrl+a :", "allow-input"),
    ("SPLIT right", "After Ctrl+a", "Split below"),
    ("界", "No matches", "Create / rename"),
  ] {
    assert!(!key(&mut guide, KeyCode::Char('/'), SMALL));
    guide.event(&Event::Paste(query.into()), SMALL);
    let results = screen(&guide, FULL);
    assert!(
      results.contains(expected) && !results.contains(excluded),
      "{results}"
    );
    assert!(!key(&mut guide, KeyCode::Esc, SMALL));
    assert_eq!(screen(&guide, SMALL), before);
  }
  assert!(key(&mut guide, KeyCode::Esc, SMALL));
}

#[test]
fn search_treats_quit_keys_and_control_sequences_as_text() {
  let mut guide = Guide::terminal("Ctrl+b", true, false);
  for ch in "/q?".chars() {
    assert!(!key(&mut guide, KeyCode::Char(ch), FULL));
  }
  guide.event(&Event::Paste("界\n\u{1b}[".into()), FULL);
  assert_eq!(guide.search.text(), "q?界 [");
  assert!(!key(&mut guide, KeyCode::Enter, FULL));
  assert!(!guide.search.is_active());
  key(&mut guide, KeyCode::Char('/'), FULL);
  assert!(guide.search.is_active());
  assert_eq!(guide.search.text(), "q?界 [");
  assert!(!key(&mut guide, KeyCode::Esc, FULL));
  assert!(key(&mut guide, KeyCode::Char('q'), FULL));
}

#[test]
fn scrolling_and_reflow_keep_every_command_reachable_on_small_screens() {
  let mut guide = Guide::terminal("Ctrl+b", false, false);
  key(&mut guide, KeyCode::BackTab, SMALL);
  guide.event(&mouse(MouseEventKind::ScrollDown, 1), SMALL);
  assert_eq!(guide.offset, 1);
  guide.event(&mouse(MouseEventKind::ScrollUp, 1), SMALL);
  assert_eq!(guide.offset, 0);
  for size in [(22, 5), SMALL, (79, 10), (80, 11)] {
    key(&mut guide, KeyCode::Home, size);
    let mut all = String::new();
    loop {
      all.push_str(&screen(&guide, size));
      let previous = guide.offset;
      key(&mut guide, KeyCode::PageDown, size);
      if previous == guide.offset {
        break;
      }
    }
    for name in crate::prompt::COMMAND_NAMES {
      assert!(all.contains(name), "missing {name} at {size:?}");
    }
    assert!(screen(&guide, FULL).contains("split-window"));
  }
}

#[test]
fn tiny_resizes_keep_the_guide_dismissible() {
  let mut guide = Guide::terminal("Ctrl+b", true, false);
  for width in 0..40 {
    let size = (width, width % 9);
    key(&mut guide, KeyCode::End, size);
    let _ = guide.frame(size);
    key(&mut guide, KeyCode::Home, size);
    let _ = guide.frame(size);
  }
  assert!(key(&mut guide, KeyCode::Char('?'), FULL));
}
