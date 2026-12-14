import { arrowKeySymbol } from "./keybindings";

const modifierSymbols = new Map([
  ["cmd", "⌘"], ["command", "⌘"],
  ["ctrl", "⌃"], ["control", "⌃"],
  ["alt", "⌥"], ["option", "⌥"],
  ["shift", "⇧"],
]);

// Keep modifiers distinct across platforms, but accept either spelling and order.
function shortcutParts(text: string): string[] {
  return text.replace(/[⌘⌃⌥⇧]/g, " $& ")
    .split(/[+\s]+/)
    .filter(Boolean)
    .map((part) => modifierSymbols.get(part) ?? arrowKeySymbol(part) ?? part)
    .sort();
}

export function searchShortcuts<T extends { id: string; title: string; detail: string }>(
  choices: readonly T[],
  query: string,
  locale: string,
): readonly T[] {
  const normalize = (value: string) => value.normalize("NFKC").trim().toLocaleLowerCase(locale).replace(/\s+/g, " ");
  const text = normalize(query);
  if (!text) return choices;

  const words = text.split(" ");
  const containsWords = (field: string) => words.every((word) => field.includes(word));
  const keys = shortcutParts(text);
  const modifiers = keys.filter((key) => /^[⌘⌃⌥⇧]$/.test(key));
  const direction = keys.length === 1 && /^[←↑→↓]$/.test(keys[0]);
  function score(choice: T): number {
    const title = normalize(choice.title);
    const detail = normalize(choice.detail);
    const id = normalize(choice.id);
    if (title === text || detail === text || id === text) return 4;
    if (modifiers.length || direction) {
      const parts = shortcutParts(detail);
      if (parts.length === keys.length && keys.every((key, index) => key === parts[index])) return 4;
      if ((direction || keys.length === modifiers.length) && keys.every((key) => parts.includes(key))) return 2;
    }
    if (title.startsWith(text)) return 3;
    if (containsWords(title)) return 2;
    // Keep a position in the title separate from digits in a remapped shortcut.
    // A direction names a whole key. "Down" should not match PageDown.
    if (containsWords(id) || (!modifiers.length && !direction && containsWords(detail))) return 1;
    return 0;
  }

  return choices
    .map((choice) => ({ choice, score: score(choice) }))
    .filter((entry) => entry.score > 0)
    .sort((left, right) => right.score - left.score)
    .map((entry) => entry.choice);
}
