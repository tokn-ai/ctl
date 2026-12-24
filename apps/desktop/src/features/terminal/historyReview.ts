import type { IBuffer, Terminal } from "@xterm/xterm";

// A replacement may prepend older pages or append output missed offline.
// Try both alignments without searching thousands of rows for repeated text.
function rowShift(before: IBuffer, after: IBuffer, row: number): number {
  const shift = after.baseY - before.baseY;
  if (!shift) return 0;
  function matches(y: number, delta: number) {
    return y >= 0 && y < before.baseY && y + delta >= 0 && y + delta < after.baseY &&
      before.getLine(y)?.translateToString(true) === after.getLine(y + delta)?.translateToString(true);
  }
  if (!matches(row, 0)) return shift;
  if (!matches(row, shift)) return 0;
  // Repeated lines (especially blanks) need context. Prefer the previous
  // distance from live output when neither alignment is a better match.
  const neighbors = (delta: number) => Number(matches(row - 1, delta)) + Number(matches(row + 1, delta));
  return neighbors(0) > neighbors(shift) ? 0 : shift;
}

/** Carry the user's latest navigation across the off-screen terminal swap. */
export function restoreHistoryReview(previous: Terminal, next: Terminal, offset: number): number {
  const before = previous.buffer.active;
  const after = next.buffer.active;
  if (previous.cols !== next.cols || before.type !== "normal" || after.type !== "normal") return offset;

  const selection = previous.getSelectionPosition();
  if (selection && selection.end.y < before.baseY) {
    const { start, end } = selection;
    const shift = rowShift(before, after, start.y);
    if (start.y + shift >= 0 && end.y + shift < after.baseY) {
      const length = (end.y - start.y) * next.cols + end.x - start.x;
      next.select(start.x, start.y + shift, length);
      // Never silently change the text that a subsequent Copy would return.
      if (next.getSelection() !== previous.getSelection()) next.clearSelection();
    }
  }
  // Clipped previews already carry a position beyond their available rows.
  if (!offset || offset !== before.baseY - before.viewportY) return offset;
  return after.baseY - before.viewportY - rowShift(before, after, before.viewportY);
}
