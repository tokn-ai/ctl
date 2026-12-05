import { Fragment, type CSSProperties } from "react";
import type { ArchiveLineStyles, TerminalColor, TerminalStyle } from "../../lib/types";

const palette = [
  "#000000", "#cd0000", "#00cd00", "#cdcd00", "#0000ee", "#cd00cd", "#00cdcd", "#e5e5e5",
  "#7f7f7f", "#ff0000", "#00ff00", "#ffff00", "#5c5cff", "#ff00ff", "#00ffff", "#ffffff",
];

function color(value: TerminalColor): string {
  if (value.kind === "rgb") return `rgb(${value.red}, ${value.green}, ${value.blue})`;
  const index = value.index;
  if (index < 16) return palette[index];
  if (index >= 232) {
    const grey = 8 + (index - 232) * 10;
    return `rgb(${grey}, ${grey}, ${grey})`;
  }
  const level = (component: number) => component === 0 ? 0 : 55 + 40 * component;
  const cube = index - 16;
  return `rgb(${level(Math.floor(cube / 36))}, ${level(Math.floor(cube / 6) % 6)}, ${level(cube % 6)})`;
}

function presentation(style: TerminalStyle): CSSProperties {
  const foreground = style.foreground && color(style.foreground);
  const background = style.background && color(style.background);
  return {
    color: style.inverse ? background ?? "var(--surface-1, #181b21)" : foreground,
    backgroundColor: style.inverse ? foreground ?? "var(--text-primary, #ddd)" : background,
    fontWeight: style.bold ? "bold" : undefined,
    fontStyle: style.italic ? "italic" : undefined,
    opacity: style.faint ? 0.65 : undefined,
    textDecorationLine: [style.underline && "underline", style.strikethrough && "line-through"].filter(Boolean).join(" ") || undefined,
  };
}

export function ArchiveOutput({ lines, styles }: { lines: string[]; styles: ArchiveLineStyles[] }) {
  if (!styles.length) return lines.join("\n");
  const spans_by_line = new Map(styles.map(({ line, spans }) => [line, spans]));
  return lines.map((line, index) => {
    const spans = spans_by_line.get(index);
    const newline = index > 0 ? "\n" : "";
    if (!spans?.length) return <Fragment key={index}>{newline}{line}</Fragment>;
    const characters = Array.from(line);
    let position = 0;
    const parts = spans.map((span) => {
      const end = span.start + span.length;
      const prefix = characters.slice(position, span.start).join("");
      position = end;
      return <Fragment key={span.start}>{prefix}<span style={presentation(span.style)}>{characters.slice(span.start, end).join("")}</span></Fragment>;
    });
    return <Fragment key={index}>{newline}{parts}{characters.slice(position).join("")}</Fragment>;
  });
}
