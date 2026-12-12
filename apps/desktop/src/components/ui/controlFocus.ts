import type { KeyboardEvent } from "react";

// Some WebKit configurations skip buttons during normal Tab traversal.
// Dialogs contain focus, while popovers leave both ends to the browser.
export function tabThroughControls(event: KeyboardEvent<HTMLElement>, boundary: "wrap" | "leave") {
  const root = event.currentTarget;
  const controls = [...root.querySelectorAll<HTMLElement>("input, button, textarea, select")]
    .filter((element) => element.tabIndex >= 0 && !element.matches(':disabled, [type="hidden"]') &&
      !element.closest("[hidden], [inert]"));
  const index = controls.indexOf(document.activeElement as HTMLElement);
  const next = controls[index + (event.shiftKey ? -1 : 1)];
  if (!next && boundary === "leave") return;
  event.preventDefault();
  const wrapped = controls[event.shiftKey ? controls.length - 1 : 0];
  (next ?? wrapped ?? root).focus();
}
