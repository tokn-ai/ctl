import type { Terminal } from "@xterm/xterm";
import type { TerminalHistoryRow, TerminalStyle } from "../../src/lib/types";

// The experiment uses xterm 6's own Unicode table and per-terminal CSS.
// Keep these private dependencies out of the application.
export function cellWidth(terminal: Terminal) {
  type Core = { _core: { unicodeService: { wcwidth(cp: number): number } } };
  const unicode = (terminal as unknown as Core)._core.unicodeService;
  return (ch: string) => unicode.wcwidth(ch.codePointAt(0)!);
}

function attributes(style: TerminalStyle) {
  const classes = [];
  if (style.bold) classes.push("xterm-bold");
  if (style.faint) classes.push("xterm-dim");
  if (style.italic) classes.push("xterm-italic");
  if (style.underline) classes.push("xterm-underline-1");
  if (style.strikethrough) classes.push("xterm-strikethrough");
  let css = "";
  for (const foreground of [true, false]) {
    const color = foreground !== !!style.inverse ? style.foreground : style.background;
    if (color?.kind === "rgb") {
      const property = foreground ? "color" : "background-color";
      css += property + ":rgb(" + [color.red, color.green, color.blue] + ");";
    } else if (color || style.inverse) {
      const index = color?.index ?? 257; // xterm's inverted default
      const bright = foreground && style.bold && index < 8;
      classes.push((foreground ? "xterm-fg-" : "xterm-bg-") + (bright ? index + 8 : index));
    }
  }
  return { classes: classes.join(" "), css };
}

/** Rotate existing physical rows on small scrolls. Only changed spans need text or style writes. */
export class VirtualRows {
  readonly element = document.createElement("div");
  private readonly meter = document.createElement("span");
  private readonly widths = new Map<string, number>();
  private readonly pixels: number;
  private readonly width;
  private top = -Infinity;
  private readonly selection = document.createElement("div");

  constructor(host: HTMLElement, private readonly live: Terminal) {
    const screen = live.element!.querySelector<HTMLElement>(".xterm-screen")!;
    const rows = screen.querySelector<HTMLElement>(".xterm-rows")!;
    const owner = [...live.element!.classList].find(name => name.startsWith("xterm-dom-renderer-owner-"));
    if (!owner) throw Error("Expected the xterm 6 DOM renderer");
    host.classList.add(owner);
    this.pixels = screen.getBoundingClientRect().width / live.cols;
    this.width = cellWidth(live);
    this.element.className = "xterm-rows";
    this.element.style.width = screen.style.width;
    this.element.style.letterSpacing = getComputedStyle(rows).letterSpacing;
    for (const row of rows.children) this.element.append(row.cloneNode(false));
    Object.assign(this.meter.style, {
      position: "absolute", left: "0", top: "0", whiteSpace: "pre", visibility: "hidden",
      fontKerning: "none", fontFamily: live.options.fontFamily, fontSize: live.options.fontSize + "px",
    });
    this.selection.className = "xterm-rows";
    this.selection.style.cssText = "position:absolute;inset:0;pointer-events:none";
    this.selection.style.letterSpacing = this.element.style.letterSpacing;
    host.append(this.element, this.meter, this.selection);
  }

  // Clip a second copy of each visible selected row to terminal cell boundaries.
  highlight(start: number, end: number) {
    const { cols, options } = this.live;
    this.selection.replaceChildren();
    for (let i = 0; i < this.element.childElementCount; ++i) {
      const base = (this.top + i) * cols;
      if (end <= base || start >= base + cols) continue;
      const row = this.element.children[i].cloneNode(true) as HTMLElement;
      const left = Math.max(0, start - base) * this.pixels;
      const right = Math.max(0, base + cols - end) * this.pixels;
      Object.assign(row.style, {
        position: "absolute", top: i * parseFloat(row.style.height) + "px",
        clipPath: "inset(0 " + right + "px 0 " + left + "px)",
        backgroundColor: options.theme!.selectionBackground,
      });
      for (const span of row.querySelectorAll("span")) {
        span.style.background = "transparent";
        span.style.color = options.theme!.selectionForeground!;
      }
      this.selection.append(row);
    }
  }

  show(top: number, first: number, data: TerminalHistoryRow[]) {
    const delta = top - this.top;
    const root = this.element;
    const height = root.childElementCount;
    if (Math.abs(delta) < height) {
      for (let i = 0; i < delta; ++i) root.append(root.firstElementChild!);
      for (let i = 0; i > delta; --i) root.prepend(root.lastElementChild!);
    }
    this.top = top;
    this.selection.replaceChildren();
    for (let i = 0; i < height; ++i) {
      if (i + delta >= 0 && i + delta < height) continue;
      this.draw(root.children[i], data[top - first + i]);
    }
  }

  // Match xterm's spacing when the fallback font has a different advance.
  private spacing(text: string, columns: number, style: TerminalStyle) {
    if (/^[ -~]$/.test(text)) return 0;
    const key = Number(!!style.bold) + "-" + Number(!!style.italic) + text;
    let width = this.widths.get(key);
    if (width === undefined) {
      this.meter.className = (style.bold ? "xterm-bold " : "") + (style.italic ? "xterm-italic" : "");
      this.meter.textContent = text.repeat(32);
      width = this.meter.offsetWidth / 32;
      if (this.widths.size >= 1024) this.widths.clear();
      this.widths.set(key, width);
    }
    return columns * this.pixels - width;
  }

  private draw(line: Element, row: TerminalHistoryRow) {
    // Span offsets are Unicode scalars. Do not feed saved text through the VT parser.
    const scalars = /[\ud800-\udbff]/.test(row.text) ? [...row.text] : undefined;
    let at = 0, index = 0;
    const run = (end: number, style: TerminalStyle = {}) => {
      if (end <= at) return;
      const text = scalars ? scalars.slice(at, end).join("") : row.text.slice(at, end);
      at = end;
      const { classes, css } = attributes(style);
      const emit = (value: string, spacing = 0) => {
        const span = (line.children[index++] ?? line.appendChild(document.createElement("span"))) as HTMLElement;
        if (span.className !== classes) span.className = classes;
        const rule = css + (spacing ? "letter-spacing:" + spacing + "px;" : "");
        if (span.getAttribute("style") !== (rule || null)) {
          if (rule) span.setAttribute("style", rule);
          else span.removeAttribute("style");
        }
        const content = style.underline ? value.replace(/ /g, "\u00a0") : value;
        if (span.textContent !== content) span.textContent = content;
      };
      if (/^[ -~]*$/.test(text)) return emit(text);
      let group = "", spacing = 0, glyph = "", width = 0;
      const finish = () => {
        const next = this.spacing(glyph, width, style);
        if (group && next !== spacing) {
          emit(group, spacing);
          group = "";
        }
        spacing = next;
        group += glyph;
        glyph = "";
      };
      for (const character of text) {
        const columns = this.width(character);
        if (columns && glyph) finish();
        if (columns) width = columns;
        glyph += character;
      }
      finish();
      emit(group, spacing);
    };
    for (const { start, length, style } of row.styles ?? []) {
      run(start);
      run(start + length, style);
    }
    run(scalars?.length ?? row.text.length);
    while (line.childElementCount > index) line.lastElementChild!.remove();
  }
}
