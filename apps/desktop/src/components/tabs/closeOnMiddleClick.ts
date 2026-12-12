import type { MouseEvent } from "react";

/** Even a listed-only row can start autoscroll and consume the next click. */
export function preventMiddleAutoscroll(event: MouseEvent<HTMLElement>) {
  if (event.button === 1) event.preventDefault();
}

/** Keep focus on press. Releasing outside the tab or row cancels the close. */
export function closeOnMiddleClick(close?: (target: HTMLElement) => void) {
  return {
    onMouseDown: preventMiddleAutoscroll,
    onAuxClick(event: MouseEvent<HTMLElement>) {
      if (event.button !== 1 || event.defaultPrevented) return;
      event.preventDefault();
      close?.(event.currentTarget);
    },
  };
}
