import { type ReactNode, useLayoutEffect, useRef } from "react";
import { FIND_REVEAL_EVENT } from "../../features/terminal/terminalFind";

interface PaneOverlaysProps {
  viewport: HTMLElement | null;
  finding: boolean;
  children: ReactNode;
}

export function revealPaneRect(viewport: HTMLElement, target: DOMRect) {
  const frame = viewport.getBoundingClientRect();
  const width = viewport.clientWidth;
  const height = viewport.clientHeight;
  const x = target.left - frame.left;
  const y = target.top - frame.top;
  if (x < 0 || x + target.width > width)
    viewport.scrollLeft += x - Math.max(0, (width - target.width) / 2);
  if (y < 0 || y + target.height > height)
    viewport.scrollTop += y - Math.max(0, (height - target.height) / 2);
}

// The shared terminal can be much larger than this client's window. Keep the
// controls attached to the active split, inside its visible portion.
export function PaneOverlays({ viewport, finding, children }: PaneOverlaysProps) {
  const ref = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const layer = ref.current;
    const pane = layer?.parentElement;
    if (!layer || !pane || !viewport) return;

    const position = () => {
      const frame = viewport.getBoundingClientRect();
      const bounds = pane.getBoundingClientRect();
      const insets = [
        frame.top - bounds.top,
        bounds.right - frame.left - viewport.clientWidth,
        bounds.bottom - frame.top - viewport.clientHeight,
        frame.left - bounds.left,
      ];
      layer.style.inset = insets.map((value) => `${Math.max(0, value)}px`).join(" ");
    };

    let last_reveal: { left: number; top: number } | undefined;
    const reveal = (match: HTMLElement) => {
      revealPaneRect(viewport, match.getBoundingClientRect());
      last_reveal = { left: viewport.scrollLeft, top: viewport.scrollTop };
      position();

      const visible = match.getBoundingClientRect();
      for (const control of layer.querySelectorAll(".terminal-find-bar, .terminal-latest-output")) {
        const box = control.getBoundingClientRect();
        if (visible.top < box.bottom && visible.bottom > box.top &&
            visible.left < box.right && visible.right > box.left) {
          const bounds = layer.getBoundingClientRect();
          layer.dataset.avoid = box.top < bounds.top + bounds.height / 2 ? "top" : "bottom";
          break;
        }
      }
    };

    const onReveal = (event: Event) => {
      if (event.target instanceof HTMLElement) reveal(event.target);
    };
    const onScroll = () => {
      // Growing the viewport can clamp both offsets. Only a manual pan
      // should stop following the selected match through later resizes.
      if (last_reveal && (
        viewport.scrollLeft !== Math.min(last_reveal.left, viewport.scrollWidth - viewport.clientWidth) ||
        viewport.scrollTop !== Math.min(last_reveal.top, viewport.scrollHeight - viewport.clientHeight)
      )) last_reveal = undefined;
      position();
    };
    const onResize = () => {
      const current = last_reveal && pane.querySelector<HTMLElement>(".terminal-find-current");
      if (current) reveal(current);
      else position();
    };

    delete layer.dataset.avoid;
    if (finding) pane.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    position();
    pane.addEventListener(FIND_REVEAL_EVENT, onReveal);
    viewport.addEventListener("scroll", onScroll, { passive: true });
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(onResize);
    resize?.observe(viewport);
    resize?.observe(pane);
    // Moving a divider can move a split without changing its dimensions.
    const move = new MutationObserver(position);
    move.observe(pane, { attributes: true, attributeFilter: ["style"] });
    return () => {
      move.disconnect();
      resize?.disconnect();
      pane.removeEventListener(FIND_REVEAL_EVENT, onReveal);
      viewport.removeEventListener("scroll", onScroll);
    };
  }, [viewport, finding]);

  return <div ref={ref} className="pane-overlays">{children}</div>;
}
