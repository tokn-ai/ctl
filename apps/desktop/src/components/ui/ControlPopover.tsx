import { useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { Icon } from "./Icon";
import { availableControl, focusActionByKey, isPageKey, tabThroughControls } from "./controlFocus";
import { guardButtonPress, suppressKeyRepeats } from "./keyRelease";
import "./controlPopover.css";

export interface ControlPopoverHandle {
  open(on_resume: () => void): void;
}

interface Props {
  ref?: Ref<ControlPopoverHandle>;
  label: string;
  title?: string;
  description?: string;
  trigger_content?: ReactNode;
  disabled?: boolean;
  placement?: "above" | "below" | "right";
  close_on_select?: boolean;
  arrow_navigation?: boolean;
  /** Resume after Escape or another click on the trigger of a pointer-opened popover. */
  on_pointer_resume?(): void;
  children: ReactNode;
}

function moveToAction(group: HTMLElement, key: string) {
  const items = [...group.querySelectorAll("button")].filter(availableControl);
  if (items.length) focusActionByKey(group, items, key);
  else group.focus({ preventScroll: true });
}

/** A nonmodal control group: Escape and outside interaction dismiss it without trapping focus. */
export function ControlPopover({
  ref, label, title, description, trigger_content, disabled, placement = "above", close_on_select, arrow_navigation, on_pointer_resume, children,
}: Props) {
  const [open, setOpen] = useState<{ on_resume?: () => void; pointer?: boolean; initial_key?: string } | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const group = useRef<HTMLDivElement>(null);
  const focused = useRef<HTMLElement | null>(null);
  const id = useId();
  useImperativeHandle(ref, () => ({ open: (on_resume) => setOpen({ on_resume }) }), []);
  useLayoutEffect(() => {
    if (disabled && open) setOpen(null);
  }, [disabled, open]);
  useLayoutEffect(() => {
    // WebKit may leave focus on the document after a click. Start on the
    // group so Escape works and a repeated Enter cannot run the first action.
    if (!open || !group.current) return;
    if (open.initial_key) moveToAction(group.current, open.initial_key);
    else group.current.focus({ preventScroll: true });
  }, [open]);
  useLayoutEffect(() => {
    // A live action can disappear while focused, for example when a command
    // finishes. Keep Escape reachable without stealing focus from elsewhere.
    if (!open) focused.current = null;
    else if (focused.current && (!focused.current.isConnected || !availableControl(focused.current)) &&
        (document.activeElement === document.body || document.activeElement === focused.current)) {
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

  function closeAndResume() {
    setOpen(null);
    const resume = open?.pointer ? on_pointer_resume : open?.on_resume;
    if (resume) resume();
    else trigger.current?.focus({ preventScroll: true });
  }

  return (
    <div className="control-popover" data-placement={placement} ref={root} onKeyDownCapture={guardButtonPress} onKeyDown={(event) => {
      if (event.defaultPrevented) return;
      if (event.key === "Escape" && open) {
        suppressKeyRepeats(event);
        event.preventDefault();
        event.stopPropagation();
        closeAndResume();
      } else if (arrow_navigation && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey &&
          (event.key === "ArrowDown" || event.key === "ArrowUp" ||
            (open && (event.key === "Home" || event.key === "End" || isPageKey(event))))) {
        event.preventDefault();
        event.stopPropagation();
        if (group.current) moveToAction(group.current, event.key);
        else setOpen({ initial_key: event.key });
      }
    }}>
      <button ref={trigger} type="button" aria-label={label} aria-description={description}
        title={title ?? (description ? `${label} · ${description}` : label)} aria-expanded={!!open} disabled={disabled}
        aria-controls={open ? id : undefined}
        onClick={(event) => {
          const pointer = event.detail > 0;
          if (!open) setOpen({ pointer });
          else if (pointer) closeAndResume();
          else setOpen(null);
        }}>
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
