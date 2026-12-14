import { useCallback, useState, type KeyboardEvent, type MouseEvent } from "react";

/** Keep the originating control for positioning and for returning keyboard focus. */
export function useActionMenu(disabled = false) {
  const [trigger, setTrigger] = useState<HTMLElement | null>(null);
  const dismiss = useCallback(() => setTrigger(null), []);
  const context_actions = {
    onContextMenu(event: MouseEvent<HTMLElement>) {
      event.preventDefault();
      if (!disabled) setTrigger(event.currentTarget);
    },
    onKeyDown(event: KeyboardEvent<HTMLElement>) {
      if (event.nativeEvent.isComposing || event.defaultPrevented) return;
      if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
        event.preventDefault();
        event.stopPropagation();
        if (!disabled) setTrigger(event.currentTarget);
      }
    },
  };
  function toggle(event: MouseEvent<HTMLButtonElement>) {
    setTrigger(trigger ? null : event.currentTarget);
  }
  return { trigger, dismiss, disabled, context_actions, toggle };
}
