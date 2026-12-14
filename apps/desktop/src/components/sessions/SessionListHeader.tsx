import { type RefObject, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import type { MenuAction } from "../ui/ActionMenu";
import { useActionMenu } from "../ui/useActionMenu";
import { SidebarMenu } from "./SidebarMenu";

export interface SessionListActions {
  creating: boolean;
  loading: boolean;
  new_shell(): void;
  add_existing(): void;
  archives?(): void;
  add_host(): void;
  choose_host?(): void;
  refresh(): void;
  collapse_all?(): void;
  expand_all?(): void;
}

interface Props {
  actions: SessionListActions;
  list_id: string;
  search_trigger: RefObject<HTMLButtonElement | null>;
  search_open: boolean;
  on_search(): void;
  reveal_label: string;
  active_name?: string;
  offscreen: "above" | "below" | null;
  on_reveal?: () => void;
  compact: boolean;
  filtering: boolean;
  on_compact(): void;
}

export function SessionListHeader({
  actions, list_id, search_trigger, search_open, on_search,
  reveal_label, on_reveal, active_name, offscreen, compact, filtering, on_compact,
}: Props) {
  const { t } = useLocale();
  const menu = useActionMenu();
  const search_label = t("sidebar.search");
  // Scrolling the row back into view must not remove a focused button.
  const [return_focused, setReturnFocused] = useState(false);
  const jump = active_name && on_reveal && (offscreen || return_focused);
  const label = offscreen && active_name
    ? t(offscreen === "above" ? "sidebar.reveal_above" : "sidebar.reveal_below", { name: active_name })
    : reveal_label;

  function menuActions(): MenuAction[] {
    const items: MenuAction[] = [
      { icon: "terminal", title: t("sidebar.add_existing"), run: actions.add_existing },
    ];
    if (actions.archives) items.push({
      icon: "archive", title: t("sidebar.archives_label"), run: actions.archives,
    });
    items.push({ icon: "server", title: t("sidebar.add_host"), separator: true, run: actions.add_host });
    if (actions.choose_host) items.push({
      icon: "plug", title: t("sidebar.connect_host"), label: t("sidebar.choose_host"), run: actions.choose_host,
    });
    items.push(
      {
        icon: "locate", title: reveal_label, controls: list_id, separator: true,
        disabled: !on_reveal, run: () => on_reveal?.(),
      },
      { icon: "refresh", title: t("sidebar.refresh"), disabled: actions.loading, run: actions.refresh },
    );
    if (actions.collapse_all) items.push({
      icon: "chevron_right", title: t("sidebar.collapse_all"), controls: list_id, run: actions.collapse_all,
    });
    if (actions.expand_all) items.push({
      icon: "chevron_down", title: t("sidebar.expand_all"), controls: list_id, run: actions.expand_all,
    });
    items.push({
      icon: "compact_rows", title: t("sidebar.compact"), checked: compact, controls: list_id,
      disabled: filtering, tooltip: t(filtering ? "sidebar.compact_filter" : "sidebar.compact"),
      detail: filtering ? t("sidebar.compact_filter") : undefined, run: on_compact,
    });
    return items;
  }

  return (
    <header className="sidebar-header">
      {jump ? (
        <button type="button" className="session-return" aria-label={label} title={label} aria-controls={list_id}
          onClick={on_reveal} onFocus={() => setReturnFocused(true)} onBlur={() => setReturnFocused(false)}>
          <Icon name={!offscreen ? "locate" : offscreen === "above" ? "chevron_up" : "chevron_down"} size={13} />
          <bdi>{active_name}</bdi>
        </button>
      ) : <strong>{t("sidebar.hosts")}</strong>}
      <div className="sidebar-header-actions">
        <button className="session-new-shell" type="button" disabled={actions.creating}
          onClick={(event) => {
            // WebKit does not focus buttons on pointer activation.
            event.currentTarget.focus({ preventScroll: true });
            actions.new_shell();
          }}
        >
          <Icon name="plus" size={15} />{t("sidebar.new_shell")}
        </button>
        <button ref={search_trigger} className="icon-button session-filter-trigger" type="button"
          aria-label={search_label} aria-keyshortcuts="/" aria-expanded={search_open}
          title={t("tabs.switcher_shortcut", { title: search_label, shortcut: "/" })}
          onClick={on_search}
        >
          <Icon name="search" />
        </button>
        <SidebarMenu menu={menu} label={t("sidebar.manage_sessions")} actions={menuActions} />
      </div>
    </header>
  );
}
