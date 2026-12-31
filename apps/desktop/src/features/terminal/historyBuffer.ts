import type { Terminal } from "@xterm/xterm";
import type { TerminalHistoryRow } from "../../lib/types";
import { captureHistoryRow, historyRowAnsi } from "./historyStyle";

const MAX_COMPARISON_CELLS = 64 * 1024;

interface GridState {
  x: number;
  savedX: number;
  scrollTop: number;
  scrollBottom: number;
  tabs: Record<number, boolean>;
}

/** xterm 6 implements a scrollback change as a resize of both buffers.
 * That resets DECSTBM, reinstalls tab stops and clamps pending autowrap.
 * Preserve those grid fields while letting xterm trim, adjust savedY and
 * notify markers itself. Fall back to the full buffer on unknown versions. */
export function setHistoryCapacity(terminal: Terminal, capacity: number): void {
  if (terminal.options.scrollback === capacity) return;
  type Core = { _core?: { buffers?: { normal: GridState; alt: GridState } } };
  const buffers = (terminal as Core)._core?.buffers;
  if (!buffers || ![buffers.normal, buffers.alt].every((grid) =>
    grid?.tabs && [grid.x, grid.savedX, grid.scrollTop, grid.scrollBottom].every(Number.isInteger))) return;
  function save({ x, savedX, scrollTop, scrollBottom, tabs }: GridState) {
    return { x, savedX, scrollTop, scrollBottom, tabs: { ...tabs } };
  }
  const normal = save(buffers.normal);
  const alt = save(buffers.alt);
  try {
    terminal.options.scrollback = capacity;
  } finally {
    Object.assign(buffers.normal, normal);
    Object.assign(buffers.alt, alt);
  }
}

export interface HistoryAnchor {
  matches(rows: TerminalHistoryRow[], limit: number): boolean;
  prefix(): TerminalHistoryRow[];
  dispose(): void;
}

/** Anchor the last saved row at a known PTY offset. Later output can both
 * append and evict rows while we wait for the verified window. */
export function anchorHistory(terminal: Terminal, suffix: number, available: number): HistoryAnchor | undefined {
  const buffer = terminal.buffer.normal;
  const depth = buffer.baseY;
  if (!Number.isSafeInteger(suffix) || !Number.isSafeInteger(available) || suffix <= 0 || available < 0 || depth < suffix) return;
  function prefix(end: number) {
    const count = Math.min(available, Math.max(0, end - suffix));
    return Array.from({ length: count }, (_, index) => {
      const row = end - suffix - count + index;
      return captureHistoryRow(buffer.getLine(row), !!buffer.getLine(row + 1)?.isWrapped);
    });
  }
  if (terminal.buffer.active.type !== "normal") {
    // A checkpoint from the alternate screen uses RIS, erasing both buffers.
    const saved = prefix(depth);
    return { matches: () => false, prefix: () => saved, dispose() {} };
  }
  const marker = terminal.registerMarker(-buffer.cursorY - 1);
  return {
    matches(rows, limit) {
      // Only compare small windows synchronously at the live-write barrier.
      // A shorter retention policy must actually remove the expired prefix.
      if (rows.length !== suffix || suffix * terminal.cols > MAX_COMPARISON_CELLS ||
        !Number.isSafeInteger(limit) || depth > suffix + available || depth > limit ||
        terminal.buffer.active.type !== "normal" || marker.isDisposed ||
        marker.line + 1 < suffix || marker.line >= buffer.baseY) return false;
      const start = marker.line + 1 - suffix;
      return rows.every((row, index) => {
        const line = buffer.getLine(start + index);
        const wrapped = !!buffer.getLine(start + index + 1)?.isWrapped;
        if (!line || row.wrapped !== wrapped) return false;
        const local = captureHistoryRow(line, wrapped);
        // The daemon pads physical rows. A locally scrolled line can end
        // in untouched cells, which xterm omits when copying a live grid.
        if (local.text !== row.text) {
          if (line.translateToString(false) !== row.text) return false;
          local.text = row.text;
        }
        return historyRowAnsi(local) === historyRowAnsi(row);
      });
    },
    prefix: () => marker.isDisposed ? [] : prefix(marker.line + 1),
    dispose: () => marker.dispose(),
  };
}
