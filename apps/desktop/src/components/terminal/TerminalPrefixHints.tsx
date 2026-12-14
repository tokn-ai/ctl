import {
  PREFIX_ACTIONS, prefixActionKey, prefixActionMode, prefixActionTitle, type resolvePrefix,
} from "../../features/commands/prefixKeymap";
import { shortcutHint } from "../../features/commands/keybindings";
import type { PrefixMode } from "../../features/commands/useTerminalPrefix";
import { useLocale } from "../../features/i18n/LocaleContext";
import "./TerminalPrefixHints.css";

interface Props {
  mode: PrefixMode;
  keymap: ReturnType<typeof resolvePrefix>;
  multiple: boolean;
  navigation_only?: boolean;
  exited?: boolean;
}

const directions = ["left", "right", "up", "down"];
const arrow_groups = [
  { ids: directions.map((d) => `pane.focus_${d}`), modifier: "", title: "pane.focus_keys" },
  { ids: directions.map((d) => `pane.resize_${d}`), modifier: "Ctrl+", title: "pane.resize_keys" },
  { ids: directions.map((d) => `pane.resize_${d}_large`), modifier: "Alt+", title: "pane.resize_large_keys" },
  { ids: directions.map((d) => `pane.move_${d}`), modifier: "", title: "pane.move_keys" },
] as const;

function Hint({ stroke, label }: { stroke: string; label: string }) {
  return <span className="prefix-hint"><kbd aria-label={stroke}>{shortcutHint(stroke)}</kbd> {label}</span>;
}

export function TerminalPrefixHints({ mode, keymap: { label, bindings }, multiple, navigation_only, exited }: Props) {
  const { t, locale } = useLocale();
  const moving = mode === "move";
  const compact = mode === "prefix";
  // Only collapse a complete set of correctly oriented arrow keys. A single
  // remap or unbound direction needs its own entries in the full guide.
  const grouped = arrow_groups.filter(({ ids, modifier }) => ids.every((id, index) => {
    const key = bindings.get(id);
    return key && prefixActionKey(key) === prefixActionKey(modifier + directions[index]);
  }));
  const focus_arrows = grouped.some((group) => group.title === "pane.focus_keys");
  const quick_navigation = focus_arrows ? "pane.focus_left" : "pane.select";
  const quick_actions = new Set(navigation_only && multiple
    ? [quick_navigation, "pane.select", "pane.previous"]
    : ["pane.split_right", "pane.split_below", multiple ? quick_navigation : "tab.new_shell_here"]);
  if (exited) quick_actions.add("tab.new_shell_here");
  const shortcuts = PREFIX_ACTIONS.map((action) => {
    const { id } = action;
    const stroke = bindings.get(id);
    if (!stroke || prefixActionMode(id) !== (moving ? "move" : "prefix")) return null;
    if (compact && !quick_actions.has(id)) return null;
    const group = grouped.find(({ ids }) => ids.includes(id));
    if (group) {
      if (id !== group.ids[0]) return null;
      return <Hint key={id} stroke={group.modifier + t("pane.arrow_keys")} label={t(group.title)} />;
    }
    const text = id === "pane.split_right" ? t("pane.split_right_button")
      : id === "pane.split_below" ? t("pane.split_below_button")
      : exited && id === "tab.new_shell_here" ? t("new_shell.in_last_folder")
      : prefixActionTitle(action, locale);
    return <Hint key={id} stroke={stroke} label={text} />;
  });
  return <div className="terminal-prefix-hints" role="status" aria-live="polite" data-mode={mode}>
    <strong>{label}{moving && t("pane.move_mode")}</strong>
    <div className="prefix-hint-keys">{shortcuts}</div>
    {!moving && <div className="prefix-hint-options">
      <Hint stroke="?" label={t(compact ? "pane.all_keys" : "pane.fewer_keys")} />
      {(compact || exited) && <Hint stroke="Esc" label={t("dialog.cancel")} />}
    </div>}
    {!compact && !exited && <span className="prefix-hint-end">
      {moving ? t("pane.move_finished") : t("pane.prefix_hint", { key: label })}
    </span>}
  </div>;
}
