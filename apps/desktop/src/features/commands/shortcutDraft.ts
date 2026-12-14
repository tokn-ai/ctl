import { localizedErrorText } from "../../lib/errors";
import type { KeybindingsDocument } from "../../lib/types";
import { message, type DisplayText } from "../i18n/messages";
import { formatKeybinding, shortcutHint } from "./keybindings";
import { editableKeybinding, parseKeybinding, resolveKeymap } from "./keymap";
import { DEFAULT_PREFIX, resolvePrefix } from "./prefixKeymap";
import type { ShortcutPlatform } from "./types";

export interface ShortcutChoice {
  id: string;
  title: string;
  bound: boolean;
  detail: string;
}

// A reset removes the override. An empty string explicitly disables the shortcut.
function updateShortcut(document: KeybindingsDocument, id: string, draft: string | null): KeybindingsDocument {
  const value = draft?.trim();
  const reset = value === undefined || value.toLowerCase() === "default";
  if (!id.startsWith("prefix.")) {
    const overrides = document.overrides.filter((entry) => entry.command_id !== id);
    if (!reset) overrides.push({ command_id: id, keybinding: parseKeybinding(value) });
    return { ...document, overrides };
  }
  const prefix = document.prefix ?? DEFAULT_PREFIX;
  if (id === "prefix.key") {
    const key = reset ? DEFAULT_PREFIX.key : value || null;
    return { ...document, prefix: { ...prefix, key } };
  }
  const command_id = id.slice("prefix.".length);
  const bindings = prefix.bindings.filter((entry) => entry.command_id !== command_id);
  if (!reset) bindings.push({ command_id, key: value || null });
  return { ...document, prefix: { ...prefix, bindings } };
}

interface DraftPreview {
  document?: KeybindingsDocument;
  label?: string;
  value: string;
  error?: DisplayText;
  warning?: DisplayText;
}

/** Preview the exact document that Save will write, including any defaults that yield. */
export function previewShortcut(
  document: KeybindingsDocument,
  id: string,
  draft: string | null,
  platform: ShortcutPlatform,
  choices: readonly ShortcutChoice[],
): DraftPreview {
  try {
    const next = updateShortcut(document, id, draft);
    const bindings = resolveKeymap(next, platform);
    const prefix = resolvePrefix(next, bindings, platform);
    if (id.startsWith("prefix.")) {
      const key = id === "prefix.key" ? prefix.label : prefix.bindings.get(id.slice("prefix.".length));
      return { document: next, value: draft ?? key ?? "", label: key ? shortcutHint(key) : undefined };
    }
    const binding = bindings.get(id);
    const displaced = choices.find((choice) => choice.bound && choice.id !== id && (
      choice.id === "prefix.key" ? !prefix.label : !choice.id.startsWith("prefix.") && !bindings.has(choice.id)
    ));
    return {
      document: next,
      value: draft ?? editableKeybinding(binding),
      label: binding && formatKeybinding(binding, platform),
      warning: displaced && message("shortcuts.reassign", { key: displaced.detail, command: displaced.title }),
    };
  } catch (problem) {
    const error = localizedErrorText(problem);
    const value = draft ?? "default";
    if (typeof error === "string" || !error.values?.command) return { value, error };
    // The validator reports the first owner in map order, which can be the edited action.
    const owner = error.id === "shortcuts.occupied_binding"
      ? choices.find((choice) => choice.id !== id && !choice.id.startsWith("prefix.") && choice.detail === error.values?.key)
      : choices.find((choice) => choice.id === error.values?.command);
    return { value, error: owner ? message(error.id, { ...error.values, command: owner.title }) : error };
  }
}
