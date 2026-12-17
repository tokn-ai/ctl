import { useId, useImperativeHandle, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode, type Ref, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { returnOnEscape } from "../ui/controlFocus";
import { guardButtonPress } from "../ui/keyRelease";
import { SessionListHeader, type SessionListActions } from "./SessionListHeader";
import { handleSessionFilterKeys, SessionFilter } from "./SessionFilter";
import { navigableRows, pageRow } from "./sessionListNavigation";
import { useSessionListScroll } from "./useSessionListScroll";
import type { useSidebarReorder } from "./useSidebarReorder";
import "./SessionListFrame.css";

export interface SessionListHandle {
  showActiveSession?: () => void;
}

const host_selector = ".host-group-toggle, .host-group-label";

/** Keep row browsing independent of host browsing. Neither changes the active tab. */
function handleListKeys(event: KeyboardEvent<HTMLDivElement>) {
  const { target, currentTarget: list, key } = event;
  if (event.defaultPrevented || event.nativeEvent.isComposing ||
      event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
      !(target instanceof HTMLElement) || !list.contains(target)) return;

  const heading = target.matches(host_selector);
  const group = target.closest<HTMLElement>(".host-group");
  if (!group) return;
  let next: HTMLElement | null | undefined;
  if (key === "ArrowLeft" && target.matches(".session-select")) {
    next = group.querySelector(host_selector);
  } else if (key === "ArrowRight" && target.matches(".host-group-label")) {
    // An empty host has no session row to enter. Keep creation explicit.
    next = navigableRows(group, ".host-new-shell")[0];
    if (!next) return;
  } else if (key === "ArrowLeft" && target.matches(".host-new-shell")) {
    next = group.querySelector(".host-group-label");
    if (!next) return;
  } else if (heading && (key === "ArrowLeft" || key === "ArrowRight")) {
    if (!(target instanceof HTMLButtonElement)) return;
    const expanded = target.getAttribute("aria-expanded") === "true";
    const expand = key === "ArrowRight";
    if (expand !== expanded) target.click();
    else if (expand) next = navigableRows(group, ".session-select")[0];
  } else if (heading && (key === "PageUp" || key === "PageDown")) {
    next = pageRow(list, navigableRows(list, host_selector), target, key);
  } else if (heading && ["ArrowUp", "ArrowDown", "Home", "End"].includes(key)) {
    const hosts = navigableRows(list, host_selector);
    const index = hosts.indexOf(target);
    next = key === "Home" ? hosts[0] : key === "End" ? hosts[hosts.length - 1]
      : hosts[index + (key === "ArrowUp" ? -1 : 1)];
  } else return;

  event.preventDefault();
  event.stopPropagation();
  next?.focus({ preventScroll: true });
}

interface Props {
  reorder: ReturnType<typeof useSidebarReorder>;
  list_ref?: Ref<SessionListHandle>;
  actions: SessionListActions;
  children: ReactNode;
  query: string;
  compact: boolean;
  on_compact(value: boolean): void;
  selected_key: string | null;
  on_return_to_tab?(): void;
  reveal?: { name: string; clear_filter: boolean; expand(): void };
  active_row: RefObject<HTMLDivElement | null>;
  on_query(value: string): void;
}

export function SessionListFrame({
  actions, children, query, selected_key, active_row, on_query, compact, on_compact, reveal, on_return_to_tab, list_ref, reorder,
}: Props) {
  const { t } = useLocale();
  const list_id = useId();
  const { list, offscreen, rememberRow, rememberVisibleRow, rememberScroll, revealControl, trackVisibility } = useSessionListScroll({
    selected_key, active_row, query,
  });
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const search_origin = useRef<{ key: string; selected: string | null } | null>(null);
  const [focus_request, requestFocus] = useState<{ kind: "origin"; key: string } | { kind: "active" } | null>(null);
  const [open, setOpen] = useState(false);
  const filtering = !!query.trim();

  // Moving an existing DOM node can discard focus in WebKit. Restore only
  // keyboard/menu moves, leaving terminal focus alone after a pointer drag.
  useLayoutEffect(() => {
    if (!reorder.moved) return;
    const key = reorder.moved.focus_key;
    if (!key) return trackVisibility();
    const row = [...list.current!.querySelectorAll<HTMLElement>("[data-order-key]")]
      .find((item) => item.dataset.orderKey === key);
    const control = row?.querySelector<HTMLElement>(host_selector + ", .session-select");
    if (control) {
      control.focus({ preventScroll: true });
      revealControl(control);
    }
  }, [list, reorder.moved, revealControl, trackVisibility]);

  function change(value: string) {
    rememberScroll(value);
    on_query(value);
  }

  function beginSearch(key: string) {
    if (open) {
      search.current?.focus();
      return;
    }
    search_origin.current = { key, selected: selected_key };
    setOpen(true);
  }

  // Search and disclosure can replace the target. Focus once, after React
  // has restored the rows and the list's previous scroll position.
  useLayoutEffect(() => {
    if (!focus_request) return;
    const target = focus_request.kind === "active"
      ? active_row.current?.querySelector<HTMLElement>(".session-select")
      : Array.from(list.current!.querySelectorAll<HTMLElement>("[data-search-key]"))
        .find((node) => node.dataset.searchKey === focus_request.key);
    if (!target || target.matches(':disabled, [aria-disabled="true"]') || target.closest("[hidden]")) {
      trigger.current?.focus();
      return;
    }
    revealControl(target);
    target.focus({ preventScroll: true });
  }, [focus_request, active_row, list, revealControl]);

  function close() {
    const origin = search_origin.current;
    search_origin.current = null;
    setOpen(false);
    change("");
    if (origin?.selected === selected_key) requestFocus({ kind: "origin", key: origin.key });
    else trigger.current?.focus();
  }

  const showActiveSession = reveal && (() => {
    search_origin.current = null;
    if (reveal.clear_filter) {
      setOpen(false);
      change("");
    }
    reveal.expand();
    requestFocus({ kind: "active" });
  });
  useImperativeHandle(list_ref, () => ({ showActiveSession }));
  const reveal_label = t(reveal?.clear_filter ? "sidebar.reveal_filtered" : "sidebar.reveal");
  return (
    <aside className="session-sidebar" aria-label={t("sidebar.sessions_panel")} onKeyDownCapture={guardButtonPress} onKeyDown={(event) => {
      if (event.target instanceof Element && event.target.closest(".sidebar-header, .host-group-header, .session-row")) {
        returnOnEscape(event, open ? close : on_return_to_tab);
      }
      handleSessionFilterKeys(event, {
        field: search.current, list: list.current, row_selector: ".session-select", prevent_scroll: true,
        focus_search: beginSearch, dismiss: close,
      });
    }}>
      <div className="sidebar-connections">
        <SessionListHeader
          actions={actions}
          list_id={list_id}
          search_trigger={trigger}
          search_open={open}
          on_search={() => {
            search_origin.current = null;
            if (open) close();
            else setOpen(true);
          }}
          reveal_label={reveal_label}
          active_name={reveal?.clear_filter ? undefined : reveal?.name}
          offscreen={offscreen}
          on_reveal={showActiveSession}
          compact={compact}
          filtering={filtering}
          on_compact={() => {
            rememberVisibleRow();
            on_compact(!compact);
          }}
        />
        {open && (
          <SessionFilter input_ref={search} list_id={list_id} label={t("sidebar.filter")}
            auto_focus query={query} on_query={change} />
        )}
      </div>
      <div
        ref={list}
        id={list_id}
        className="session-list"
        {...reorder.handlers}
        data-dragging={reorder.dragging || undefined}
        onClick={(event) => {
          // Left and Right also activate the disclosure button via click().
          const target = event.target;
          if (!(target instanceof Element) || !target.closest(".host-group-toggle")) return;
          const heading = target.closest<HTMLElement>(".host-group-header");
          if (heading) rememberRow(heading);
        }}
        onKeyDown={handleListKeys}
        onFocus={(event) => {
          if (event.target.matches(":focus-visible")) revealControl(event.target);
        }}
      >
        {children}
      </div>
      <span className="sidebar-order-announcement" role="status" aria-atomic="true">{reorder.moved?.announcement}</span>
    </aside>
  );
}
