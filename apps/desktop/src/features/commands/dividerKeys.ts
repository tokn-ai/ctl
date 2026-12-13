/** The shortcut capture listener and the divider must agree on exactly
 * which strokes adjust the shared terminal grid. */
export function dividerKeyStep(
  event: Pick<KeyboardEvent, "key" | "shiftKey" | "ctrlKey" | "altKey" | "metaKey">,
  vertical: boolean,
) {
  if (event.shiftKey || event.metaKey || (event.ctrlKey && event.altKey)) return 0;
  const step = event.altKey ? 5 : 1;
  if (event.key === (vertical ? "ArrowLeft" : "ArrowUp")) return -step;
  if (event.key === (vertical ? "ArrowRight" : "ArrowDown")) return step;
  return 0;
}
