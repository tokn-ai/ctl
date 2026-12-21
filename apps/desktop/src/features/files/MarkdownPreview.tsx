import type { Element, Root } from "hast";
import { memo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { validWebUrl } from "../../lib/links";
import { useLocale } from "../i18n/LocaleContext";
import { parseFileLink } from "./fileLinks";
import { PreviewCode } from "./PreviewCode";

// Markdown layout does not preserve source lines. Find the innermost block
// containing the line, or the following block for an intervening blank line.
function markBlock(parent: Root | Element, line: number): boolean {
  for (const child of parent.children) {
    if (child.type !== "element" || !child.position || child.position.end.line < line) continue;
    if (!/^(p|h[1-6]|pre|hr|blockquote|[ou]l|li|table|thead|tbody|tr)$/.test(child.tagName)) continue;
    if (parent.type !== "root" && child.position.start.line > line) continue;
    if (!markBlock(child, line)) {
      const classes = child.properties.className;
      child.properties.className = [...(Array.isArray(classes) ? classes : []), "file-preview-target"];
    }
    return true;
  }
  return false;
}

interface MarkdownProps {
  text: string;
  line: number | null;
  on_link(href: string): void;
}

export const MarkdownPreview = memo(function MarkdownPreview({ text, line, on_link }: MarkdownProps) {
  const { t } = useLocale();
  return <article className="file-preview-markdown">
    <ReactMarkdown skipHtml remarkPlugins={[remarkGfm]}
      rehypePlugins={line ? [() => (tree: Root) => { markBlock(tree, line); }] : []}
      urlTransform={(url) => url.startsWith("#") || validWebUrl(url) || parseFileLink(url, "markdown") ? url : ""}
      components={{
        a: ({ href, children }) => {
          const local_file = !!href && !href.startsWith("#") && !validWebUrl(href);
          return <a href={local_file ? "#" : href || undefined} title={local_file ? href : undefined}
            onClick={(event) => { event.preventDefault(); if (href) on_link(href); }}
            onAuxClick={(event) => event.preventDefault()}>{children}</a>;
        },
        img: ({ alt }) => <span className="file-preview-image-label">{t("files.image_label", { alt: alt ?? "" })}</span>,
        code: ({ className, children }) => {
          const language = /^language-(\S+)/.exec(className ?? "")?.[1];
          return language && typeof children === "string"
            ? <PreviewCode text={children} language={language.toLowerCase()} />
            : <code>{children}</code>;
        },
      }}>{text}</ReactMarkdown>
  </article>;
});
