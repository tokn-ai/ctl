import { useEffect, useState, useSyncExternalStore, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";

const preference_key = "ctmux.desktop.sidebar_width";
const minimum = 248;
const maximum = 560;

function readWidth() {
  try {
    const value = Number(window.localStorage.getItem(preference_key));
    if (Number.isInteger(value) && value >= minimum && value <= maximum) return value;
  } catch { /* The sidebar also works without persistent storage. */ }
  return null;
}

function subscribeWindow(on_resize: () => void) {
  window.addEventListener("resize", on_resize);
  return () => window.removeEventListener("resize", on_resize);
}

export function SidebarFrame({ hidden, children }: { hidden: boolean; children: ReactNode }) {
  const { t } = useLocale();
  const viewport = useSyncExternalStore(subscribeWindow, () => window.innerWidth);
  const [preferred, setPreferred] = useState(readWidth);
  // A narrower window only constrains the displayed width, never the preference.
  const limit = Math.max(minimum, Math.min(maximum, Math.floor(viewport / 2)));
  const width = Math.min(limit, preferred ?? (viewport <= 820 ? minimum : 272));

  function commit(value: number | null) {
    if (value === width) return;
    setPreferred(value);
    try {
      if (value === null) window.localStorage.removeItem(preference_key);
      else window.localStorage.setItem(preference_key, String(value));
    } catch { /* Keep the choice for this window. */ }
  }

  return (
    <aside hidden={hidden} className="workspace-sidebar" style={{ width }} aria-label={t("nav.workspace")} id="workspace-sidebar">
      {!hidden && <SidebarDivider width={width} limit={limit} commit={commit} />}
      {children}
    </aside>
  );
}

interface Drag {
  handle: HTMLElement;
  pointer_id: number;
  start_x: number;
}

/** Move only a guide during a drag. Changing the grid would resize live terminals. */
function SidebarDivider({ width, limit, commit }: { width: number; limit: number; commit(value: number | null): void }) {
  const { t } = useLocale();
  const [drag, setDrag] = useState<Drag | null>(null);
  const [preview, setPreview] = useState(width);
  const clamp = (value: number) => Math.max(minimum, Math.min(limit, Math.round(value)));

  useEffect(() => {
    if (!drag) return;
    const cancel = () => setDrag(null);
    const escape = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      cancel();
    };
    window.addEventListener("keydown", escape, true);
    window.addEventListener("blur", cancel);
    window.addEventListener("resize", cancel);
    return () => {
      window.removeEventListener("keydown", escape, true);
      window.removeEventListener("blur", cancel);
      window.removeEventListener("resize", cancel);
      if (drag.handle.hasPointerCapture(drag.pointer_id)) drag.handle.releasePointerCapture(drag.pointer_id);
    };
  }, [drag]);

  function adjust(event: KeyboardEvent<HTMLDivElement>) {
    if (drag || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    let next: number | null;
    switch (event.key) {
      case "ArrowLeft": next = clamp(width - 16); break;
      case "ArrowRight": next = clamp(width + 16); break;
      case "Home": next = minimum; break;
      case "End": next = limit; break;
      case "Enter": next = null; break;
      default: return;
    }
    event.preventDefault();
    event.stopPropagation();
    commit(next);
  }

  function cancelPointer(event: PointerEvent<HTMLDivElement>) {
    if (drag?.pointer_id === event.pointerId) setDrag(null);
  }

  const hint = t("nav.resize_sidebar_hint");
  const position = drag ? preview : width;
  return <>
    <div
      className="sidebar-divider"
      role="separator"
      tabIndex={0}
      data-local-shortcuts=""
      aria-controls="workspace-sidebar"
      aria-orientation="vertical"
      aria-label={t("nav.resize_sidebar")}
      aria-description={hint}
      title={hint}
      aria-valuemin={minimum}
      aria-valuemax={limit}
      aria-valuenow={position}
      aria-valuetext={`${position} px`}
      onKeyDown={adjust}
      onDoubleClick={() => commit(null)}
      onPointerDown={(event) => {
        if (event.button !== 0 || !event.isPrimary || drag) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        setPreview(width);
        setDrag({ handle: event.currentTarget, pointer_id: event.pointerId, start_x: event.clientX });
      }}
      onPointerMove={(event) => {
        if (drag && event.pointerId === drag.pointer_id) setPreview(clamp(width + event.clientX - drag.start_x));
      }}
      onPointerUp={(event) => {
        if (!drag || event.pointerId !== drag.pointer_id) return;
        setDrag(null);
        commit(clamp(width + event.clientX - drag.start_x));
      }}
      onLostPointerCapture={cancelPointer}
      onPointerCancel={cancelPointer}
    />
    {drag && <div className="sidebar-resize-guide" style={{ left: preview - 2 }} aria-hidden="true">
      <span>{preview} px</span>
    </div>}
  </>;
}
