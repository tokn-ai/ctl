import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import {
  useCommandEnvironment,
  useCommandScope,
} from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { defaultKeybindings } from "../../features/commands/keymap";
import {
  detectShortcutPlatform,
  formatKeybinding,
} from "../../features/commands/keybindings";
import { QuickInputFrame } from "./QuickInputFrame";
import { QuickInputField, QuickInputOptionGroups, type QuickInputFieldMode } from "./QuickInputField";

export type QuickInputMode =
  | QuickInputFieldMode
  | {
      kind: "pick";
      initial_choice_id?: string;
      choices: readonly { id: string; label: string; detail?: string; group?: string; disabled?: boolean }[];
    }
  | { kind: "confirm"; confirm_label: string; destructive?: boolean; disabled?: boolean }
  | {
      kind: "progress";
      message?: string;
      detail?: string;
      progress?: { value?: number; max: number; label: string };
    };

interface QuickInputProps {
  title: string;
  description?: ReactNode;
  warning?: string | null;
  error?: string | null;
  mode: QuickInputMode;
  onSubmit(value: string): void | Promise<void>;
  onCancel(): void;
  onBack?(): void;
  onChange?(value: string): void;
  cancel_disabled?: boolean;
  cancel_label?: string;
  /** Reuse the initiating command's configured shortcut in this confirmation. */
  confirm_command_id?: string;
}

function ConfirmationActions({ mode, cancel_label, cancel_disabled, cancel, confirm }: {
  mode: Extract<QuickInputMode, { kind: "confirm" }>;
  cancel_label: string;
  cancel_disabled: boolean;
  cancel(): void;
  confirm(): void;
}) {
  const cancel_button = useRef<HTMLButtonElement>(null);
  const confirm_button = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    // A live host update can disable the action under keyboard focus. Some
    // webviews drop focus onto the document when a button becomes disabled.
    if (mode.disabled && (document.activeElement === confirm_button.current || document.activeElement === document.body)) {
      cancel_button.current?.focus();
    }
  }, [mode.disabled]);

  return <div className="quick-input-actions quick-input-confirm" onKeyDown={(event) => {
    if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    event.stopPropagation();
    const target = event.key === "ArrowLeft" ? cancel_button.current : confirm_button.current;
    if (target && !target.disabled) target.focus();
  }}>
    <button ref={cancel_button} type="button" onClick={cancel} disabled={cancel_disabled} autoFocus>
      {cancel_label}
    </button>
    <button ref={confirm_button} type="button" onClick={confirm} disabled={mode.disabled}
      className={mode.destructive ? "quick-input-danger" : undefined}>
      {mode.confirm_label}
    </button>
  </div>;
}

/** Remount with a step key so secrets and drafts never leak between prompts. */
export function QuickInput({
  title,
  description,
  warning,
  error,
  mode,
  onSubmit,
  onCancel,
  onBack,
  onChange,
  cancel_disabled = false,
  cancel_label: provided_cancel_label,
  confirm_command_id,
}: QuickInputProps) {
  const { t } = useLocale();
  const description_id = useId();
  const cancel_label = provided_cancel_label ?? t("dialog.cancel");
  const enabledChoices = mode.kind === "pick" ? mode.choices.filter((choice) => !choice.disabled) : [];
  const [selectedId, setSelectedId] = useState(() => mode.kind === "pick"
    ? mode.initial_choice_id ?? enabledChoices[0]?.id
    : undefined);
  // Never substitute a different choice if the current one disappears or is disabled.
  const selectedIndex = enabledChoices.findIndex((choice) => choice.id === (selectedId ?? enabledChoices[0]?.id));
  const selectedChoice = enabledChoices[selectedIndex];
  const inputValue = useRef<() => string>(() => "");
  const dispatcher = useCommandScope({
    commands: [
      {
        id: QUICK_INPUT_IDS.cancel,
        category: t("command.category_dialog"),
        title: t("dialog.command_cancel"),
        enabled: !cancel_disabled,
        run: onCancel,
      },
      {
        id: QUICK_INPUT_IDS.back,
        category: t("command.category_dialog"),
        title: t("dialog.command_back"),
        enabled: Boolean(onBack) && !cancel_disabled,
        run: onBack ?? (() => {}),
      },
      {
        id: QUICK_INPUT_IDS.accept,
        category: t("command.category_dialog"),
        title: t("dialog.command_accept"),
        enabled:
          mode.kind !== "progress" &&
          (mode.kind !== "confirm" || !mode.disabled) &&
          (mode.kind !== "input" || !mode.submit_disabled) &&
          (mode.kind !== "pick" || enabledChoices.length > 0),
        run: (args) => {
          const value =
            args?.value ??
            (mode.kind === "input"
              ? inputValue.current()
              : mode.kind === "pick"
                ? selectedChoice?.id
                : "confirm");
          if (mode.kind === "pick" && !enabledChoices.some((choice) => choice.id === value)) return;
          if (value !== undefined) return onSubmit(value);
        },
      },
    ],
    redirects: confirm_command_id
      ? { [confirm_command_id]: QUICK_INPUT_IDS.accept }
      : undefined,
  });
  const cancel = () => {
    dispatcher.execute(QUICK_INPUT_IDS.cancel);
  };
  const submit = (value: string) => {
    dispatcher.execute(QUICK_INPUT_IDS.accept, { value });
  };
  return (
    <QuickInputFrame
      title={title}
      described_by={description ? description_id : undefined}
      onDismiss={cancel}
      onKeyDown={(event) => {
        if (mode.kind !== "pick" || !enabledChoices.length) return;
        if (
          !(event.target instanceof Element) ||
          !event.target.closest('[role="listbox"]')
        )
          return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          const direction = event.key === "ArrowDown" ? 1 : -1;
          const next = selectedIndex < 0
            ? direction > 0 ? 0 : enabledChoices.length - 1
            : (selectedIndex + direction + enabledChoices.length) % enabledChoices.length;
          event.currentTarget
            .querySelectorAll<HTMLElement>('[role="option"]:enabled')
            [next]?.focus();
        } else if (event.key === "Enter") {
          event.preventDefault();
          if (selectedChoice) submit(selectedChoice.id);
        }
      }}
    >
      <QuickInputHeading title={title} onCancel={cancel} cancel_disabled={cancel_disabled}
        onBack={onBack ? () => dispatcher.execute(QUICK_INPUT_IDS.back) : undefined} />
      {description ? (
        <p id={description_id} className="quick-input-description">{description}</p>
      ) : null}
      {warning ? (
        <p className="quick-input-warning" role="status">{warning}</p>
      ) : null}
      {mode.kind === "input" ? (
        <QuickInputField
          mode={mode}
          onSubmit={submit}
          onChange={onChange}
          submissionValue={inputValue}
        />
      ) : null}
      {mode.kind === "pick" ? (
        <div
          className="command-palette-results"
          role="listbox"
          aria-label={title}
        >
          <QuickInputOptionGroups items={mode.choices} renderOption={(choice) => (
            <button
              type="button"
              key={choice.id}
              role="option"
              disabled={choice.disabled}
              aria-selected={choice.id === selectedChoice?.id}
              className={`command-palette-option ${choice.id === selectedChoice?.id ? "selected" : ""}`}
              autoFocus={choice.id === selectedChoice?.id}
              onFocus={() => setSelectedId(choice.id)}
              onClick={() => submit(choice.id)}
            >
              <span>
                <strong>{choice.label}</strong>
                {choice.detail ? (
                  <small className="quick-input-detail">{choice.detail}</small>
                ) : null}
              </span>
            </button>
          )} />
        </div>
      ) : null}
      {mode.kind === "confirm" && <ConfirmationActions mode={mode} cancel_label={cancel_label}
        cancel_disabled={cancel_disabled} cancel={cancel} confirm={() => submit("confirm")} />}
      {mode.kind === "progress" ? (
        <div className="quick-input-progress">
          <p className="quick-input-description" role="status">
            {mode.message ?? t("dialog.connecting")}
          </p>
          {mode.progress ? (
            <progress
              aria-label={mode.progress.label}
              value={mode.progress.value}
              max={mode.progress.max}
            />
          ) : null}
          {mode.detail ? (
            <p className="quick-input-description quick-input-progress-detail">
              {mode.detail}
            </p>
          ) : null}
        </div>
      ) : null}
      {error ? (
        <p className="quick-input-error" role="alert">
          {error}
        </p>
      ) : null}
    </QuickInputFrame>
  );
}

export function QuickInputHeading({ title, onBack, onCancel, cancel_disabled, children }:
  Pick<QuickInputProps, "title" | "onBack" | "onCancel" | "cancel_disabled"> & { children?: ReactNode }) {
  const { t } = useLocale();
  const environment = useCommandEnvironment();
  const platform = detectShortcutPlatform();
  const cancelKey = environment
    ? environment.keybinding(QUICK_INPUT_IDS.cancel)
    : defaultKeybindings(platform).get(QUICK_INPUT_IDS.cancel);
  return (
    <header className="quick-input-heading">
      {onBack ? (
        <button
          type="button"
          aria-label={t("dialog.previous")}
          onClick={onBack}
        >
          ←
        </button>
      ) : null}
      <strong>{title}</strong>
      {children}
      <button
        type="button"
        onClick={onCancel}
        disabled={cancel_disabled}
        aria-label={t("dialog.cancel_input")}
      >
        {cancelKey ? formatKeybinding(cancelKey, platform) : t("dialog.cancel")}
      </button>
    </header>
  );
}
