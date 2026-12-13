import { useLayoutEffect, useRef, useState, type ComponentPropsWithoutRef, type CSSProperties } from "react";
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

/** Scroll just the strip, keeping the rest of the workspace in place. */
export function focusTabTitle(button: HTMLButtonElement) {
  button.focus({ preventScroll: true });
  revealTab(button.closest(".terminal-tab"));
}

export function focusSelectedTabTitle() {
  const selected = document.querySelector<HTMLButtonElement>('.terminal-tabs [role="tab"][aria-selected="true"]');
  if (selected && !selected.closest("[hidden], [inert]")) focusTabTitle(selected);
}

type Edges = "fits" | "start" | "middle" | "end";

const min_tab_width = 140;
const compact_tab_width = 125;
const tab_gap = 3;

function tabCapacity(width: number) {
  // A compact pair keeps the neighboring tab directly reachable. Keep the
  // regular minimum when fitting three or more so folders stay legible.
  if (width < compact_tab_width * 2 + tab_gap) return 1;
  return Math.max(2, Math.floor((width + tab_gap) / (min_tab_width + tab_gap)));
}

const no_hidden_tabs = { active: 0, left: 0, right: 0 };

function hiddenTabs(list: HTMLElement, unseen: readonly Element[]) {
  const { left, right } = list.getBoundingClientRect();
  const selected = list.querySelector(".terminal-tab.active")?.getBoundingClientRect();
  const active = !selected ? 0 : selected.right <= left ? -1 : selected.left >= right ? 1 : 0;

  // Marked tabs are in strip order. Find each boundary without measuring
  // every background tab on each scroll. A partially visible tab still counts as visible.
  function boundary(past: (tab: DOMRect) => boolean) {
    let start = 0, end = unseen.length;
    while (start < end) {
      const middle = Math.floor((start + end) / 2);
      if (past(unseen[middle].getBoundingClientRect())) end = middle;
      else start = middle + 1;
    }
    return start;
  }
  return {
    active,
    left: boundary((tab) => tab.right > left),
    right: unseen.length - boundary((tab) => tab.left >= right),
  };
}

function scrollEdges(list: HTMLElement): Edges {
  // Check the minimum widths before reserving space for arrows. Expanded
  // tabs must not keep the arrows around once all titles fit again.
  const available = list.parentElement?.clientWidth || list.clientWidth;
  if (!list.clientWidth || list.scrollWidth <= list.clientWidth || tabCapacity(available) >= list.childElementCount) return "fits";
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

// The strip snaps to whole tabs. Applying each tiny trackpad delta directly
// would either snap back to the same tab or skip through the entire strip.
function listenForTabWheel(list: HTMLElement) {
  let pixels = 0;
  let last = 0;
  function wheel(event: WheelEvent) {
    const { deltaMode, deltaX, deltaY } = event;
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey ||
      list.dataset.dragging || Math.abs(deltaX) >= Math.abs(deltaY)) {
      pixels = 0;
      return;
    }
    event.preventDefault();
    if (deltaMode === WheelEvent.DOM_DELTA_PIXEL) {
      if (event.timeStamp - last > 160 || pixels * deltaY < 0) pixels = 0;
      last = event.timeStamp;
      pixels += deltaY;
      if (Math.abs(pixels) < 40) return;
    }
    pixels = 0;
    scrollTabs(list, deltaY < 0 ? -1 : 1);
  }
  list.addEventListener("wheel", wheel, { passive: false });
  return () => list.removeEventListener("wheel", wheel);
}

interface Props extends ComponentPropsWithoutRef<"div"> {
  order: readonly string[];
  active_key: string | null;
  unseen_output_keys?: ReadonlySet<string>;
  should_follow(): boolean;
}

export function TabViewport({ order, active_key, unseen_output_keys, should_follow, onScroll, ...props }: Props) {
  const { t } = useLocale();
  const tab_list = useRef<HTMLDivElement>(null);
  const scroll_controls = useRef<HTMLDivElement>(null);
  const following = useRef<{ offset: number; prefer_focus: boolean } | null>(null);
  const [edges, setEdges] = useState<Edges>("fits");
  const [capacity, setCapacity] = useState(1);
  const unseen_tabs = useRef<Element[]>([]);
  const [hidden, setHidden] = useState(no_hidden_tabs);
  const selected_index = active_key === null ? -1 : order.indexOf(active_key);
  const fits = edges === "fits";

  useLayoutEffect(() => {
    if (!fits) return listenForTabWheel(tab_list.current!);
  }, [fits]);

  function followTab(list: HTMLElement, prefer_focus: boolean) {
    // Resize keeps a moved or pinned title in view. An explicit selection
    // wins even while the previous title still has keyboard focus.
    const focused = prefer_focus ? list.querySelector<HTMLElement>(".terminal-tab:focus-within") : null;
    revealTab(focused ?? list.querySelector(".terminal-tab.active"));
    following.current = { offset: list.scrollLeft, prefer_focus: !!focused };
  }

  function measureHidden(list: HTMLElement, fits: boolean) {
    const next = fits ? no_hidden_tabs : hiddenTabs(list, unseen_tabs.current);
    setHidden((previous) => previous.active === next.active && previous.left === next.left && previous.right === next.right
      ? previous : next);
  }

  function measure(list: HTMLElement) {
    const next = scrollEdges(list);
    if (next === "fits" && scroll_controls.current?.contains(document.activeElement)) {
      const target = list.querySelector<HTMLButtonElement>('[role="tab"][tabindex="0"]')
        ?? list.closest(".terminal-tabs")?.querySelector<HTMLButtonElement>(".terminal-tab-launch");
      target?.focus({ preventScroll: true });
    }
    setCapacity(tabCapacity(list.clientWidth));
    setEdges(next);
    measureHidden(list, next === "fits");
  }

  // New output can change the hints without moving the strip or focus.
  const tab_keys = JSON.stringify(order);
  useLayoutEffect(() => {
    const list = tab_list.current!;
    unseen_tabs.current = unseen_output_keys?.size ? [...list.querySelectorAll(".terminal-tab[data-unseen-output]")] : [];
    measureHidden(list, fits);
  }, [tab_keys, unseen_output_keys, fits]);

  // Scroll position and fresh shell observations must not restart following.
  useLayoutEffect(() => {
    const list = tab_list.current!;
    if (selected_index >= 0 && should_follow()) followTab(list, false);
    else following.current = null;
    measure(list);
  }, [active_key, selected_index, should_follow]);

  // ResizeObserver needs to follow replacement nodes even when the count is unchanged.
  useLayoutEffect(() => {
    const list = tab_list.current!;
    if (!should_follow()) following.current = null;
    measure(list);
    if (typeof ResizeObserver === "undefined") return;
    let width = list.clientWidth;
    const observer = new ResizeObserver(() => {
      // A title can shrink and then grow during attach. The browser clamps
      // the offset when the strip shrinks, even without a user scroll.
      const max_offset = list.scrollWidth - list.clientWidth;
      const previous = following.current;
      if (width !== list.clientWidth) {
        width = list.clientWidth;
        followTab(list, true);
      } else if (previous && list.scrollLeft === Math.min(previous.offset, max_offset)) {
        followTab(list, previous.prefer_focus);
      }
      measure(list);
    });
    observer.observe(list);
    for (const tab of list.children) observer.observe(tab);
    return () => observer.disconnect();
  }, [tab_keys, should_follow]);

  // Recheck the selected tab once the new widths are applied. A pin or move
  // owns the scroll position until the next selection or viewport resize.
  useLayoutEffect(() => {
    const list = tab_list.current!;
    if (!following.current) return;
    followTab(list, following.current.prefer_focus);
    measure(list);
  }, [capacity, fits]);

  function scrollButton(direction: -1 | 1) {
    const left = direction === -1;
    // Native disabled drops focus at the edge, taking Escape with it.
    const unavailable = edges === (left ? "start" : "end");
    const label = left ? t("tabs.scroll_left") : t("tabs.scroll_right");
    const active = hidden.active === direction;
    const count = left ? hidden.left : hidden.right;
    const hint = [
      active && (left ? t("tabs.active_left") : t("tabs.active_right")),
      count > 0 && t("tabs.unseen_count", { count }),
    ].filter(Boolean).join(" · ") || undefined;
    return (
      <button
        type="button"
        aria-label={label}
        aria-description={hint}
        title={hint ? `${label} · ${hint}` : label}
        data-active-offscreen={active || undefined}
        data-unseen-output={count > 0 || undefined}
        aria-disabled={unavailable || undefined}
        tabIndex={unavailable ? -1 : undefined}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          if (unavailable) return;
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
        style={{
          ...props.style,
          "--tab-min-width": `${order.length === 2 ? compact_tab_width : min_tab_width}px`,
          "--tab-gap": `${tab_gap}px`,
          "--tabs-in-view": capacity,
        } as CSSProperties}
        data-overflow={fits ? undefined : edges}
        onScroll={(event) => {
          measure(event.currentTarget);
          onScroll?.(event);
        }}
      />
      {!fits && (
        <div ref={scroll_controls} className="terminal-tab-scroll">
          {scrollButton(-1)}
          {scrollButton(1)}
        </div>
      )}
    </div>
  );
}
