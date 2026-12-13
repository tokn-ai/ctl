/** Firefox can deliver native window events during a React render. Wait for
 * the stack to unwind and combine events from the same activation. */
function subscribe(notify: () => void, { focus, visibility }: { focus: boolean; visibility: boolean }) {
  let subscribed = true;
  let pending = false;
  function schedule() {
    if (pending) return;
    pending = true;
    queueMicrotask(() => {
      pending = false;
      if (subscribed) notify();
    });
  }
  if (focus) window.addEventListener("focus", schedule);
  if (visibility) document.addEventListener("visibilitychange", schedule);
  return () => {
    subscribed = false;
    if (focus) window.removeEventListener("focus", schedule);
    if (visibility) document.removeEventListener("visibilitychange", schedule);
  };
}

export function onVisibilityChange(notify: (visible: boolean) => void) {
  return subscribe(() => notify(document.visibilityState === "visible"), { focus: false, visibility: true });
}

export function onWindowFocus(refresh: () => void, { also_on_show = false } = {}) {
  return subscribe(() => {
    if (!also_on_show || document.visibilityState === "visible") refresh();
  }, { focus: true, visibility: also_on_show });
}
