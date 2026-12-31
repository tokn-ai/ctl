import type { IBuffer, Terminal } from "@xterm/xterm";

// Only a legacy or unaligned preview needs a text anchor. Verified windows
// at one live cursor share an exact distance from the bottom.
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

export function captureHistorySelection(terminal: Terminal, aligned = false) {
  const buffer = terminal.buffer.active;
  const selection = terminal.getSelectionPosition();
  if (buffer.type !== "normal" || !selection || selection.end.y >= buffer.baseY) return;
  const { start, end } = selection;
  const text = terminal.getSelection();
  return (next: Terminal) => {
    const after = next.buffer.active;
    // An in-place resize mutates the buffer. Only reuse those exact cells
    // if their contents survived reflow. Swapped buffers can also be aligned.
    const shift = terminal === next ? 0
      : aligned ? after.baseY - buffer.baseY : rowShift(buffer, after, start.y);
    if (after.type !== "normal" || start.y + shift < 0 || end.y + shift >= after.baseY ||
      start.x >= next.cols || end.x > next.cols) return;
    const length = (end.y - start.y) * next.cols + end.x - start.x;
    next.select(start.x, start.y + shift, length);
    // Never silently change the text that a subsequent Copy would return.
    if (next.getSelection() !== text) next.clearSelection();
  };
}

/** Carry the user's latest navigation across the off-screen terminal swap. */
export function restoreHistoryReview(previous: Terminal, next: Terminal, offset: number, aligned = false): number {
  const before = previous.buffer.active;
  const after = next.buffer.active;
  if (previous.cols !== next.cols || before.type !== "normal" || after.type !== "normal") return offset;

  captureHistorySelection(previous, aligned)?.(next);
  // Clipped previews already carry a position beyond their available rows.
  if (aligned || !offset || offset !== before.baseY - before.viewportY) return offset;
  return after.baseY - before.viewportY - rowShift(before, after, before.viewportY);
}
