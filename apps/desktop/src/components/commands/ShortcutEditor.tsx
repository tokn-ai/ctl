import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { recordedShortcut } from "../../features/commands/recordedShortcut";
import { previewShortcut, type ShortcutChoice } from "../../features/commands/shortcutDraft";
import type { ShortcutPlatform } from "../../features/commands/types";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { DisplayText } from "../../features/i18n/messages";
import { localizedErrorText } from "../../lib/errors";
import type { KeybindingsDocument } from "../../lib/types";
import { Icon } from "../ui/Icon";
import { QuickInputFrame } from "./QuickInputFrame";

interface Props {
  id: string;
  choices: readonly ShortcutChoice[];
  document: KeybindingsDocument;
  initial_value: string;
  platform: ShortcutPlatform;
  error: DisplayText | null;
  saving: boolean;
  on_save(document: KeybindingsDocument): Promise<void>;
  on_back(): void;
  on_close(): void;
}

export function ShortcutEditor({
  id, choices, document, initial_value, platform, error, saving, on_save, on_back, on_close,
}: Props) {
  const { t, formatText } = useLocale();
  const input = useRef<HTMLInputElement>(null);
  const held_key = useRef<string | null>(null);
  const help_id = useId();
  const [draft, setDraft] = useState<string | null>(initial_value);
  const [recording, setRecording] = useState(false);
  const [capture_error, setCaptureError] = useState<DisplayText | null>(null);
  const preview = previewShortcut(document, id, draft, platform, choices);
  const issue = capture_error ?? preview.error ?? error;
  const title = t("shortcuts.edit_title", { v1: choices.find((choice) => choice.id === id)?.title ?? id });
  const help = id === "prefix.key" ? t("shortcuts.prefix_help")
    : id.startsWith("prefix.") ? t("shortcuts.prefix_action_help") : t("shortcuts.binding_help");
  const can_save = !saving && !recording && !capture_error && !!preview.document;
  const category = t("command.category_dialog");
  const dispatcher = useCommandScope({
    commands: [
      { id: QUICK_INPUT_IDS.cancel, category, title: t("dialog.command_cancel"), enabled: !saving && !recording, run: on_close },
      { id: QUICK_INPUT_IDS.back, category, title: t("dialog.command_back"), enabled: !saving && !recording, run: on_back },
      {
        id: QUICK_INPUT_IDS.accept, category, title: t("shortcuts.save"), enabled: can_save,
        run: () => preview.document && on_save(preview.document),
      },
    ],
  });

  useEffect(() => {
    if (!recording) return;
    const cancel = () => setRecording(false);
    window.addEventListener("blur", cancel);
    return () => window.removeEventListener("blur", cancel);
  }, [recording]);

  function edit(value: string | null) {
    setRecording(false);
    setCaptureError(null);
    setDraft(value);
  }

  function capture(event: KeyboardEvent<HTMLInputElement>) {
    // The first keydown ends recording. Its repeats must not edit or submit the draft.
    if (event.repeat && held_key.current === event.code) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (!recording || event.key === "Tab") return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat || event.nativeEvent.isComposing || event.getModifierState("AltGraph")) return;
    if (["Meta", "Shift", "Alt", "Control", "AltGraph", "CapsLock"].includes(event.key)) return;
    held_key.current = event.code;
    if (event.key === "Escape") {
      setRecording(false);
      return;
    }
    try {
      edit(recordedShortcut(id, event, platform));
    } catch (problem) {
      setRecording(false);
      setCaptureError(localizedErrorText(problem));
    }
  }

  const dismiss = () => {
    if (recording) setRecording(false);
    else dispatcher.execute(QUICK_INPUT_IDS.cancel);
  };
  return (
    <QuickInputFrame title={title} className="shortcut-editor" onDismiss={dismiss}>
      <header className="quick-input-heading">
        <button type="button" aria-label={t("dialog.previous")} disabled={saving}
          onClick={() => dispatcher.execute(QUICK_INPUT_IDS.back)}>←</button>
        <strong>{title}</strong>
        <button type="button" aria-label={t("dialog.cancel_input")} disabled={saving} onClick={dismiss}>
          <Icon name="close" />
        </button>
      </header>
      <form onSubmit={(event) => {
        event.preventDefault();
        dispatcher.execute(QUICK_INPUT_IDS.accept);
      }}>
        <div className="shortcut-entry">
          <div className="command-palette-input-row shortcut-value">
            <Icon name="keyboard" />
            <input
              ref={input}
              aria-label={t("shortcuts.field")}
              aria-describedby={help_id}
              aria-invalid={!recording && !!(preview.error || capture_error)}
              autoFocus
              autoComplete="off"
              spellCheck={false}
              disabled={saving}
              data-local-shortcuts={recording ? "" : undefined}
              readOnly={recording}
              value={recording ? "" : preview.value}
              placeholder={recording ? t("shortcuts.press_keys") : t("shortcuts.disabled")}
              onChange={(event) => edit(event.target.value)}
              onBlur={() => {
                held_key.current = null;
                setRecording(false);
              }}
              onKeyDown={capture}
              onKeyUp={(event) => {
                if (event.code === held_key.current) held_key.current = null;
              }}
            />
            <span aria-live="polite">
              {!recording && !capture_error && preview.label && <kbd>{preview.label}</kbd>}
            </span>
          </div>
          <button type="button" disabled={saving} aria-pressed={recording}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => {
              setCaptureError(null);
              setRecording(!recording);
              input.current?.focus();
            }}>
            {recording ? t("shortcuts.stop_recording") : t("shortcuts.record")}
          </button>
        </div>
        <div id={help_id} aria-live="polite">
          {recording ? <p className="quick-input-description">{t("shortcuts.recording_help")}</p>
            : issue ? <p className="quick-input-error" role="alert">{formatText(issue)}</p>
            : preview.warning ? <p className="quick-input-warning" role="status">{formatText(preview.warning)}</p>
            : <p className="quick-input-description">{help}</p>}
        </div>
        <div className="quick-input-actions">
          <button type="button" disabled={saving || recording} onClick={() => edit(null)}>{t("shortcuts.reset")}</button>
          <button type="button" disabled={saving || recording} onClick={() => edit("")}>{t("shortcuts.disable")}</button>
          <button type="submit" className="button-primary" disabled={!can_save}>
            {saving ? t("shortcuts.saving") : t("shortcuts.save")}
          </button>
        </div>
      </form>
    </QuickInputFrame>
  );
}
