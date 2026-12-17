import { createElement, useId, useMemo, type ReactNode } from "react";
import { parseDocument } from "htmlparser2";
import { ChevronDown } from "lucide-react";
import { useClampedText } from "@/hooks/useClampedText";

const blocks = new Set(["p", "div", "h3", "blockquote", "ul", "ol", "li", "pre"]);
const inline = new Set(["strong", "b", "em", "i", "u", "s", "del", "mark", "sub", "sup", "code"]);
const discard = new Set([
  "script", "style", "template", "noscript", "head", "title", "iframe", "object", "embed",
  "form", "input", "button", "select", "textarea", "audio", "video", "canvas", "svg", "math",
]);

function webLink(value?: string) {
  if (!value) return;
  try {
    const url = new URL(value);
    if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password)
      return url.href;
  } catch {
    // Keep the label of a malformed or relative link.
  }
}

function parseSynopsis(source: string, mode: "summary" | "preview" | "full") {
  // Parse without a browser DOM. Only rebuild known prose elements in React,
  // so source attributes cannot run handlers, load resources or change the page.
  const root = parseDocument(source);
  const text: string[] = [];
  let nonempty = 0;
  function render(node: (typeof root.children)[number], key: number): ReactNode {
    if (node.type === "text") {
      text.push(node.data);
      if (node.data.trim()) nonempty++;
      return node.data;
    }
    if (node.type !== "tag") return null;
    const name = node.name.replace(/^xhtml:/, "");
    if (discard.has(name)) return null;
    const tag = /^h[1-6]$/.test(name) ? "h3" : name;
    if (tag === "br" || tag === "hr") {
      text.push(" ");
      return mode === "summary" ? null : createElement(tag, { key });
    }
    const block = blocks.has(tag);
    const before = nonempty;
    if (block) text.push(" ");
    const children = node.children.map(render);
    if (block) text.push(" ");
    // Ignore empty paragraphs and links whose only child was an embedded image.
    if (mode === "summary" || nonempty === before) return null;
    if (block || inline.has(tag)) return createElement(tag, { key }, children);
    if (tag === "a" && mode === "full") {
      const href = webLink(node.attribs.href);
      if (href) {
        return (
          <a key={key} href={href} target="_blank" rel="noopener noreferrer">
            {children}
          </a>
        );
      }
    }
    return children;
  }
  const content = root.children.map(render);
  const rich = root.children.some((node) => node.type === "tag");
  return { content, rich, summary: text.join("").replace(/\s+/g, " ").trim() };
}

export function SynopsisPreview({ text }: { text: string }) {
  const summary = useMemo(() => parseSynopsis(text, "summary").summary, [text]);
  return summary ? <p className="spot-description">{summary}</p> : null;
}

export function Synopsis({ text }: { text: string }) {
  const id = useId();
  const { ref, expanded, canExpand, toggle } = useClampedText<HTMLDivElement>(text);
  // Don't leave keyboard focus targets inside the clipped part of a long description.
  const mode = canExpand && !expanded ? "preview" : "full";
  const { content, rich, summary } = useMemo(() => parseSynopsis(text, mode), [text, mode]);
  if (!summary) return null;
  return (
    <section className="detail-description">
      <h2>内容简介</h2>
      <div
        ref={ref}
        id={id}
        className={"synopsis" + (expanded ? "" : " detail-clamp")}
        data-plain={!rich || undefined}
      >
        {content}
      </div>
      {canExpand && (
        <button
          className="detail-expand"
          type="button"
          aria-controls={id}
          aria-expanded={expanded}
          onClick={toggle}
        >
          {expanded ? "收起简介" : "展开全文"}
          <ChevronDown size={16} aria-hidden="true" />
        </button>
      )}
    </section>
  );
}
