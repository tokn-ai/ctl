import { useEffect, useId, useRef, useState, type ComponentPropsWithRef, type ReactNode } from "react";
import { useCommandEnvironment, useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";
import { defaultKeybindings } from "../../features/commands/keymap";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import { QuickInputFrame } from "./QuickInputFrame";
import { QuickInputOptionGroups } from "./QuickInputField";
import "./SearchPicker.css";

interface SearchPickerProps<T> {
  title: string;
  search_label: string;
  empty_label: string;
  query: string;
  on_query(query: string): void;
  items: readonly T[];
  item_key(item: T): string;
  item_disabled?(item: T): boolean;
  item_group?(item: T): string;
  intro?: ReactNode;
  default_key?: string | null;
  /** Restore an explicit selection. If it disappeared, wait for a new choice. */
  initial_highlight_key?: string;
  on_select(key: string): void | Promise<void>;
  on_dismiss(): void;
  render_option(item: T, props: ComponentPropsWithRef<"button"> & { id: string; className: string }): ReactNode;
  class_name?: string;
  footer?: ReactNode;
  filter?: {
    label: string;
    count: number;
    pressed: boolean;
    on_toggle(): void;
  };
}

/** The caller owns filtering and item identity. Selection never leaves the search field on arrow keys. */
export function SearchPicker<T>({
  title, search_label, empty_label, query, on_query, items, item_key, item_group, intro, default_key,
  initial_highlight_key, item_disabled, on_select, on_dismiss, render_option, class_name, footer, filter,
}: SearchPickerProps<T>) {
  const { t } = useLocale();
  const list_id = useId();
  const search = useRef<HTMLInputElement>(null);
  const selected_option = useRef<HTMLButtonElement>(null);
  const [highlight_key, setHighlightKey] = useState<string | null>(initial_highlight_key ?? null);
  const options = items.map((item) => ({
    item, id: item_key(item), group: item_group?.(item), disabled: item_disabled?.(item) ?? false,
  }));
  const keys = options.filter(({ disabled }) => !disabled).map(({ id }) => id);
  // A target can disappear during discovery. Only a new query or explicit
  // navigation may choose a replacement, never a bare Enter on the next row.
  const position = highlight_key === null
    ? Math.max(0, default_key ? keys.indexOf(default_key) : 0)
    : keys.indexOf(highlight_key);
  const selected_key = keys[position];
  const selected_index = options.findIndex(({ id }) => id === selected_key);
  const option_id = (index: number) => `${list_id}-option-${index}`;
  const close_label = t("common.close");
  const platform = detectShortcutPlatform();
  const environment = useCommandEnvironment();
  const cancel_binding = environment
    ? environment.keybinding(QUICK_INPUT_IDS.cancel)
    : defaultKeybindings(platform).get(QUICK_INPUT_IDS.cancel);
  const dispatcher = useCommandScope({
    commands: [
      {
        id: QUICK_INPUT_IDS.cancel, category: t("command.category_dialog"),
        title: close_label, enabled: true, run: on_dismiss,
      },
      {
        id: QUICK_INPUT_IDS.accept, category: t("command.category_dialog"),
        title, enabled: keys.length > 0,
        run: ({ value = selected_key } = {}) => {
          if (value !== undefined && keys.includes(value)) return on_select(value);
        },
      },
    ],
  });

  useEffect(() => {
    // A live filter can insert a new match above the default result between
    // keystrokes. Keep Enter bound to the item the user has already seen.
    if (selected_key !== undefined) setHighlightKey(selected_key);
    selected_option.current?.scrollIntoView?.({ block: "nearest" });
  }, [selected_key, selected_index, query]);

  const dismiss = () => { dispatcher.execute(QUICK_INPUT_IDS.cancel); };
  function changeQuery(value: string) {
    on_query(value);
    setHighlightKey(null);
  }

  return (
    <QuickInputFrame
      title={title}
      className={`search-picker ${class_name ?? ""}`}
      onDismiss={dismiss}
      onKeyDown={(event) => {
        if (event.target instanceof HTMLButtonElement && event.target.getAttribute("role") !== "option") return;
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          if (!keys.length) return;
          event.preventDefault();
          const step = event.key === "ArrowDown" ? 1 : -1;
          const origin = position < 0 && step < 0 ? 0 : position;
          setHighlightKey(keys[(origin + step + keys.length) % keys.length]);
        } else if (event.key === "Enter") {
          event.preventDefault();
          dispatcher.execute(QUICK_INPUT_IDS.accept);
        }
      }}
    >
      <header className="quick-input-heading search-picker-heading">
        <h2>{title}</h2>
        <button type="button" aria-label={close_label} onClick={dismiss}>
          {cancel_binding ? formatKeybinding(cancel_binding, platform) : close_label}
        </button>
      </header>
      {intro}
      <div className="command-palette-input-row search-picker-search">
        <Icon name="search" />
        <input
          ref={search}
          value={query}
          onChange={(event) => changeQuery(event.currentTarget.value)}
          role="combobox"
          aria-label={search_label}
          aria-autocomplete="list"
          aria-controls={list_id}
          aria-expanded={items.length > 0}
          aria-activedescendant={selected_key !== undefined ? option_id(selected_index) : undefined}
          placeholder={search_label}
          autoComplete="off"
          spellCheck={false}
          autoFocus
        />
        {query && (
          <button type="button" className="search-picker-clear icon-button" aria-label={t("sidebar.clear_filter")}
            title={t("sidebar.clear_filter")} aria-controls={list_id}
            onClick={() => {
              changeQuery("");
              search.current?.focus();
            }}>
            <Icon name="close" size={14} />
          </button>
        )}
        {filter && (
          <button
            type="button"
            className="search-picker-filter"
            aria-pressed={filter.pressed}
            aria-controls={list_id}
            onClick={() => {
              filter.on_toggle();
              setHighlightKey(null);
              search.current?.focus();
            }}
          >
            {filter.label} <span>{filter.count}</span>
          </button>
        )}
      </div>
      {!items.length && <p className="command-palette-empty" role="status">{empty_label}</p>}
      <div id={list_id} className="command-palette-results" role="listbox" aria-label={title} hidden={!items.length}>
        <QuickInputOptionGroups items={options} renderOption={({ item, id: key, disabled }, index) => {
          const highlighted = index === selected_index;
          return render_option(item, {
            id: option_id(index),
            ref: highlighted ? selected_option : undefined,
            type: "button",
            disabled,
            role: "option",
            tabIndex: -1,
            "aria-selected": highlighted,
            className: `command-palette-option${highlighted ? " selected" : ""}`,
            onFocus: () => setHighlightKey(key),
            onClick: () => dispatcher.execute(QUICK_INPUT_IDS.accept, { value: key }),
          });
        }} />
      </div>
      {footer}
    </QuickInputFrame>
  );
}
