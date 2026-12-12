/** Firefox can deliver visibilitychange while React is rendering a component.
 * Notify UI subscribers once the stack unwinds, using the latest window state. */
export function onVisibilityChange(notify: (visible: boolean) => void) {
  let subscribed = true;
  let pending = false;
  function schedule() {
    if (pending) return;
    pending = true;
    queueMicrotask(() => {
      pending = false;
      if (subscribed) notify(document.visibilityState === "visible");
    });
  }
  document.addEventListener("visibilitychange", schedule);
  return () => {
    subscribed = false;
    document.removeEventListener("visibilitychange", schedule);
  };
}
