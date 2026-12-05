use std::collections::HashMap;
use vkey::{ConvertExt, mirror::winput::Vk};
use xkbcommon::xkb;

pub(super) fn keymap(context: &xkb::Context) -> Option<xkb::Keymap> {
  xkb::Keymap::new_from_names(
    context,
    "evdev",
    "pc105",
    "us",
    "",
    None,
    xkb::KEYMAP_COMPILE_NO_FLAGS,
  )
}

const ALIASES: &[(&str, &str)] = &[
  // Shift is a separate input edge. Resolve the base key of each shifted label.
  ("colon", "semicolon"),
  ("bar", "backslash"),
  ("question", "slash"),
  ("exclam", "1"),
  ("braceleft", "bracketleft"),
  ("braceright", "bracketright"),
  ("IntlBackslash", "less"),
  ("Copy", "XF86Copy"),
  ("Cut", "XF86Cut"),
  ("Paste", "XF86Paste"),
  ("Fn", "XF86Fn"),
  ("Eject", "XF86Eject"),
  ("Power", "XF86PowerOff"),
];

const VKEY_ALIASES: &[(&str, Vk)] = &[
  // The preview's physical Plus key is NumpadAdd.
  ("plus", Vk::Add),
  ("BrowserBack", Vk::BrowserBack),
  ("BrowserForward", Vk::BrowserForward),
  ("BrowserRefresh", Vk::BrowserRefresh),
  ("BrowserStop", Vk::BrowserStop),
  ("BrowserSearch", Vk::BrowserSearch),
  ("BrowserHome", Vk::BrowserHome),
  ("BrowserFavorites", Vk::BrowserFavorites),
  ("MediaPlayPause", Vk::MediaPlayPause),
  ("MediaTrackNext", Vk::NextTrack),
  ("MediaTrackPrevious", Vk::PrevTrack),
  ("MediaStop", Vk::MediaStop),
  ("MediaSelect", Vk::SelectMedia),
  ("AudioVolumeMute", Vk::VolumeMute),
  ("AudioVolumeDown", Vk::VolumeDown),
  ("AudioVolumeUp", Vk::VolumeUp),
  ("LaunchMail", Vk::StartMail),
  ("LaunchApp1", Vk::StartApp1),
  ("LaunchApp2", Vk::StartApp2),
  ("CapsLock", Vk::CapsLock),
  ("NumLock", Vk::Numlock),
  ("ScrollLock", Vk::Scroll),
  ("PrintScreen", Vk::PrintScreen),
  ("Sleep", Vk::Sleep),
];

fn vkey_code(key: Vk, by_symbol: &HashMap<xkb::Keysym, xkb::Keycode>) -> Option<xkb::Keycode> {
  key
    .convert_key::<xkb::Keysym>()
    .and_then(|symbol| by_symbol.get(&symbol).copied())
    .or_else(|| {
      // The evdev rules can bind these positions to alternate XKB symbols.
      let fallback = match key {
        Vk::BrowserRefresh => "XF86Reload",
        Vk::BrowserStop => "Cancel",
        _ => return None,
      };
      let symbol = xkb::keysym_from_name(fallback, xkb::KEYSYM_NO_FLAGS);
      by_symbol.get(&symbol).copied()
    })
}

pub(super) struct Keycodes {
  by_symbol: HashMap<xkb::Keysym, xkb::Keycode>,
  by_alias: HashMap<&'static str, xkb::Keycode>,
}

impl Keycodes {
  pub(super) fn new(keymap: &xkb::Keymap) -> Self {
    let mut by_symbol = HashMap::new();
    keymap.key_for_each(|map, code| {
      for &symbol in map.key_get_syms_by_level(code, 0, 0) {
        if symbol.raw() != 0 {
          by_symbol.entry(symbol).or_insert(code);
        }
      }
    });
    let by_alias = ALIASES
      .iter()
      .filter_map(|&(alias, name)| {
        let symbol = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
        by_symbol.get(&symbol).map(|&code| (alias, code))
      })
      .chain(
        VKEY_ALIASES
          .iter()
          .filter_map(|&(alias, key)| vkey_code(key, &by_symbol).map(|code| (alias, code))),
      )
      .collect();
    Self {
      by_symbol,
      by_alias,
    }
  }

  pub(super) fn get(&self, name: &str) -> Option<xkb::Keycode> {
    if name.as_bytes().contains(&0) {
      return None;
    }
    self.by_alias.get(name).copied().or_else(|| {
      let symbol = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
      self.by_symbol.get(&symbol).copied()
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn viewer_aliases_resolve_to_physical_keys_in_the_shipped_keymap() {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let keymap = keymap(&context).expect("evdev pc105 us rules");
    let keys = Keycodes::new(&keymap);
    for &(alias, name) in ALIASES {
      let code = keys
        .get(alias)
        .unwrap_or_else(|| panic!("{alias} is unbound"));
      assert_eq!(Some(code), keys.get(name), "{alias}");
    }
    assert_eq!(keys.get("IntlBackslash"), keymap.key_by_name("LSGT"));
    assert_eq!(keys.get("plus"), keymap.key_by_name("KPAD"));
    assert_eq!(keys.get("equal"), keymap.key_by_name("AE12"));
    for (alias, name) in [
      ("BrowserBack", "XF86Back"),
      ("BrowserForward", "XF86Forward"),
      ("BrowserSearch", "XF86Search"),
      ("BrowserHome", "XF86HomePage"),
      ("BrowserFavorites", "XF86Favorites"),
      ("MediaPlayPause", "XF86AudioPlay"),
      ("MediaTrackNext", "XF86AudioNext"),
      ("MediaTrackPrevious", "XF86AudioPrev"),
      ("MediaStop", "XF86AudioStop"),
      ("MediaSelect", "XF86AudioMedia"),
      ("AudioVolumeMute", "XF86AudioMute"),
      ("AudioVolumeDown", "XF86AudioLowerVolume"),
      ("AudioVolumeUp", "XF86AudioRaiseVolume"),
      ("LaunchMail", "XF86Mail"),
      ("LaunchApp1", "XF86Launch1"),
      ("LaunchApp2", "XF86Launch2"),
      ("CapsLock", "Caps_Lock"),
      ("NumLock", "Num_Lock"),
      ("ScrollLock", "Scroll_Lock"),
      ("PrintScreen", "Print"),
      ("Sleep", "XF86Sleep"),
    ] {
      let code = keys
        .get(name)
        .unwrap_or_else(|| panic!("{name} is unbound"));
      assert_eq!(keys.get(alias), Some(code), "{alias}");
    }
    for (alias, canonical, fallback) in [
      ("BrowserRefresh", "XF86Refresh", "XF86Reload"),
      ("BrowserStop", "XF86Stop", "Cancel"),
    ] {
      let code = keys
        .get(canonical)
        .or_else(|| keys.get(fallback))
        .unwrap_or_else(|| panic!("{alias} is unbound"));
      assert_eq!(keys.get(alias), Some(code), "{alias}");
    }
    for name in [
      "Shift_L",
      "Control_L",
      "Alt_L",
      "Super_L",
      "Caps_Lock",
      "Num_Lock",
      "Scroll_Lock",
      "Print",
    ] {
      assert!(keys.get(name).is_some(), "{name} is unbound");
    }
    for function in 13..=35 {
      let name = format!("F{function}");
      assert!(keys.get(&name).is_none(), "{name} unexpectedly bound");
    }
    assert!(keys.get("Clear").is_none());
    assert!(keys.get("NoSymbol").is_none());
    assert!(keys.get("a\0").is_none());
  }

  #[test]
  fn browser_aliases_prefer_canonical_symbols_then_use_layout_fallbacks() {
    for (key, canonical, fallback) in [
      (Vk::BrowserRefresh, "XF86Refresh", "XF86Reload"),
      (Vk::BrowserStop, "XF86Stop", "Cancel"),
    ] {
      let canonical = xkb::keysym_from_name(canonical, xkb::KEYSYM_NO_FLAGS);
      let fallback = xkb::keysym_from_name(fallback, xkb::KEYSYM_NO_FLAGS);
      let preferred_code = xkb::Keycode::new(30);
      let fallback_code = xkb::Keycode::new(31);
      let mut symbols = HashMap::from([(canonical, preferred_code), (fallback, fallback_code)]);
      assert_eq!(vkey_code(key, &symbols), Some(preferred_code));
      symbols.remove(&canonical);
      assert_eq!(vkey_code(key, &symbols), Some(fallback_code));
      symbols.remove(&fallback);
      assert_eq!(vkey_code(key, &symbols), None);
    }
  }
}
