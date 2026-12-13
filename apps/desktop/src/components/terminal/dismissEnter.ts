// Dismissal can unmount this pane and focus another shell before keyup.
// Keep the repeats of that one Enter press out of the new input target.
export function suppressDismissEnterRepeats() {
  const held = new AbortController();
  const release = () => held.abort();
  const capture = { capture: true, signal: held.signal };
  window.addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    if (!event.repeat) return release();
    event.preventDefault();
    event.stopPropagation();
  }, capture);
  window.addEventListener("keyup", (event) => {
    if (event.key === "Enter") release();
  }, capture);
  window.addEventListener("blur", release, { signal: held.signal });
}
