import { useState, type CSSProperties } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { filterRecentTabs, type RecentTabOption } from "../../features/tabs/recentTabs";
import { SearchPicker } from "../commands/SearchPicker";
import { Icon } from "../ui/Icon";
import "./RecentTabSwitcher.css";

interface RecentTabSwitcherProps {
  tabs: readonly RecentTabOption[];
  active_key: string | null;
  on_select(tab_key: string): void;
  on_dismiss(): void;
}

export function RecentTabSwitcher({ tabs, active_key, on_select, on_dismiss }: RecentTabSwitcherProps) {
  const { t, locale } = useLocale();
  const [query, setQuery] = useState("");
  const filtered = filterRecentTabs(tabs, query, locale);
  const previous = query.trim() ? null : filtered.find((tab) => tab.tab_key !== active_key);
  return (
    <SearchPicker
      title={t("tabs.switcher_title")}
      search_label={t("tabs.switcher_search")}
      empty_label={t("tabs.switcher_empty")}
      class_name="recent-tab-switcher"
      query={query}
      on_query={setQuery}
      items={filtered}
      item_key={(tab) => tab.tab_key}
      default_key={previous?.tab_key}
      on_select={on_select}
      on_dismiss={on_dismiss}
      render_option={(tab, props) => {
        const { id } = props;
        const current = tab.tab_key === active_key;
        const label_ids = [
          `${id}-title`, `${id}-host`, tab.status && `${id}-status`, tab.directory && `${id}-directory`,
        ].filter(Boolean).join(" ");
        return (
          <button
            key={tab.tab_key}
            {...props}
            aria-labelledby={label_ids}
            aria-current={current || undefined}
            data-tab-key={tab.tab_key}
            className={`${props.className} recent-tab-option`}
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
                {tab.directory ? <>
                  <span aria-hidden="true">·</span>
                  <span id={`${id}-directory`} className="recent-tab-directory" title={tab.directory}><bdi dir="ltr">{tab.directory}</bdi></span>
                </> : null}
              </span>
            </span>
          </button>
        );
      }}
    />
  );
}
