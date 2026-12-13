// Closing or selecting a pane can focus another shell before keyup.
// The guard must survive the original input's unmount.
export function suppressPaneKeyRepeats({ code, key }: Pick<KeyboardEvent, "code" | "key">) {
  const matches = (event: KeyboardEvent) => code ? event.code === code : event.key === key;
  const held = new AbortController();
  const release = () => held.abort();
  const capture = { capture: true, signal: held.signal };
  window.addEventListener("keydown", (event) => {
    if (!matches(event)) return;
    if (!event.repeat) return release();
    event.preventDefault();
    event.stopPropagation();
  }, capture);
  window.addEventListener("keyup", (event) => {
    if (matches(event)) release();
  }, capture);
  window.addEventListener("blur", release, { signal: held.signal });
}
