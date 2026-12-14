import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent, type MouseEvent } from "react";
import { createPortal } from "react-dom";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { useCommandEnvironment } from "../../features/commands/CommandContext";
import { detectShortcutPlatform } from "../../features/commands/keybindings";
import type { PaneTarget } from "../../features/commands/types";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { ActionMenu, type MenuAction } from "../ui/ActionMenu";
import type { PaneEditShortcuts } from "./paneEditShortcuts";

const noCommands = () => () => {};

type Anchor = PaneTarget & {
  renderer: XtermRenderer;
  input: HTMLTextAreaElement;
  point: { x: number; y: number };
  keyboard: boolean;
};
type Options = PaneTarget & {
  enabled: boolean;
  ended: boolean;
  renderer?: XtermRenderer;
  resolve(id?: string): XtermRenderer | null | undefined;
  writable: boolean;
  shortcut(action: string): string | undefined;
  edit_keys: PaneEditShortcuts;
  on_select_all(): void;
  on_split?(axis: "horizontal" | "vertical"): void;
  on_latest?(): void;
  on_paste_error(): void;
};

function keyboardPoint(pane: HTMLElement, renderer: XtermRenderer) {
  const bounds = pane.getBoundingClientRect();
  const viewport = pane.closest(".view-viewport")?.getBoundingClientRect() ?? bounds;
  const left = Math.max(bounds.left, viewport.left);
  const right = Math.min(bounds.right, viewport.right);
  const top = Math.max(bounds.top, viewport.top);
  const bottom = Math.min(bounds.bottom, viewport.bottom);
  const caret = renderer.liveCursorRect();
  if (caret && caret.left >= left && caret.left < right && caret.bottom >= top && caret.bottom <= bottom) {
    return { x: caret.left, y: caret.bottom };
  }
  return { x: (left + right) / 2, y: (top + bottom) / 2 };
}

function useTerminalPaste({ session_key, view_id, terminal_id, renderer, enabled, writable, on_paste_error }: Options) {
  const pending = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => pending.current?.abort(), [session_key, view_id, terminal_id, renderer, enabled, writable]);

  return async (input: HTMLTextAreaElement) => {
    if (!enabled || !writable || !renderer || document.activeElement !== input) return;
    pending.current?.abort();
    const read = new AbortController();
    pending.current = read;
    // Permission prompts can outlive a split, input lease or tab. Even a
    // round trip back to the same input must cancel the earlier paste.
    const cancel = () => read.abort();
    input.addEventListener("blur", cancel, { signal: read.signal });
    input.addEventListener("keydown", cancel, { signal: read.signal });
    try {
      const text = await navigator.clipboard.readText();
      if (!read.signal.aborted) renderer.pasteText(text, input);
    } catch {
      if (!read.signal.aborted) on_paste_error();
    } finally {
      read.abort();
      if (pending.current === read) pending.current = null;
    }
  };
}

export function useTerminalContextMenu(options: Options) {
  const { enabled, session_key, view_id, terminal_id, renderer, resolve } = options;
  const [anchor, setAnchor] = useState<Anchor | null>(null);
  const close = useCallback(() => setAnchor(null), []);
  const paste = useTerminalPaste(options);
  const valid = enabled && anchor && anchor.session_key === session_key && anchor.view_id === view_id &&
    anchor.terminal_id === terminal_id && anchor.renderer === renderer && renderer.contextMenuTarget()?.input === anchor.input;
  useLayoutEffect(() => { if (anchor && !valid) close(); }, [anchor, valid, close]);

  function handlers(id?: string) {
    function target(event: MouseEvent | KeyboardEvent) {
      if (!enabled || event.defaultPrevented || !(event.target instanceof Element)) return;
      const container = event.target.closest(".terminal-container");
      if (!container || !event.currentTarget.contains(container)) return;
      const output = resolve(id);
      const current = output?.contextMenuTarget();
      if (!output || !current || !container.contains(current.input)) return;
      // An exited or read-only split can still display a mouse-aware screen.
      // Its input state can differ from the previously focused split.
      const mouse_tracking = current.mouse_tracking && !container.hasAttribute("data-read-only");
      return { renderer: output, input: current.input, mouse_tracking };
    }
    function open({ input, renderer }: Pick<Anchor, "input" | "renderer">, point: Anchor["point"], keyboard: boolean) {
      // Use the same focus path as a left-click to select an inactive split.
      input.focus({ preventScroll: true });
      if (document.activeElement === input) setAnchor({ session_key, view_id, terminal_id: id, renderer, input, point, keyboard });
    }
    return {
      onMouseDownCapture(event: MouseEvent<HTMLDivElement>) {
        if (event.button !== 2 && !(event.button === 0 && event.ctrlKey && detectShortcutPlatform() === "macos")) return;
        const current = target(event);
        if (!current || current.mouse_tracking) return;
        // Firefox runs xterm's right-click selection handler on mousedown.
        event.preventDefault();
        event.stopPropagation();
      },
      onContextMenuCapture(event: MouseEvent<HTMLDivElement>) {
        const current = target(event);
        if (!current) return;
        event.preventDefault();
        event.stopPropagation();
        if (!current.mouse_tracking) open(current, { x: event.clientX, y: event.clientY }, false);
      },
      onKeyDownCapture(event: KeyboardEvent<HTMLDivElement>) {
        if (event.metaKey || event.altKey || event.ctrlKey || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
        if (!(event.key === "ContextMenu" && !event.shiftKey || event.key === "F10" && event.shiftKey)) return;
        const current = target(event);
        if (!current || current.input !== event.target) return;
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) open(current, keyboardPoint(event.currentTarget, current.renderer), true);
      },
    };
  }

  return { handlers, menu: valid && anchor && <TerminalContextMenu anchor={anchor} options={options} close={close} paste={paste} /> };
}

function TerminalContextMenu({ anchor, options, close, paste }: {
  anchor: Anchor;
  options: Options;
  close(): void;
  paste(input: HTMLTextAreaElement): Promise<void>;
}) {
  const { t } = useLocale();
  const { renderer, input, session_key, view_id, terminal_id } = anchor;
  const dispatcher = useCommandEnvironment()?.dispatcher;
  const pane = { session_key, view_id, terminal_id };
  const directory = useSyncExternalStore(dispatcher?.subscribe ?? noCommands,
    () => dispatcher?.enabledCommand(COMMAND_IDS.newTab, { pane })?.detail);
  const { shortcut, edit_keys, on_latest, on_select_all, on_split, writable } = options;
  const can_copy = useSyncExternalStore(renderer.subscribeSelection, renderer.canCopySelection);
  const host = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const session = input.closest(".terminal-session");
    if (!session) return;
    // Replaying history can replace the entire xterm mount without a React
    // render. Watch the mount only, never the frequently changing grid.
    const observer = new MutationObserver(() => {
      const current = renderer.contextMenuTarget()?.input;
      if (current === input) return;
      if (current && session.contains(current) && host.current?.contains(document.activeElement)) {
        current.focus({ preventScroll: true });
      }
      close();
    });
    observer.observe(session, { childList: true, attributeFilter: ["hidden"] });
    return () => observer.disconnect();
  }, [input, renderer, close]);
  const actions: MenuAction[] = [
    { title: t("terminal.copy_selection"), icon: "copy", shortcut: edit_keys?.copy,
      disabled: !can_copy, run: () => renderer.copySelection() },
    { title: t("terminal.paste"), icon: "paste", disabled: !writable, run: () => void paste(input) },
    { title: t("terminal.select_all"), icon: "select_all", shortcut: edit_keys?.select_all, run: on_select_all },
  ];
  if (on_latest) actions.push({ title: t("terminal.latest_output"), tooltip: t("terminal.return_to_latest_output"), icon: "locate",
    shortcut_label: shortcut(COMMAND_IDS.latestOutput), run: on_latest });
  if (on_split) actions.push(
    { title: t("pane.split_right_button"), icon: "split_right", separator: true,
      shortcut_label: shortcut("pane.split_right"), run: () => on_split("horizontal") },
    { title: t("pane.split_below_button"), icon: "split_below",
      shortcut_label: shortcut("pane.split_below"), run: () => on_split("vertical") },
  );
  if (directory && dispatcher) actions.push({
    title: t(options.ended ? "new_shell.in_last_folder" : "tabs.new_tab_here"),
    icon: "plus", directory, separator: !on_split,
    shortcut_label: shortcut(COMMAND_IDS.newTab),
    run: () => { dispatcher.execute(COMMAND_IDS.newTab, { pane }); },
  });
  // Enter must never default to Paste when Copy is unavailable.
  return createPortal(<div ref={host} onKeyDown={edit_keys?.onKeyDown}>
    <ActionMenu class_name={anchor.keyboard ? "terminal-context-menu" : "terminal-context-menu from-pointer"}
      label={t("pane.action_menu")} trigger={input}
      point={anchor.point} initial_focus="menu" actions={actions} on_close={close} />
  </div>, document.body);
}
