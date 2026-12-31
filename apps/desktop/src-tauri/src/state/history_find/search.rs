use super::Window;
use icu_normalizer::ComposingNormalizer;
use icu_properties::{
  CodePointMapData,
  props::{GeneralCategory, GeneralCategoryGroup},
};

// Bound both temporary text for a single logical line and the serialized
// result. A dense or unsupported query uses the existing full renderer.
const MAX_LINE_BYTES: usize = 256 * 1024;
const MAX_MATCHES: usize = 32 * 1024;

fn word(ch: char) -> bool {
  if ch.is_ascii() {
    return ch.is_ascii_alphanumeric() || ch == '_';
  }
  let category = CodePointMapData::<GeneralCategory>::new().get(ch);
  GeneralCategoryGroup::Letter.contains(category)
    || GeneralCategoryGroup::Mark.contains(category)
    || GeneralCategoryGroup::Number.contains(category)
}

fn lower(ch: char) -> impl Iterator<Item = char> {
  ch.to_lowercase().map(|c| if c == 'ς' { 'σ' } else { c })
}

impl Window {
  /// Return half-open ranges in physical rows and Unicode scalar offsets.
  /// Row zero is the first live xterm row, so saved positions are negative.
  /// Only the visible page needs conversion from scalars to xterm cells.
  pub(crate) fn search(
    &self,
    term: &str,
    case_sensitive: bool,
    whole_word: bool,
  ) -> Option<Vec<i32>> {
    if term.is_empty() || term.len() > 4096 {
      return None;
    }
    let nfc = ComposingNormalizer::new_nfc();
    let normalized = nfc.normalize(term);
    let needle = if case_sensitive {
      normalized.into_owned()
    } else {
      normalized.chars().flat_map(lower).collect()
    };
    let columns = i32::try_from(self.columns).ok()?;
    let mut hits = Vec::new();
    let mut text = String::new();
    // Map each UTF-8 byte to the source scalar, even when lowercase expands.
    let mut offsets = Vec::new();
    for (row_index, row) in self.rows[..self.prefix].iter().enumerate() {
      if row.text.len() > MAX_LINE_BYTES.saturating_sub(text.len()) {
        return None;
      }
      let start = -i32::try_from(self.prefix - row_index).ok()? * columns;
      let ascii = row.text.is_ascii();
      let direct = ascii && text.is_empty() && !row.wrapped;
      if ascii {
        if row.text.len() > self.columns {
          return None;
        }
        let before = text.len();
        text.push_str(&row.text);
        if !case_sensitive {
          text[before..].make_ascii_lowercase();
        }
        if !direct {
          offsets.extend(start..start + i32::try_from(row.text.len()).ok()?);
        }
      } else {
        // xterm normalizes combined cells independently. Leave ambiguous
        // composition and its offset mapping to the actual cell scanner.
        if !nfc.is_normalized(&row.text) {
          return None;
        }
        for (scalar, ch) in row.text.chars().enumerate() {
          if scalar >= self.columns {
            return None;
          }
          if case_sensitive {
            text.push(ch);
          } else {
            text.extend(lower(ch));
          }
          offsets.resize(text.len(), start + i32::try_from(scalar).ok()?);
        }
      }
      if row.wrapped {
        continue;
      }
      let offset = |byte: usize| {
        if direct {
          Some(start + i32::try_from(byte).ok()?)
        } else {
          offsets.get(byte).copied()
        }
      };
      let mut from = 0;
      while let Some(found) = text[from..].find(&needle) {
        let first = from + found;
        let end = first + needle.len();
        // Overlapping hits count, e.g. both occurrences of "ana" in "banana".
        from = first + needle.chars().next()?.len_utf8();
        if whole_word
          && (text[..first].chars().next_back().is_some_and(word)
            || text[end..].chars().next().is_some_and(word))
        {
          continue;
        }
        if hits.len() >= MAX_MATCHES * 2 {
          return None;
        }
        let range = [offset(first)?, offset(end - 1)? + 1];
        if !hits.ends_with(&range) {
          hits.extend(range);
        }
      }
      text.clear();
      offsets.clear();
    }
    Some(hits)
  }
}
