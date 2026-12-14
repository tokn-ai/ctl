import { useMemo, useState, type CSSProperties } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { filterRecentTabs, type RecentTabOption } from "../../features/tabs/recentTabs";
import { labelOffsets } from "../../features/tabs/sharedPrefixes";
import { SearchPicker } from "../commands/SearchPicker";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { SearchLabel } from "../ui/SearchLabel";
import { Icon } from "../ui/Icon";
import "./RecentTabSwitcher.css";

interface RecentTabSwitcherProps {
  tabs: readonly RecentTabOption[];
  active_key: string | null;
  pinned_tab_keys?: ReadonlySet<string>;
  unseen_output_keys?: ReadonlySet<string>;
  on_select(tab_key: string): void;
  on_dismiss(): void;
}

export function RecentTabSwitcher({
  tabs, active_key, pinned_tab_keys, unseen_output_keys, on_select, on_dismiss,
}: RecentTabSwitcherProps) {
  const { t, locale } = useLocale();
  const [query, setQuery] = useState("");
  const [unseen_only, setUnseenOnly] = useState(false);
  const name_offsets = useMemo(() => labelOffsets(tabs.map((tab) => tab.title)), [tabs]);
  const host_offsets = useMemo(() => labelOffsets(tabs.map((tab) => tab.host)), [tabs]);
  const unseen = tabs.filter((tab) => unseen_output_keys?.has(tab.tab_key));
  const filtered = filterRecentTabs(unseen_only ? unseen : tabs, query, locale);
  const previous = query.trim() ? null : filtered.find((tab) => tab.tab_key !== active_key);
  return (
    <SearchPicker
      title={t("tabs.switcher_title")}
      search_label={t("tabs.switcher_search")}
      empty_label={t("tabs.switcher_empty")}
      class_name="recent-tab-switcher"
      query={query}
      on_query={setQuery}
      filter={unseen.length || unseen_only ? {
        label: t("tabs.unseen_output"),
        count: unseen.length,
        pressed: unseen_only,
        on_toggle: () => setUnseenOnly(!unseen_only),
      } : undefined}
      items={filtered}
      item_key={(tab) => tab.tab_key}
      default_key={previous?.tab_key}
      on_select={on_select}
      on_dismiss={on_dismiss}
      render_option={(tab, props) => {
        const current = tab.tab_key === active_key;
        const pinned = pinned_tab_keys?.has(tab.tab_key);
        const activity = unseen_output_keys?.has(tab.tab_key) ? t("tabs.unseen_output") : null;
        const matches = tab.matches?.map(({ field, terms }) => ({ field, terms, label: t(`tabs.match_${field}`) }));
        const label = [tab.title, tab.host, tab.status, tab.directory, activity].filter(Boolean).join(" ");
        const description = [
          pinned && t("tabs.pinned"),
          matches?.map(({ label, terms }) => `${label} ${terms}`).join(" · "),
        ].filter(Boolean).join(" · ");
        return (
          <button
            key={tab.tab_key}
            {...props}
            aria-label={label}
            aria-description={description || undefined}
            aria-current={current || undefined}
            data-tab-key={tab.tab_key}
            className={`${props.className} recent-tab-option`}
          >
            <Icon name={tab.kind === "task" ? "tasks" : "terminal"} class_name="recent-tab-icon" />
            <span className="recent-tab-copy">
              <span className="recent-tab-title-row">
                <strong className="recent-tab-title" title={tab.title}><SearchLabel text={tab.title} offset={name_offsets.get(tab.title)} query={query} /></strong>
                {pinned && <Icon name="pin" size={13} class_name="recent-tab-pin" />}
                {activity && <span className="recent-tab-activity">{activity}</span>}
                {current ? <span className="recent-tab-current">{t("tabs.switcher_active")}</span> : null}
              </span>
              <span className="recent-tab-detail">
                <span className="recent-tab-host" style={{ "--recent-tab-host-color": tab.host_color } as CSSProperties} title={tab.host}>
                  <SearchLabel text={tab.host} offset={host_offsets.get(tab.host)} query={query} />
                </span>
                {tab.status ? <>
                  <span aria-hidden="true">·</span>
                  <span className="recent-tab-status"><SearchLabel text={tab.status} query={query} /></span>
                </> : null}
                {tab.directory ? <>
                  <span aria-hidden="true">·</span>
                  <DirectoryLabel directory={tab.directory} query={query} />
                </> : null}
              </span>
              {matches && <span className="recent-tab-matches">
                {matches.map(({ field, label, terms }) => (
                  <span key={field} className="recent-tab-match">
                    {label} <bdi>{terms}</bdi>
                  </span>
                ))}
              </span>}
            </span>
          </button>
        );
      }}
    />
  );
}
