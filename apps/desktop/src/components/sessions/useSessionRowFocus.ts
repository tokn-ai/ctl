import { useLayoutEffect, useRef } from "react";
import { navigableRows } from "./sessionListNavigation";

/** A task can finish or a session can disappear while browsing the list. */
export function useSessionRowFocus() {
  const button = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const control = button.current;
    return () => {
      const row = control?.closest(".session-row");
      if (!row || !control) return;
      const focused = document.activeElement;
      if (!row.contains(focused)) {
        // The action menu is rendered outside the list.
        const menu_id = focused?.closest(".session-menu")?.id;
        if (!menu_id || row.querySelector('[aria-expanded="true"]')?.getAttribute("aria-controls") !== menu_id) return;
      }
      const list = row.closest<HTMLElement>(".session-list");
      if (!list) return;
      const index = navigableRows(list, ".session-select").indexOf(control);
      if (index < 0) return;

      // React removes the old row after layout cleanup. Let any new focus win.
      queueMicrotask(() => {
        if (control.isConnected || !list.isConnected || list.closest("[hidden], [inert]") ||
            document.activeElement !== document.body) return;
        const rows = navigableRows(list, ".session-select");
        const sidebar = list.closest(".session-sidebar");
        const target = rows[index] ?? rows[rows.length - 1]
          ?? sidebar?.querySelector<HTMLElement>(".session-filter input:enabled")
          ?? sidebar?.querySelector<HTMLElement>(".sidebar-header button:enabled");
        target?.focus({ preventScroll: true });
      });
    };
  }, []);
  return button;
}
