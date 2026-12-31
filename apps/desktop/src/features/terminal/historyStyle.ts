import type { IBufferCell, IBufferLine } from "@xterm/xterm";
import type { TerminalColor, TerminalHistoryRow, TerminalStyle } from "../../lib/types";

const attributes = [
  ["bold", 1], ["faint", 2], ["italic", 3], ["underline", 4],
  ["blink", 5], ["inverse", 7], ["strikethrough", 9],
] as const;

function byte(value: number): number {
  if (!Number.isInteger(value) || value < 0 || value > 255) throw new Error("Invalid history color");
  return value;
}

function colorSgr(color: TerminalColor | undefined, foreground: boolean): number[] {
  if (color === undefined) return [];
  const target = foreground ? 38 : 48;
  switch (color.kind) {
    case "indexed": return [target, 5, byte(color.index)];
    case "rgb": return [target, 2, byte(color.red), byte(color.green), byte(color.blue)];
    default: throw new Error("Invalid history color kind");
  }
}

function styleSgr(style: TerminalStyle): string {
  const values = [0];
  for (const [name, code] of attributes) {
    if (style[name] !== undefined && typeof style[name] !== "boolean") throw new Error("Invalid history attribute");
    if (style[name]) values.push(code);
  }
  values.push(...colorSgr(style.foreground, true), ...colorSgr(style.background, false));
  return `\u001b[${values.join(";")}m`;
}

/** Generate SGR from typed attributes; literal rows cannot inject terminal controls. */
export function historyRowAnsi(row: TerminalHistoryRow): string {
  if (/[\u0000-\u001f\u007f-\u009f]/.test(row.text)) throw new Error("Invalid control character in terminal history");
  if (!row.styles?.length) return row.text;
  // Protocol offsets count Unicode scalar values, not UTF-16 code units or cells.
  // A BMP-only row can use string slices directly, including CJK text.
  const scalars = /[\ud800-\udbff]/.test(row.text) ? [...row.text] : undefined;
  const length = scalars?.length ?? row.text.length;
  const slice = (start: number, end?: number) =>
    scalars ? scalars.slice(start, end).join("") : row.text.slice(start, end);
  let position = 0;
  let ansi = "\u001b[0m";
  for (const span of row.styles) {
    if (!Number.isInteger(span.start) || !Number.isInteger(span.length) || span.start < position ||
      span.start < 0 || span.length <= 0 || span.start > 0xffffffff || span.length > 0xffffffff ||
      span.start + span.length > length) throw new Error("Invalid history style range");
    ansi += slice(position, span.start) + styleSgr(span.style) +
      slice(span.start, span.start + span.length) + "\u001b[0m";
    position = span.start + span.length;
  }
  return ansi + slice(position);
}

function captureColor(value: number, rgb: boolean): TerminalColor {
  return rgb ? { kind: "rgb", red: (value >> 16) & 255, green: (value >> 8) & 255, blue: value & 255 } :
    { kind: "indexed", index: value };
}

function captureStyle(cell: IBufferCell): TerminalStyle {
  const style: TerminalStyle = {};
  if (!cell.isFgDefault()) style.foreground = captureColor(cell.getFgColor(), !!cell.isFgRGB());
  if (!cell.isBgDefault()) style.background = captureColor(cell.getBgColor(), !!cell.isBgRGB());
  if (cell.isBold()) style.bold = true;
  if (cell.isDim()) style.faint = true;
  if (cell.isItalic()) style.italic = true;
  if (cell.isUnderline()) style.underline = true;
  if (cell.isBlink()) style.blink = true;
  if (cell.isInverse()) style.inverse = true;
  if (cell.isStrikethrough()) style.strikethrough = true;
  return style;
}

function sameStyle(left: IBufferCell, right: IBufferCell): boolean {
  return left.getFgColor() === right.getFgColor() && left.getBgColor() === right.getBgColor() &&
    left.isFgRGB() === right.isFgRGB() && left.isBgRGB() === right.isBgRGB() &&
    left.isBold() === right.isBold() && left.isDim() === right.isDim() &&
    left.isItalic() === right.isItalic() && left.isUnderline() === right.isUnderline() &&
    left.isBlink() === right.isBlink() && left.isInverse() === right.isInverse() &&
    left.isStrikethrough() === right.isStrikethrough();
}

/** Preserve all physical cells, including blank backgrounds and wide glyphs. */
export function captureHistoryRow(line: IBufferLine | undefined, wrapped: boolean): TerminalHistoryRow {
  const styles: NonNullable<TerminalHistoryRow["styles"]> = [];
  const row: TerminalHistoryRow = { text: "", wrapped, styles };
  // getCell fills its second argument in place. Keep the start of the
  // current style run and reuse the other cell for the rest of the run.
  let cell: IBufferCell | undefined;
  let run: IBufferCell | undefined;
  let offset = 0;
  let empty_tail = 0;
  for (let column = 0; line && column < line.length; column += 1) {
    cell = line.getCell(column, cell);
    if (!cell || cell.getWidth() === 0) continue;
    const chars = cell.getChars();
    const text = chars || " ";
    const length = text.length === 1 ? 1 : [...text].length;
    row.text += text;
    if (cell.isAttributeDefault()) {
      run = undefined;
    } else if (run && sameStyle(run, cell)) {
      styles[styles.length - 1].length += length;
    } else {
      const style = captureStyle(cell);
      if (Object.keys(style).length) {
        styles.push({ start: offset, length, style });
        const previous = run;
        run = cell;
        cell = previous;
      } else {
        run = undefined;
      }
    }
    empty_tail = !chars && !run ? empty_tail + 1 : 0;
    offset += length;
  }
  // Empty default cells must not become printed spaces on the primary grid:
  // xterm distinguishes them when trimming text and reflowing logical lines.
  if (!wrapped && empty_tail) row.text = row.text.slice(0, -empty_tail);
  return row;
}
