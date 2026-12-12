import { useEffect, useId, useRef, useState, type CSSProperties } from "react";
import { useCommandEnvironment, useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { detectShortcutPlatform, formatKeybinding } from "../../features/commands/keybindings";
import { defaultKeybindings } from "../../features/commands/keymap";
import { useLocale } from "../../features/i18n/LocaleContext";
import { filterRecentTabs, type RecentTabOption } from "../../features/tabs/recentTabs";
import { QuickInputFrame } from "../commands/QuickInputFrame";
import { Icon } from "../ui/Icon";
import "./RecentTabSwitcher.css";

interface RecentTabSwitcherProps {
  tabs: readonly RecentTabOption[];
  active_key: string | null;
  on_select(tab_key: string): void;
  on_dismiss(): void;
}

export function RecentTabSwitcher({
  tabs, active_key, on_select, on_dismiss,
}: RecentTabSwitcherProps) {
  const { t, locale } = useLocale();
  const list_id = useId();
  const selected_option = useRef<HTMLButtonElement>(null);
  const [query, setQuery] = useState("");
  const [highlight_key, setHighlightKey] = useState<string | null>(null);
  const filtered = filterRecentTabs(tabs, query, locale);
  const highlight_index = filtered.findIndex((tab) => tab.tab_key === highlight_key);
  const previous_index = query.trim() ? -1 : filtered.findIndex((tab) => tab.tab_key !== active_key);
  const selected_index = highlight_index >= 0 ? highlight_index : Math.max(0, previous_index);
  const selected = filtered[selected_index];
  const option_id = (index: number) => `${list_id}-option-${index}`;
  const title = t("tabs.switcher_title");
  const search_label = t("tabs.switcher_search");
  const close_label = t("common.close");
  const platform = detectShortcutPlatform();
  const environment = useCommandEnvironment();
  const cancel_binding = environment
    ? environment.keybinding(QUICK_INPUT_IDS.cancel)
    : defaultKeybindings(platform).get(QUICK_INPUT_IDS.cancel);
  const dispatcher = useCommandScope({
    commands: [
      {
        id: QUICK_INPUT_IDS.cancel,
        category: t("command.category_dialog"),
        title: close_label,
        enabled: true,
        run: on_dismiss,
      },
      {
        id: QUICK_INPUT_IDS.accept,
        category: t("command.category_dialog"),
        title,
        enabled: Boolean(selected),
        run: ({ value } = {}) => {
          const tab = value === undefined ? selected : filtered.find((item) => item.tab_key === value);
          if (tab) on_select(tab.tab_key);
        },
      },
    ],
  });

  useEffect(() => {
    selected_option.current?.scrollIntoView?.({ block: "nearest" });
  }, [selected?.tab_key, selected_index]);

  const dismiss = () => { dispatcher.execute(QUICK_INPUT_IDS.cancel); };

  return (
    <QuickInputFrame
      title={title}
      className="recent-tab-switcher"
      onDismiss={dismiss}
      onKeyDown={(event) => {
        if (event.target instanceof HTMLButtonElement && event.target.getAttribute("role") !== "option") return;
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          if (!filtered.length) return;
          event.preventDefault();
          const direction = event.key === "ArrowDown" ? 1 : -1;
          const next = (selected_index + direction + filtered.length) % filtered.length;
          setHighlightKey(filtered[next].tab_key);
        } else if (event.key === "Enter") {
          event.preventDefault();
          dispatcher.execute(QUICK_INPUT_IDS.accept);
        }
      }}
    >
      <header className="quick-input-heading recent-tab-switcher-heading">
        <h2>{title}</h2>
        <button type="button" aria-label={close_label} onClick={dismiss}>
          {cancel_binding ? formatKeybinding(cancel_binding, platform) : close_label}
        </button>
      </header>
      <div className="command-palette-input-row recent-tab-switcher-search">
        <Icon name="search" />
        <input
          value={query}
          onChange={(event) => {
            setQuery(event.currentTarget.value);
            setHighlightKey(null);
          }}
          role="combobox"
          aria-label={search_label}
          aria-autocomplete="list"
          aria-controls={list_id}
          aria-expanded={filtered.length > 0}
          aria-activedescendant={selected ? option_id(selected_index) : undefined}
          placeholder={search_label}
          autoComplete="off"
          spellCheck={false}
          autoFocus
        />
      </div>
      {!filtered.length ? <p className="command-palette-empty" role="status">{t("tabs.switcher_empty")}</p> : null}
      <div id={list_id} className="command-palette-results" role="listbox" aria-label={title} hidden={!filtered.length}>
        {filtered.map((tab, index) => {
          const current = tab.tab_key === active_key;
          const highlighted = index === selected_index;
          const id = option_id(index);
          const label_ids = [
            `${id}-title`, `${id}-host`, tab.status && `${id}-status`, tab.directory && `${id}-directory`,
          ].filter(Boolean).join(" ");
          return (
            <button
              key={tab.tab_key}
              id={id}
              ref={highlighted ? selected_option : undefined}
              type="button"
              role="option"
              tabIndex={-1}
              aria-labelledby={label_ids}
              aria-selected={highlighted}
              aria-current={current || undefined}
              data-tab-key={tab.tab_key}
              className={`command-palette-option recent-tab-option${highlighted ? " selected" : ""}`}
              onFocus={() => setHighlightKey(tab.tab_key)}
              onClick={() => dispatcher.execute(QUICK_INPUT_IDS.accept, { value: tab.tab_key })}
            >
              <Icon name={tab.kind === "task" ? "tasks" : "terminal"} class_name="recent-tab-icon" />
              <span className="recent-tab-copy">
                <span className="recent-tab-title-row">
                  <strong id={`${id}-title`} className="recent-tab-title" title={tab.title}>{tab.title}</strong>
                  {current ? <span className="recent-tab-current">{t("tabs.switcher_active")}</span> : null}
                </span>
                <span className="recent-tab-detail">
                  <span id={`${id}-host`} className="recent-tab-host" style={{ "--recent-tab-host-color": tab.host_color } as CSSProperties} title={tab.host}>{tab.host}</span>
                  {tab.status ? <><span aria-hidden="true">·</span><span id={`${id}-status`} className="recent-tab-status">{tab.status}</span></> : null}
                  {tab.directory ? (
                    <>
                      <span aria-hidden="true">·</span>
                      <span id={`${id}-directory`} className="recent-tab-directory" title={tab.directory}><bdi dir="ltr">{tab.directory}</bdi></span>
                    </>
                  ) : null}
                </span>
              </span>
            </button>
          );
        })}
      </div>
    </QuickInputFrame>
  );
}
