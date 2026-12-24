import type { IBuffer, Terminal } from "@xterm/xterm";

// Search only near the expected position if a full buffer rolled over.
const ANCHOR_RADIUS = 256;

function rowShift(before: IBuffer, after: IBuffer, row: number): number {
  const shift = after.baseY - before.baseY;
  function text(buffer: IBuffer, y: number) {
    return y >= 0 && y < buffer.baseY ? buffer.getLine(y)?.translateToString(true) : undefined;
  }
  const anchor = text(before, row);
  const above = text(before, row - 1);
  const below = text(before, row + 1);
  function score(y: number) {
    if (text(after, y) !== anchor) return -1;
    return Number(above !== undefined && text(after, y - 1) === above) +
      Number(below !== undefined && text(after, y + 1) === below);
  }
  // Usually either older pages were prepended or new output was appended.
  const expected = row + shift;
  const from_bottom = score(expected);
  const from_top = shift === 0 ? from_bottom : score(row);
  if (from_bottom >= 0 || from_top >= 0) return from_top > from_bottom ? 0 : shift;

  // Trimming and appending together can leave the depth unchanged. Require
  // matching context and never jump to an ambiguous repeated prompt.
  let match: number | undefined;
  const end = Math.min(after.baseY - 1, expected + ANCHOR_RADIUS);
  for (let y = Math.max(0, expected - ANCHOR_RADIUS); y <= end; y++) {
    if (score(y) <= 0) continue;
    if (match !== undefined) return shift;
    match = y;
  }
  return match === undefined ? shift : match - row;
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
