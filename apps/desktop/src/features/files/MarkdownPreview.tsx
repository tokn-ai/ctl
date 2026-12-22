import GithubSlugger from "github-slugger";
import type { Element, Root } from "hast";
import { toString } from "hast-util-to-string";
import { memo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { validWebUrl } from "../../lib/links";
import { useLocale } from "../i18n/LocaleContext";
import { parseFileLink } from "./fileLinks";
import { PreviewCode } from "./PreviewCode";

function markTarget(element: Element) {
  const classes = element.properties.className;
  element.properties.className = [...(Array.isArray(classes) ? classes : []), "file-preview-target"];
}

// Match heading text in document order so repeated headings acquire GitHub's
// -1, -2 suffixes. No user-controlled IDs or selectors enter the document.
function markHeading(parent: Root | Element, anchor: string, slugger: GithubSlugger): boolean {
  for (const child of parent.children) {
    if (child.type !== "element") continue;
    if (/^h[1-6]$/.test(child.tagName) && child.position) {
      if (slugger.slug(toString(child)) !== anchor) continue;
      markTarget(child);
      child.properties.dataSourceLine = child.position.start.line;
      return true;
    }
    if (markHeading(child, anchor, slugger)) return true;
  }
  return false;
}

// Markdown layout does not preserve source lines. Find the innermost block
// containing the line, or the following block for an intervening blank line.
function markBlock(parent: Root | Element, line: number): boolean {
  for (const child of parent.children) {
    if (child.type !== "element" || !child.position || child.position.end.line < line) continue;
    if (!/^(p|h[1-6]|pre|hr|blockquote|[ou]l|li|table|thead|tbody|tr)$/.test(child.tagName)) continue;
    if (parent.type !== "root" && child.position.start.line > line) continue;
    if (!markBlock(child, line)) markTarget(child);
    return true;
  }
  return false;
}

interface MarkdownProps {
  text: string;
  line: number | null;
  anchor?: string;
  on_link(href: string): void;
}

export const MarkdownPreview = memo(function MarkdownPreview({ text, line, anchor, on_link }: MarkdownProps) {
  const { t } = useLocale();
  return <article className="file-preview-markdown">
    <ReactMarkdown skipHtml remarkPlugins={[remarkGfm]}
      rehypePlugins={[() => (tree: Root) => {
        if (anchor) markHeading(tree, anchor, new GithubSlugger());
        else if (line) markBlock(tree, line);
      }]}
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
