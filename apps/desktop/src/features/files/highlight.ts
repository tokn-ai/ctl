import type { RootContent } from "hast";
import { common, createLowlight } from "lowlight";

const syntax = createLowlight(common);
syntax.registerAlias({
  bash: ["bashrc", "zshrc", "bash_profile"],
  xml: ["htm", "vue"],
  objectivec: "m",
});

export interface Highlight {
  start: number;
  end: number;
  class_name: string;
}

export interface HighlightRequest {
  id: number;
  language: string;
  text: string;
}

export interface HighlightResult {
  id: number;
  tokens: Highlight[];
}

export function highlightCode({ id, language, text }: HighlightRequest): HighlightResult {
  try {
    return { id, tokens: highlight(language, text) };
  } catch {
    // A failed grammar should leave the original text and other fences intact.
    return { id, tokens: [] };
  }
}

// Keep the original text as the only source of displayed characters. Token
// ranges can straddle a line marker, e.g. inside a multiline comment.
function highlight(language: string, text: string): Highlight[] {
  if (!syntax.registered(language)) return [];
  const tokens: Highlight[] = [];
  let offset = 0;
  function visit(node: RootContent, class_name = "") {
    if (node.type === "text") {
      const start = offset;
      offset += node.value.length;
      if (class_name) tokens.push({ start, end: offset, class_name });
    } else if (node.type === "element") {
      const classes = node.properties.className;
      const style = Array.isArray(classes) ? classes.join(" ") : class_name;
      for (const child of node.children) visit(child, style);
    }
  }
  for (const node of syntax.highlight(language, text).children) visit(node);
  // Avoid expanding densely tokenized files into a huge DOM.
  return offset === text.length && tokens.length <= 20_000 ? tokens : [];
}
