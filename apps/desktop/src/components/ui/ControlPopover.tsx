import { useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { Icon } from "./Icon";
import { tabThroughControls } from "./controlFocus";
import "./controlPopover.css";

export interface ControlPopoverHandle {
  open(on_escape: () => void): void;
}

interface Props {
  ref?: Ref<ControlPopoverHandle>;
  label: string;
  title?: string;
  trigger_content?: ReactNode;
  placement?: "above" | "below" | "right";
  close_on_select?: boolean;
  children: ReactNode;
}

/** A nonmodal control group: Escape and outside interaction dismiss it without trapping focus. */
export function ControlPopover({ ref, label, title, trigger_content, placement = "above", close_on_select = false, children }: Props) {
  const [open, setOpen] = useState<{ on_escape?: () => void } | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const group = useRef<HTMLDivElement>(null);
  const focused = useRef<HTMLElement | null>(null);
  const id = useId();
  useImperativeHandle(ref, () => ({ open: (on_escape) => setOpen({ on_escape }) }), []);
  useLayoutEffect(() => {
    // Opening from a command skips the trigger. Start at the group so a
    // repeated Enter cannot accidentally activate the first action.
    if (open?.on_escape) group.current?.focus({ preventScroll: true });
  }, [open]);
  useLayoutEffect(() => {
    // A live action can disappear while focused, for example when a command
    // finishes. Keep Escape reachable without stealing focus from elsewhere.
    if (!open) focused.current = null;
    else if (focused.current && !focused.current.isConnected && document.activeElement === document.body) {
      group.current?.focus({ preventScroll: true });
    }
  });
  useEffect(() => {
    if (!open) return;
    const dismiss = (event: PointerEvent | FocusEvent) => {
      if (event.target instanceof Node && !root.current?.contains(event.target)) setOpen(null);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("focusin", dismiss);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("focusin", dismiss);
    };
  }, [open]);
  return (
    <div className="control-popover" data-placement={placement} ref={root} onKeyDown={(event) => {
      if (event.key === "Escape" && open) {
        event.stopPropagation();
        setOpen(null);
        if (open.on_escape) open.on_escape();
        else trigger.current?.focus();
      }
    }}>
      <button ref={trigger} type="button" aria-label={label} title={title ?? label} aria-expanded={!!open}
        aria-controls={open ? id : undefined} onClick={() => setOpen(open ? null : {})}>
        {trigger_content ?? <>{label}<Icon name="chevron_down" size={12} /></>}
      </button>
      {open && <div ref={group} id={id} tabIndex={-1} className="control-popover-content"
        role="group" aria-label={label} onFocus={(event) => { focused.current = event.target; }}
        onKeyDown={(event) => {
          if (event.key === "Tab" && !event.defaultPrevented && !event.altKey && !event.metaKey && !event.ctrlKey) {
            tabThroughControls(event, "leave");
          }
        }}
        onClick={(event) => {
          if (close_on_select && event.target instanceof Element && event.target.closest("button:not(:disabled)")) setOpen(null);
        }}>{children}</div>}
    </div>
  );
}
