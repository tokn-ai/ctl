import { useLayoutEffect, useRef, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { FindMap } from "../../features/terminal/findMap";

interface Props {
  map: FindMap;
  current: number;
  total: number;
  status: string;
  on_previous(): void;
  on_next(): void;
  on_seek(position: number): void;
  input: RefObject<HTMLInputElement | null>;
}

export function TerminalFindMap({ map, current, total, status, on_previous, on_next, on_seek, input }: Props) {
  const { t } = useLocale();
  const label = t("terminal.find_map");
  const slider = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const control = slider.current;
    // Live output can trim the other hits while the slider has keyboard focus.
    return () => {
      if (control === document.activeElement) input.current?.focus({ preventScroll: true });
    };
  }, [input]);
  return (
    <div
      ref={slider}
      className="terminal-find-map"
      role="slider"
      tabIndex={0}
      aria-label={label}
      title={label}
      aria-valuemin={1}
      aria-valuemax={total}
      aria-valuenow={current}
      aria-valuetext={status}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey || event.nativeEvent.isComposing) return;
        switch (event.key) {
          case "Home": on_seek(0); break;
          case "End": on_seek(1); break;
          case "ArrowLeft":
          case "ArrowDown": if (current > 1) on_previous(); break;
          case "ArrowRight":
          case "ArrowUp": if (current < total) on_next(); break;
          default: return;
        }
        event.preventDefault();
        event.stopPropagation();
      }}
      onMouseDown={(event) => event.preventDefault()}
      onClick={(event) => {
        const { left, width } = event.currentTarget.getBoundingClientRect();
        if (width > 0) on_seek(Math.min(1, Math.max(0, (event.clientX - left) / width)));
        input.current?.focus({ preventScroll: true });
      }}
    >
      <svg viewBox="0 0 1000 10" preserveAspectRatio="none" aria-hidden="true">
        <path d={map.marks.map((mark) => `M${mark * 1000} 1v8`).join("")} vectorEffect="non-scaling-stroke" />
      </svg>
      <span style={{ left: `${map.active * 100}%` }} />
    </div>
  );
}
