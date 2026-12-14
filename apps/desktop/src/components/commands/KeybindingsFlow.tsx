import { DEFAULT_PREFIX, TMUX_PREFIX, PREFIX_ACTIONS, prefixActionTitle, resolvePrefix } from "../../features/commands/prefixKeymap";
import { useRef, useState } from "react";
import { QuickInput } from "./QuickInput";
import { ShortcutEditor } from "./ShortcutEditor";
import { SearchPicker } from "./SearchPicker";
import type {
  AppCommand,
  ShortcutPlatform,
} from "../../features/commands/types";
import type { KeybindingsDocument } from "../../lib/types";
import {
  CONFIGURABLE_COMMAND_IDS,
  QUICK_INPUT_IDS,
} from "../../features/commands/commandIds";
import {
  editableKeybinding,
  resolveKeymap,
} from "../../features/commands/keymap";
import { formatKeybinding, shortcutHint } from "../../features/commands/keybindings";
import { searchShortcuts } from "../../features/commands/shortcutSearch";
import { localizedErrorText } from "../../lib/errors";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { DisplayText } from "../../features/i18n/messages";
import "./KeybindingsFlow.css";

interface Props {
  commands: readonly AppCommand[];
  document: KeybindingsDocument;
  path: string;
  error: DisplayText | null;
  platform: ShortcutPlatform;
  onSave(document: KeybindingsDocument): Promise<void>;
  onClose(): void;
}

export function KeybindingsFlow({
  commands,
  document,
  path,
  error,
  platform,
  onSave,
  onClose,
}: Props) {
  const { t, locale, formatText } = useLocale();
  const [selected, setSelected] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [last_choice, setLastChoice] = useState<string | null>(null);
  const [failure, setFailure] = useState<DisplayText | null>(null);
  const [saving, setSaving] = useState(false);
  const [draft, setDraft] = useState("");
  const busy = useRef(false);
  const bindings = resolveKeymap(document, platform);
  const prefix = resolvePrefix(document, bindings, platform);
  const actions = [
    ...commands.filter((command) => CONFIGURABLE_COMMAND_IDS.includes(command.id)),
    { id: QUICK_INPUT_IDS.accept, title: t("dialog.command_accept") },
    { id: QUICK_INPUT_IDS.cancel, title: t("dialog.command_cancel") },
    { id: QUICK_INPUT_IDS.back, title: t("shortcuts.previous_step") },
  ].map(({ id, title }) => {
    const binding = bindings.get(id);
    return { id, title, detail: binding ? formatKeybinding(binding, platform) : t("shortcuts.unbound"), bound: !!binding };
  });
  const choices = [
    ...actions.filter((item) => item.bound),
    ...actions.filter((item) => !item.bound),
    { id: "prefix.key", title: t("shortcuts.prefix"), detail: prefix.label ?? t("shortcuts.disabled"), bound: !!prefix.label },
    ...PREFIX_ACTIONS.map((action) => {
      const key = prefix.bindings.get(action.id);
      return {
        id: `prefix.${action.id}`,
        title: t("shortcuts.prefix_action", { v1: prefixActionTitle(action, locale) }),
        detail: key ? shortcutHint(key) : t("shortcuts.unbound"),
        bound: !!key,
      };
    }),
    { id: "preset.ctmux", title: t("shortcuts.ctmux_preset"), detail: t("shortcuts.reset_prefix"), bound: false },
    { id: "preset.tmux", title: t("shortcuts.tmux_preset"), detail: t("shortcuts.reset_prefix"), bound: false },
  ];
  async function save(next: KeybindingsDocument) {
    if (busy.current) return;
    setFailure(null);
    busy.current = true;
    setSaving(true);
    try {
      resolveKeymap(next, platform);
      await onSave(next);
      setSelected(null);
    } catch (problem) {
      setFailure(localizedErrorText(problem));
    } finally {
      busy.current = false;
      setSaving(false);
    }
  }

  function choose(id: string) {
    setLastChoice(id);
    if (id === "preset.ctmux" || id === "preset.tmux") {
      return save({ ...document, prefix: id === "preset.tmux" ? TMUX_PREFIX : DEFAULT_PREFIX });
    }
    setFailure(null);
    if (id === "prefix.key") {
      setDraft(document.prefix?.key ?? (document.prefix ? "" : DEFAULT_PREFIX.key!));
    } else if (id.startsWith("prefix.")) {
      setDraft(prefix.bindings.get(id.slice(7)) ?? "");
    } else {
      setDraft(editableKeybinding(bindings.get(id)));
    }
    setSelected(id);
  }

  const issue = failure ?? error;
  if (!selected && !saving) {
    const filtered = searchShortcuts(choices, query, locale);
    return (
      <SearchPicker
        class_name="shortcut-picker"
        title={t("shortcuts.title")}
        search_label={t("shortcuts.search")}
        empty_label={t("shortcuts.no_matches")}
        query={query}
        on_query={(value) => {
          setQuery(value);
          setLastChoice(null);
        }}
        items={filtered}
        item_key={(choice) => choice.id}
        default_key={last_choice}
        on_select={choose}
        on_dismiss={onClose}
        render_option={(choice, props) => (
          <button key={choice.id} {...props}>
            <span className="shortcut-action">{choice.title}</span>
            {choice.bound ? <kbd>{choice.detail}</kbd> : <small>{choice.detail}</small>}
          </button>
        )}
        footer={issue !== null
          ? <p className="quick-input-error" role="alert">{formatText(issue)}</p>
          : <footer className="shortcut-picker-footer">
              <span>{t("shortcuts.choose_help")}</span>
              {path && <bdi dir="ltr" title={t("shortcuts.saved_in", { path })}>{path}</bdi>}
            </footer>}
      />
    );
  }

  if (!selected) {
    return (
      <QuickInput
        title={t("shortcuts.title")}
        cancel_disabled
        mode={{ kind: "progress", message: t("shortcuts.saving") }}
        onSubmit={() => {}}
        onCancel={() => {}}
      />
    );
  }
  return (
    <ShortcutEditor
      key={selected}
      id={selected}
      choices={choices}
      document={document}
      initial_value={draft}
      platform={platform}
      error={issue}
      saving={saving}
      on_save={save}
      on_back={() => {
        setSelected(null);
        setFailure(null);
      }}
      on_close={onClose}
    />
  );
}
