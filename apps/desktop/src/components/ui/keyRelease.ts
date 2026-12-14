import type { KeyboardEvent as ReactKeyboardEvent } from "react";

// An action can move focus into a terminal before keyup. Keep the guard
// alive across unmounts and let a fresh press through even after a lost keyup.
export function suppressKeyRepeats({ code, key }: Pick<KeyboardEvent, "code" | "key">) {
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

/** Let the browser perform the first button activation, including Space on keyup. */
export function guardButtonPress(event: ReactKeyboardEvent<HTMLElement>) {
  if ((event.key !== "Enter" && event.key !== " ") || event.defaultPrevented ||
    event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 ||
    !(event.target instanceof HTMLButtonElement) || !event.currentTarget.contains(event.target)) return;
  if (event.repeat) {
    event.preventDefault();
    event.stopPropagation();
  } else suppressKeyRepeats(event);
}
