import type { IBufferLine, IBufferRange, Terminal } from "@xterm/xterm";
import { detectFileLinks, looksLikePathContinuation } from "../files/fileLinks";

const max_rows = 32;
const max_chars = 16_384;

interface Row {
  line: IBufferLine;
  y: number;
  text: string;
  start: number;
  end: number;
}

interface LogicalLine {
  rows: Row[];
  text: string;
}

interface Cell {
  x: number;
  end_x: number;
  y: number;
}

function trimBreak(left: Row, right: Row): void {
  left.end = left.text.trimEnd().length;
  right.start = right.text.length - right.text.trimStart().length;
}

/** Read the whole natural wrap before deciding whether either neighboring
 * logical line continues the path. All offsets are UTF-16, like RegExp.index. */
function logicalLineAt(terminal: Terminal, y: number): LogicalLine | undefined {
  const buffer = terminal.buffer.active;
  if (y < 1 || y > buffer.length) return;
  let first = y;
  while (first > 1 && y - first < max_rows - 1 && buffer.getLine(first - 1)?.isWrapped) first--;

  const rows: Row[] = [];
  let literal = "";
  for (let i = first; i <= buffer.length && rows.length < max_rows; i++) {
    const line = buffer.getLine(i - 1);
    if (!line || i > first && !line.isWrapped) break;
    const text = line.translateToString(true, 0, Math.min(max_chars, terminal.cols));
    if (literal.length + text.length > max_chars) break;
    rows.push({ line, y: i, text, start: 0, end: text.length });
    literal += text;
  }
  if (!rows.length || rows[rows.length - 1].y < y) return;

  // A quoted filename can contain real spaces on either side of a natural
  // wrap. Prefer that literal match whenever it already spans the break.
  let literal_links: ReturnType<typeof detectFileLinks> | undefined;
  let offset = rows[0].text.length;
  for (let i = 1; i < rows.length; i++) {
    const left = rows[i - 1];
    const right = rows[i];
    if ((left.text.endsWith(" ") || right.text.startsWith(" ")) &&
        looksLikePathContinuation(literal.slice(0, offset), literal.slice(offset))) {
      literal_links ??= detectFileLinks(literal);
      if (!literal_links.some((link) => link.start < offset && offset < link.end)) trimBreak(left, right);
    }
    offset += right.text.length;
  }
  return { rows, text: rows.map((row) => row.text.slice(row.start, row.end)).join("") };
}

/** Return the contiguous portion on the requested row. At a padded margin
 * each visible fragment gets its own hit area and the same full file target. */
function rangeOnRow(cells: Cell[], start: number, end: number, y: number, cols: number): IBufferRange | null {
  let first = cells[start];
  for (let index = start + 1; index <= end; index++) {
    const last = cells[index - 1];
    const next = cells[index];
    if (index < end && (next.y === last.y || next.y === last.y + 1 && last.end_x === cols && next.x === 1)) continue;
    if (first.y <= y && y <= last.y) return { start: { x: first.x, y: first.y }, end: { x: last.end_x, y: last.y } };
    first = next;
  }
  return null;
}

export function terminalFileLinks(terminal: Terminal, y: number): { text: string; range: IBufferRange }[] {
  const current = logicalLineAt(terminal, y);
  if (!current) return [];
  const rows = [...current.rows];
  let length = current.text.length;
  for (const direction of [-1, 1]) {
    let edge = current;
    while (rows.length < max_rows) {
      const next_y = direction < 0 ? rows[0].y - 1 : rows[rows.length - 1].y + 1;
      const next = logicalLineAt(terminal, next_y);
      if (!next || rows.length + next.rows.length > max_rows || length + next.text.length > max_chars) break;
      const [left, right] = direction < 0 ? [next, edge] : [edge, next];
      const last = left.rows[left.rows.length - 1];
      const first = right.rows[0];
      if (first.line.isWrapped || last.y + 1 !== first.y || !looksLikePathContinuation(left.text, right.text)) break;
      trimBreak(last, first);
      if (direction < 0) rows.unshift(...next.rows);
      else rows.push(...next.rows);
      length += next.text.length;
      edge = next;
    }
  }

  const cells: Cell[] = [];
  let text = "";
  for (const row of rows) {
    let offset = 0;
    for (let x = 0; x < terminal.cols && offset < row.end; x++) {
      const cell = row.line.getCell(x);
      if (!cell || cell.getWidth() === 0) continue;
      const chars = cell.getChars() || " ";
      const kept = chars.slice(Math.max(0, row.start - offset), row.end - offset);
      text += kept;
      const position = { x: x + 1, end_x: x + cell.getWidth(), y: row.y };
      for (let i = 0; i < kept.length; i++) cells.push(position);
      offset += chars.length;
    }
  }
  return detectFileLinks(text).flatMap((link) => {
    const range = rangeOnRow(cells, link.start, link.end, y, terminal.cols);
    return range ? [{ text: link.text, range }] : [];
  });
}
