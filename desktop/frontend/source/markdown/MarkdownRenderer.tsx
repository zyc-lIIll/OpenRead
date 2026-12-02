import { useMemo, type MouseEvent } from "react";
import Markdown, { type Components } from "react-markdown";
import rehypeKatex from "rehype-katex";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import { unified } from "unified";
import "katex/dist/katex.min.css";

type MarkdownNode = {
  type: string;
  tagName?: string;
  properties?: { className?: unknown };
  position?: { start: { offset?: number }; end: { offset?: number } };
  children?: MarkdownNode[];
};
type SourceRange = { start: number; end: number };
export type MarkdownCitation = { index: number; label: string; key: string; value: unknown };

function isEscaped(markdown: string, index: number) {
  let backslashes = 0;
  for (let cursor = index - 1; cursor >= 0 && markdown[cursor] === "\\"; cursor--) backslashes++;
  return backslashes % 2 === 1;
}

function blockContinuationPrefix(value: string) {
  let rest = value;
  let prefix = "";
  while (rest) {
    const indentation = /^[ \t]{0,3}/.exec(rest)?.[0] ?? "";
    prefix += indentation;
    rest = rest.slice(indentation.length);
    if (!rest) return prefix;
    if (rest.startsWith(">")) {
      prefix += ">";
      rest = rest.slice(1);
      const spacing = /^[ \t]?/.exec(rest)?.[0] ?? "";
      prefix += spacing;
      rest = rest.slice(spacing.length);
      continue;
    }
    const listMarker = /^(?:[-+*]|\d+[.)])[ \t]+/.exec(rest)?.[0];
    if (listMarker) {
      prefix += " ".repeat(listMarker.length);
      rest = rest.slice(listMarker.length);
      continue;
    }
    return undefined;
  }
  return prefix;
}

function lineBounds(markdown: string, index: number) {
  const start = markdown.lastIndexOf("\n", index - 1) + 1;
  const end = markdown.indexOf("\n", index);
  return { start, end: end === -1 ? markdown.length : end };
}

export function safeExternalUrl(value: string | undefined) {
  if (!value) return undefined;
  try {
    const url = new URL(value);
    return (url.protocol === "http:" || url.protocol === "https:") && url.hostname && !url.username && !url.password
      ? url.href
      : undefined;
  } catch {
    return undefined;
  }
}

function safeMarkdownUrl(value: string) {
  return safeExternalUrl(value) ?? (value.startsWith("#") ? value : undefined);
}

function codePointOffset(markdown: string, index: number) {
  let offset = 0;
  for (const character of markdown) {
    if (index <= 0) break;
    offset += character.length;
    index--;
  }
  return offset;
}

function citationProtectedRanges(markdown: string) {
  const tree = unified().use(remarkParse).use(remarkMath).parse(markdown) as unknown as MarkdownNode;
  const ranges: { start: number; end: number; block: boolean }[] = [];
  const visit = (node: MarkdownNode) => {
    const start = node.position?.start.offset;
    const end = node.position?.end.offset;
    if (start !== undefined && end !== undefined
      && ["code", "inlineCode", "math", "inlineMath"].includes(node.type)) {
      const source = markdown.slice(start, end);
      const line = lineBounds(markdown, start);
      const lineEnd = lineBounds(markdown, end).end;
      const singleLineBlockMath = node.type === "inlineMath" && source.startsWith("$$") && source.endsWith("$$")
        && !source.includes("\n") && blockContinuationPrefix(markdown.slice(line.start, start)) !== undefined
        && markdown.slice(end, lineEnd).trim() === "";
      ranges.push({ start, end, block: node.type === "code" || node.type === "math" || singleLineBlockMath });
    }
    node.children?.forEach(visit);
  };
  visit(tree);
  ranges.sort((a, b) => a.start - b.start);

  for (let index = 0; index < markdown.length;) {
    const protectedRange = ranges.find((range) => range.start <= index && index < range.end);
    if (protectedRange) { index = protectedRange.end; continue; }
    const opener = markdown.startsWith("\\(", index)
      ? { close: "\\)", block: false }
      : markdown.startsWith("\\[", index) ? { close: "\\]", block: true } : undefined;
    if (!opener || isEscaped(markdown, index)) { index++; continue; }

    let closeIndex = index + 2;
    while (closeIndex < markdown.length) {
      const nested = ranges.find((range) => range.start <= closeIndex && closeIndex < range.end);
      if (nested) closeIndex = nested.end;
      else if (markdown.startsWith(opener.close, closeIndex) && !isEscaped(markdown, closeIndex)) break;
      else closeIndex++;
    }
    if (closeIndex < markdown.length) {
      ranges.push({ start: index, end: closeIndex + 2, block: opener.block });
      index = closeIndex + 2;
    } else index += 2;
  }
  return ranges;
}

function addCitationLinks(markdown: string, citations: MarkdownCitation[]) {
  if (!citations.length) return markdown;
  const protectedRanges = citationProtectedRanges(markdown);
  let result = markdown;
  const indexed = citations.map((citation, key) => {
    let offset = codePointOffset(markdown, citation.index);
    const protectedRange = protectedRanges.find((range) => (offset > range.start && offset < range.end)
      || (range.block && offset === range.end));
    const block = !!protectedRange?.block;
    if (protectedRange) {
      offset = protectedRange.end;
      if (block) while (offset < markdown.length && /[\r\n]/.test(markdown[offset])) offset++;
    }
    return { citation, key, offset, block };
  })
    .sort((a, b) => b.offset - a.offset || b.key - a.key);
  for (const { citation, key, offset, block } of indexed) {
    const marker = block
      ? `${offset > 0 && markdown[offset - 1] !== "\n" ? "\n" : ""}[${citation.label}](#openread-citation-${key})${offset < markdown.length ? "\n" : ""}`
      : ` [${citation.label}](#openread-citation-${key})`;
    result = result.slice(0, offset) + marker + result.slice(offset);
  }
  return result;
}

function prepareMathDelimiters(markdown: string) {
  const tree = unified().use(remarkParse).use(remarkMath).parse(markdown) as unknown as MarkdownNode;
  const protectedRanges: SourceRange[] = [];
  const replacements: { start: number; length: number; value: string }[] = [];
  const visit = (node: MarkdownNode) => {
    const start = node.position?.start.offset;
    const end = node.position?.end.offset;
    if (start !== undefined && end !== undefined) {
      const range = { start, end };
      if (node.type === "code" || node.type === "inlineCode" || node.type === "math" || node.type === "inlineMath") {
        protectedRanges.push(range);
      }
      if (node.type === "inlineMath") {
        const source = markdown.slice(start, end);
        const line = lineBounds(markdown, start);
        const lineEnd = lineBounds(markdown, end).end;
        const continuation = source.startsWith("$$") && source.endsWith("$$") && !source.includes("\n")
          ? blockContinuationPrefix(markdown.slice(line.start, start))
          : undefined;
        if (continuation !== undefined && markdown.slice(end, lineEnd).trim() === "") {
          replacements.push(
            { start, length: 2, value: `$$\n${continuation}` },
            { start: end - 2, length: 2, value: `\n${continuation}$$` },
          );
        }
      }
    }
    node.children?.forEach(visit);
  };
  visit(tree);
  protectedRanges.sort((a, b) => a.start - b.start);

  let rangeIndex = 0;
  for (let index = 0; index < markdown.length;) {
    while (rangeIndex < protectedRanges.length && protectedRanges[rangeIndex].end <= index) rangeIndex++;
    const protectedRange = protectedRanges[rangeIndex];
    if (protectedRange && protectedRange.start <= index) {
      index = protectedRange.end;
      rangeIndex++;
      continue;
    }

    const opener = markdown.startsWith("\\(", index)
      ? { close: "\\)", opening: "$", closing: "$", block: false }
      : markdown.startsWith("\\[", index)
        ? { close: "\\]", opening: "$$", closing: "$$", block: true }
        : undefined;
    if (!opener || isEscaped(markdown, index)) {
      index++;
      continue;
    }

    let closeIndex = index + 2;
    let closeRangeIndex = rangeIndex;
    while (closeIndex < markdown.length) {
      while (closeRangeIndex < protectedRanges.length && protectedRanges[closeRangeIndex].end <= closeIndex) closeRangeIndex++;
      const protectedCloseRange = protectedRanges[closeRangeIndex];
      if (protectedCloseRange && protectedCloseRange.start <= closeIndex) {
        closeIndex = protectedCloseRange.end;
        closeRangeIndex++;
      } else if (markdown.startsWith(opener.close, closeIndex) && !isEscaped(markdown, closeIndex)) {
        break;
      } else {
        closeIndex++;
      }
    }
    if (closeIndex < markdown.length) {
      if (!opener.block) {
        replacements.push(
          { start: index, length: opener.close.length, value: opener.opening },
          { start: closeIndex, length: opener.close.length, value: opener.closing },
        );
      } else {
        const line = lineBounds(markdown, index);
        const closeLineEnd = lineBounds(markdown, closeIndex).end;
        const continuation = blockContinuationPrefix(markdown.slice(line.start, index));
        if (continuation !== undefined && markdown.slice(closeIndex + opener.close.length, closeLineEnd).trim() === "") {
          replacements.push(
            { start: index, length: opener.close.length, value: `$$\n${continuation}` },
            { start: closeIndex, length: opener.close.length, value: `\n${continuation}$$` },
          );
        }
      }
      index = closeIndex + 2;
      rangeIndex = closeRangeIndex;
    } else {
      index += 2;
    }
  }

  replacements.sort((a, b) => a.start - b.start);
  let output = "";
  let cursor = 0;
  for (const replacement of replacements) {
    output += markdown.slice(cursor, replacement.start) + replacement.value;
    cursor = replacement.start + replacement.length;
  }
  return output + markdown.slice(cursor);
}

function rehypeKeepFencedMathAsCode() {
  return (tree: MarkdownNode) => {
    const visit = (node: MarkdownNode, parentTag?: string) => {
      if (node.type === "element" && node.tagName === "code" && parentTag === "pre") {
        const classes = node.properties?.className;
        if (Array.isArray(classes) && classes.includes("language-math")
          && !classes.includes("math-display") && !classes.includes("math-inline")) {
          node.properties = { ...node.properties, className: classes.map((name) => name === "language-math" ? "language-text" : name) };
        }
      }
      node.children?.forEach((child) => visit(child, node.type === "element" ? node.tagName : undefined));
    };
    visit(tree);
  };
}

export function MarkdownRenderer({ markdown, onOpenExternal, citations = [], onCitationClick }: {
  markdown: string;
  onOpenExternal: (event: MouseEvent<HTMLAnchorElement>, url: string) => void;
  citations?: MarkdownCitation[];
  onCitationClick?: (citation: MarkdownCitation["value"]) => void;
}) {
  const renderedMarkdown = useMemo(() => prepareMathDelimiters(addCitationLinks(markdown, citations)), [citations, markdown]);
  const components = useMemo<Components>(() => ({
    a({ href, children }) {
      const citationIndex = /^#openread-citation-(\d+)$/.exec(href ?? "");
      if (citationIndex && onCitationClick) {
        const citation = citations[Number(citationIndex[1])];
        if (citation) return <button type="button" className="markdown-citation"
          onClick={() => onCitationClick(citation.value)}>{children}</button>;
      }
      const url = safeMarkdownUrl(href ?? "");
      if (!url) return <>{children}</>;
      if (url.startsWith("#")) return <a href={url}>{children}</a>;
      return <a href={url} onClick={(event) => onOpenExternal(event, url)}>{children}</a>;
    },
  }), [citations, onCitationClick, onOpenExternal]);

  return <div className="markdown-renderer">
    <Markdown remarkPlugins={[remarkGfm, remarkMath]} rehypePlugins={[rehypeKeepFencedMathAsCode, [rehypeKatex, { throwOnError: false }]]}
      skipHtml urlTransform={safeMarkdownUrl} components={components}>
      {renderedMarkdown}
    </Markdown>
  </div>;
}
