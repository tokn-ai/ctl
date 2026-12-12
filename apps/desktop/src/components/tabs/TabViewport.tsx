import { useLayoutEffect, useRef, useState, type ComponentPropsWithoutRef } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";

/** Reveal the full tab, including its close button, without moving focus or the page. */
export function revealTab(tab: HTMLElement | null) {
  const list = tab?.parentElement;
  if (!tab || !list || list.dataset.dragging || !list.clientWidth || list.scrollWidth <= list.clientWidth) return;
  const bounds = list.getBoundingClientRect();
  const { left, right, width } = tab.getBoundingClientRect();
  if (left < bounds.left || width > bounds.width) {
    list.scrollLeft += Math.floor(left - bounds.left);
  } else if (right > bounds.right) {
    list.scrollLeft += Math.ceil(right - bounds.right);
  }
}

type Edges = "fits" | "start" | "middle" | "end";

function hiddenSelection(list: HTMLElement): -1 | 0 | 1 {
  const tab = list.querySelector(".terminal-tab.active");
  if (!tab) return 0;
  const bounds = list.getBoundingClientRect();
  const { left, right } = tab.getBoundingClientRect();
  if (right <= bounds.left) return -1;
  if (left >= bounds.right) return 1;
  return 0;
}

function scrollEdges(list: HTMLElement): Edges {
  // Count the space taken by the controls as available when checking for a fit.
  // Otherwise their own width keeps them visible after the window grows.
  const available = list.parentElement?.clientWidth || list.clientWidth;
  if (!list.clientWidth || list.scrollWidth <= available) return "fits";
  if (list.scrollLeft <= 0) return "start";
  if (list.scrollLeft + list.clientWidth >= list.scrollWidth - 0.5) return "end";
  return "middle";
}

/** Advance to the next clipped edge. Even an oversized tab must allow progress. */
function scrollTabs(list: HTMLElement, direction: -1 | 1) {
  const bounds = list.getBoundingClientRect();
  const max = list.scrollWidth - list.clientWidth;
  const forward = direction === 1;
  let distance = list.clientWidth;
  for (let tab = forward ? list.firstElementChild : list.lastElementChild; tab;
    tab = forward ? tab.nextElementSibling : tab.previousElementSibling) {
    const { left, right, width } = tab.getBoundingClientRect();
    const clipped = forward ? right - bounds.right : bounds.left - left;
    if (clipped <= 0.5) continue;
    // Include the gutter when the next tab fits in one step. Keep paging
    // through an oversized tab so none of its contents are skipped.
    distance = width <= bounds.width ? Math.ceil(clipped) : Math.min(distance, Math.ceil(clipped));
    break;
  }
  list.scrollLeft = Math.max(0, Math.min(max, list.scrollLeft + direction * distance));
}

interface Props extends ComponentPropsWithoutRef<"div"> {
  order: readonly string[];
  active_key: string | null;
  should_follow(): boolean;
}

export function TabViewport({ order, active_key, should_follow, onScroll, ...props }: Props) {
  const { t } = useLocale();
  const tab_list = useRef<HTMLDivElement>(null);
  const followed_offset = useRef<number | null>(null);
  const [edges, setEdges] = useState<Edges>("fits");
  const [hidden, setHidden] = useState(0);
  const selected_index = active_key === null ? -1 : order.indexOf(active_key);

  function measure(list: HTMLElement) {
    const next = scrollEdges(list);
    setEdges(next);
    setHidden(next === "fits" ? 0 : hiddenSelection(list));
  }

  // Fresh shell observations should never pull a manually scrolled strip back.
  useLayoutEffect(() => {
    const list = tab_list.current!;
    const follow = selected_index >= 0 && should_follow();
    if (follow) revealTab(list.querySelector(".terminal-tab.active"));
    followed_offset.current = follow ? list.scrollLeft : null;
    measure(list);
  }, [active_key, selected_index, should_follow]);

  // ResizeObserver needs to follow replacement nodes even when the count is unchanged.
  const tab_keys = JSON.stringify(order);
  useLayoutEffect(() => {
    const list = tab_list.current!;
    measure(list);
    if (typeof ResizeObserver === "undefined") return;
    let width = list.clientWidth;
    const observer = new ResizeObserver(() => {
      // A title can shrink and then grow during attach. The browser clamps
      // the offset when the strip shrinks, even without a user scroll.
      const max_offset = list.scrollWidth - list.clientWidth;
      const offset = followed_offset.current;
      if (width !== list.clientWidth || (offset !== null && list.scrollLeft === Math.min(offset, max_offset))) {
        width = list.clientWidth;
        revealTab(list.querySelector(".terminal-tab.active"));
        followed_offset.current = list.scrollLeft;
      }
      measure(list);
    });
    observer.observe(list);
    for (const tab of list.children) observer.observe(tab);
    return () => observer.disconnect();
  }, [tab_keys]);

  function scrollButton(direction: -1 | 1) {
    const left = direction === -1;
    const label = left ? t("tabs.scroll_left") : t("tabs.scroll_right");
    const hint = hidden === direction
      ? left ? t("tabs.active_left") : t("tabs.active_right")
      : undefined;
    return (
      <button
        type="button"
        aria-label={label}
        aria-description={hint}
        title={hint ? `${label} · ${hint}` : label}
        data-active-offscreen={!!hint || undefined}
        disabled={edges === (left ? "start" : "end")}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          const list = tab_list.current!;
          scrollTabs(list, direction);
          measure(list);
        }}
      >
        <Icon name="chevron_right" />
      </button>
    );
  }

  return (
    <div className="terminal-tab-viewport">
      <div
        {...props}
        ref={tab_list}
        className="terminal-tab-list"
        role="tablist"
        data-overflow={edges === "fits" ? undefined : edges}
        onScroll={(event) => {
          measure(event.currentTarget);
          onScroll?.(event);
        }}
      />
      {edges !== "fits" && (
        <div className="terminal-tab-scroll">
          {scrollButton(-1)}
          {scrollButton(1)}
        </div>
      )}
    </div>
  );
}
