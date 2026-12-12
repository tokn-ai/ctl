import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import { tabThroughControls } from "../ui/controlFocus";

interface QuickInputFrameProps {
  title: string;
  described_by?: string;
  children: ReactNode;
  onDismiss(): void;
  onKeyDown?(event: KeyboardEvent<HTMLElement>): void;
  className?: string;
}

/** Shared positioning, cancellation, and focus containment for quick input. */
export function QuickInputFrame({
  title,
  described_by,
  children,
  onDismiss,
  onKeyDown,
  className,
}: QuickInputFrameProps) {
  const frameRef = useRef<HTMLElement>(null);
  useEffect(() => {
    const frame = frameRef.current;
    if (frame && !frame.contains(document.activeElement)) frame.focus();
  }, []);

  return (
    <div
      className="command-palette-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onDismiss();
      }}
    >
      <section
        ref={frameRef}
        tabIndex={-1}
        className={`command-palette${className ? ` ${className}` : ""}`}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        aria-describedby={described_by}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Tab") {
            tabThroughControls(event, "wrap");
          } else if (event.key === "Enter" && event.repeat) {
            event.preventDefault();
          } else {
            onKeyDown?.(event);
          }
        }}
      >
        {children}
      </section>
    </div>
  );
}
