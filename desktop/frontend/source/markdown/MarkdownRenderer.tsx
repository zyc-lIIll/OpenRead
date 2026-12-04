import { useMemo, type KeyboardEvent, type MouseEvent } from "react";
import Markdown, { type Components } from "react-markdown";
import rehypeKatex from "rehype-katex";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import { unified, type PluggableList } from "unified";
import "katex/dist/katex.min.css";

type MarkdownNode = {
  type: string;
  tagName?: string;
  properties?: { className?: unknown; dataSourceStart?: unknown; dataSourceEnd?: unknown; dataSourceAtomic?: unknown };
  position?: { start: { offset?: number }; end: { offset?: number } };
  children?: MarkdownNode[];
};
type SourceRange = { start: number; end: number };
export type MarkdownTextSelection = {
  start: number;
  end: number;
  quote: string;
  excerpt: string;
  bounds: { left: number; top: number; right: number; bottom: number };
};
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
  let shift = 0;
  const transformedRanges = replacements.map((replacement) => {
    const start = replacement.start + shift;
    const end = start + replacement.value.length;
    shift += replacement.value.length - replacement.length;
    return { ...replacement, transformedStart: start, transformedEnd: end };
  });
  const sourceOffset = (offset: number, edge: "start" | "end") => {
    let delta = 0;
    for (const replacement of transformedRanges) {
      if (offset < replacement.transformedStart) return offset - delta;
      if (offset === replacement.transformedStart) return replacement.start;
      if (offset === replacement.transformedEnd) return replacement.start + replacement.length;
      if (offset <= replacement.transformedEnd) {
        return edge === "start" ? replacement.start : replacement.start + replacement.length;
      }
      delta += replacement.value.length - replacement.length;
    }
    return offset - delta;
  };
  let output = "";
  let cursor = 0;
  for (const replacement of replacements) {
    output += markdown.slice(cursor, replacement.start) + replacement.value;
    cursor = replacement.start + replacement.length;
  }
  return { markdown: output + markdown.slice(cursor), sourceOffset };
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

function rehypeSourceRanges(options: {
  sourceOffset: (offset: number, edge: "start" | "end") => number;
}) {
  return (tree: MarkdownNode) => {
    const visit = (node: MarkdownNode, parent?: MarkdownNode) => {
      const start = node.position?.start.offset;
      const end = node.position?.end.offset;
      const classes = node.properties?.className;
      const math = node.type === "element" && node.tagName === "code" && Array.isArray(classes)
        && (classes.includes("math-inline") || classes.includes("math-display"));
      const displayMath = node.type === "element" && node.tagName === "pre"
        && node.children?.some((child) => {
          const childClasses = child.properties?.className;
          return child.type === "element" && child.tagName === "code" && Array.isArray(childClasses)
            && childClasses.includes("math-display");
        });
      if (parent && start !== undefined && end !== undefined && (math || displayMath)) {
        const index = parent.children?.indexOf(node) ?? -1;
        if (index >= 0) parent.children![index] = {
          type: "element",
          tagName: displayMath ? "div" : "span",
          properties: {
            dataSourceStart: options.sourceOffset(start, "start"),
            dataSourceEnd: options.sourceOffset(end, "end"),
            dataSourceAtomic: true,
          },
          children: [node],
        };
        return;
      }
      if (node.type === "text" && parent && start !== undefined && end !== undefined) {
        const range = { start: options.sourceOffset(start, "start"), end: options.sourceOffset(end, "end") };
        const index = parent.children?.indexOf(node) ?? -1;
        if (index >= 0) parent.children![index] = {
          type: "element",
          tagName: "span",
          properties: { dataSourceStart: range.start, dataSourceEnd: range.end },
          children: [node],
        };
        return;
      }
      if (node.type === "element" && start !== undefined && end !== undefined) {
        node.properties = {
          ...node.properties,
          dataSourceStart: options.sourceOffset(start, "start"),
          dataSourceEnd: options.sourceOffset(end, "end"),
        };
      }
      node.children?.forEach((child) => visit(child, node));
    };
    visit(tree);
  };
}

let entityDecoder: HTMLTextAreaElement | undefined;

function decodeMarkdownEntity(raw: string) {
  if (!/^&(?:#\d+|#x[\da-f]+|[a-z][\da-z]*);$/i.test(raw) || typeof document === "undefined") return raw;
  entityDecoder ??= document.createElement("textarea");
  entityDecoder.innerHTML = raw;
  return entityDecoder.value;
}

function entityAt(raw: string, offset: number) {
  if (raw[offset] !== "&") return undefined;
  let end = offset + 1;
  while (end < raw.length && end - offset <= 64 && raw[end] !== ";") end++;
  if (end >= raw.length || raw[end] !== ";") return undefined;
  const encoded = raw.slice(offset, end + 1);
  const decoded = decodeMarkdownEntity(encoded);
  return decoded !== encoded ? { end: end + 1, decoded } : undefined;
}

function codeSourceStart(raw: string, code: string) {
  const matchesAt = (start: number) => {
    let sourceOffset = start;
    let renderedOffset = 0;
    while (renderedOffset < code.length && sourceOffset < raw.length) {
      if (raw[sourceOffset] === "\r" && raw[sourceOffset + 1] === "\n" && code[renderedOffset] === "\n") {
        sourceOffset += 2;
        renderedOffset++;
      } else if (raw[sourceOffset] === code[renderedOffset]) {
        sourceOffset++;
        renderedOffset++;
      } else {
        return false;
      }
    }
    return renderedOffset === code.length;
  };
  const bodyStart = raw.indexOf("\n") + 1;
  if (bodyStart > 0 && matchesAt(bodyStart)) return bodyStart;
  const exactStart = code ? raw.indexOf(code) : -1;
  if (exactStart >= 0 && raw.indexOf(code, exactStart + 1) < 0) return exactStart;
  const firstLine = code.split("\n", 1)[0];
  const lineStart = firstLine ? raw.indexOf(firstLine) : -1;
  return lineStart >= 0 && raw.indexOf(firstLine, lineStart + 1) < 0 && matchesAt(lineStart)
    ? lineStart
    : undefined;
}

function sourceOffsetForCodeText(raw: string, code: string, codeStart: number, renderedOffset: number) {
  let sourceOffset = codeStart;
  let offset = 0;
  while (offset < renderedOffset && offset < code.length && sourceOffset < raw.length) {
    if (raw[sourceOffset] === "\r" && raw[sourceOffset + 1] === "\n" && code[offset] === "\n") {
      sourceOffset += 2;
      offset++;
    } else {
      sourceOffset++;
      offset++;
    }
  }
  return sourceOffset;
}

function renderedOffsetForCodeSource(raw: string, code: string, codeStart: number, sourceOffset: number) {
  let sourceIndex = codeStart;
  let renderedIndex = 0;
  while (sourceIndex < sourceOffset && renderedIndex < code.length) {
    if (raw[sourceIndex] === "\r" && raw[sourceIndex + 1] === "\n" && code[renderedIndex] === "\n") {
      sourceIndex += 2;
      renderedIndex++;
    } else {
      sourceIndex++;
      renderedIndex++;
    }
  }
  return renderedIndex;
}

function skipMarkdownLinePrefix(raw: string, offset: number, renderedCharacter: string) {
  if (!offset || raw[offset - 1] !== "\n") return offset;
  let cursor = offset;
  while (cursor - offset < 3 && raw[cursor] === " ") cursor++;
  if (raw[cursor] === ">") {
    while (raw[cursor] === ">") {
      cursor++;
      if (raw[cursor] === " " || raw[cursor] === "\t") cursor++;
    }
    return cursor;
  }
  return cursor > offset && renderedCharacter && !/\s/.test(renderedCharacter) ? cursor : offset;
}

function fallbackSourceOffset(source: string, start: number, end: number, rendered: string, offset: number, edge: "start" | "end", trimTrailingLf: boolean) {
  const raw = source.slice(start, end);
  if (raw === rendered) return start + offset;
  const exactStart = rendered ? raw.indexOf(rendered) : -1;
  if (exactStart >= 0 && raw.indexOf(rendered, exactStart + 1) < 0) return start + exactStart + offset;
  const trimmedCode = trimTrailingLf && rendered.endsWith("\n") ? rendered.slice(0, -1) : "";
  const codeStart = trimmedCode ? raw.indexOf(trimmedCode) : -1;
  if (codeStart >= 0 && raw.indexOf(trimmedCode, codeStart + 1) < 0) {
    return start + codeStart + Math.min(offset, trimmedCode.length);
  }
  let prefix = 0;
  while (prefix < Math.min(raw.length, rendered.length) && raw[prefix] === rendered[prefix]) prefix++;
  let suffix = 0;
  while (suffix < Math.min(raw.length - prefix, rendered.length - prefix)
    && raw[raw.length - suffix - 1] === rendered[rendered.length - suffix - 1]) suffix++;
  if (offset <= prefix) return start + offset;
  if (offset >= rendered.length - suffix) return end - (rendered.length - offset);
  return edge === "start" ? start + prefix : end - suffix;
}

function mappedSourceOffset(source: string, start: number, end: number, rendered: string, offset: number, edge: "start" | "end", trimTrailingLf: boolean) {
  const raw = source.slice(start, end);
  if (raw === rendered) return start + offset;
  if (trimTrailingLf && rendered.endsWith("\n")) {
    const code = rendered.slice(0, -1);
    const codeStart = codeSourceStart(raw, code);
    if (codeStart !== undefined) return start + sourceOffsetForCodeText(raw, code, codeStart, offset);
  }
  let sourceOffset = 0;
  let renderedOffset = 0;
  while (renderedOffset < offset && sourceOffset < raw.length) {
    const entity = entityAt(raw, sourceOffset);
    if (entity && rendered.startsWith(entity.decoded, renderedOffset)) {
      if (offset < renderedOffset + entity.decoded.length) return edge === "start" ? start + sourceOffset : start + entity.end;
      sourceOffset = entity.end;
      renderedOffset += entity.decoded.length;
    } else if (raw[sourceOffset] === "\\" && rendered[renderedOffset] === raw[sourceOffset + 1]) {
      sourceOffset++;
    } else if (raw[sourceOffset] === "\r" && raw[sourceOffset + 1] === "\n" && rendered[renderedOffset] === "\n") {
      sourceOffset += 2;
      renderedOffset++;
    } else if (raw[sourceOffset] === rendered[renderedOffset]
      || (/\s/.test(raw[sourceOffset]) && /\s/.test(rendered[renderedOffset]))) {
      sourceOffset++;
      renderedOffset++;
    } else {
      const afterPrefix = skipMarkdownLinePrefix(raw, sourceOffset, rendered[renderedOffset]);
      if (afterPrefix === sourceOffset) return fallbackSourceOffset(source, start, end, rendered, offset, edge, trimTrailingLf);
      sourceOffset = afterPrefix;
    }
  }
  if (renderedOffset >= offset) {
    if (edge === "start" && offset < rendered.length && sourceOffset < raw.length
      && raw[sourceOffset] !== rendered[renderedOffset]) {
      const afterPrefix = skipMarkdownLinePrefix(raw, sourceOffset, rendered[renderedOffset]);
      if (afterPrefix !== sourceOffset) return start + afterPrefix;
    }
    return start + sourceOffset;
  }
  return fallbackSourceOffset(source, start, end, rendered, offset, edge, trimTrailingLf);
}

export function renderedOffsetForSource(source: string, start: number, end: number, rendered: string, sourceOffset: number, trimTrailingLf = false) {
  const raw = source.slice(start, end);
  if (raw === rendered) return Math.min(rendered.length, sourceOffset - start);
  if (trimTrailingLf && rendered.endsWith("\n")) {
    const code = rendered.slice(0, -1);
    const codeStart = codeSourceStart(raw, code);
    if (codeStart !== undefined) return renderedOffsetForCodeSource(raw, code, codeStart, sourceOffset - start);
  }
  const exactStart = rendered ? raw.indexOf(rendered) : -1;
  if (exactStart >= 0 && raw.indexOf(rendered, exactStart + 1) < 0) {
    return Math.max(0, Math.min(rendered.length, sourceOffset - start - exactStart));
  }
  const trimmedCode = trimTrailingLf && rendered.endsWith("\n") ? rendered.slice(0, -1) : "";
  const codeStart = trimmedCode ? raw.indexOf(trimmedCode) : -1;
  if (codeStart >= 0 && raw.indexOf(trimmedCode, codeStart + 1) < 0) {
    return Math.max(0, Math.min(trimmedCode.length, sourceOffset - start - codeStart));
  }
  let sourceIndex = 0;
  let renderedIndex = 0;
  while (sourceIndex < raw.length && renderedIndex < rendered.length) {
    if (sourceOffset <= start + sourceIndex) return renderedIndex;
    const entity = entityAt(raw, sourceIndex);
    if (entity && rendered.startsWith(entity.decoded, renderedIndex)) {
      if (sourceOffset < start + entity.end) return renderedIndex;
      sourceIndex = entity.end;
      renderedIndex += entity.decoded.length;
    } else if (raw[sourceIndex] === "\\" && rendered[renderedIndex] === raw[sourceIndex + 1]) {
      sourceIndex++;
    } else if (raw[sourceIndex] === "\r" && raw[sourceIndex + 1] === "\n" && rendered[renderedIndex] === "\n") {
      sourceIndex += 2;
      renderedIndex++;
    } else if (raw[sourceIndex] === rendered[renderedIndex]
      || (/\s/.test(raw[sourceIndex]) && /\s/.test(rendered[renderedIndex]))) {
      sourceIndex++;
      renderedIndex++;
    } else {
      const afterPrefix = skipMarkdownLinePrefix(raw, sourceIndex, rendered[renderedIndex]);
      if (afterPrefix === sourceIndex) break;
      sourceIndex = afterPrefix;
    }
  }
  if (sourceOffset <= start + sourceIndex) return renderedIndex;
  let prefix = 0;
  while (prefix < Math.min(raw.length, rendered.length) && raw[prefix] === rendered[prefix]) prefix++;
  let suffix = 0;
  while (suffix < Math.min(raw.length - prefix, rendered.length - prefix)
    && raw[raw.length - suffix - 1] === rendered[rendered.length - suffix - 1]) suffix++;
  if (sourceOffset <= start + prefix) return sourceOffset - start;
  if (sourceOffset >= end - suffix) return rendered.length - (end - sourceOffset);
  return prefix;
}

function textBoundary(node: Node, offset: number, edge: "start" | "end"): { node: Text; offset: number } | undefined {
  if (node instanceof Text) return { node, offset };
  const child = node.childNodes[edge === "start" ? offset : offset - 1];
  if (!child) return undefined;
  if (child instanceof Text) return { node: child, offset: edge === "start" ? 0 : child.length };
  return textBoundary(child, edge === "start" ? 0 : child.childNodes.length, edge);
}

function sourceBoundary(root: HTMLElement, source: string, node: Node, offset: number, edge: "start" | "end") {
  const boundary = textBoundary(node, offset, edge);
  const wrapper = boundary?.node.parentElement?.closest<HTMLElement>("[data-source-start][data-source-end]");
  if (!boundary || !wrapper || !root.contains(wrapper)) return undefined;
  const start = Number(wrapper.dataset.sourceStart);
  const end = Number(wrapper.dataset.sourceEnd);
  if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 || end > source.length || start > end) return undefined;
  if (wrapper.dataset.sourceAtomic === "true") return edge === "start" ? start : end;
  return mappedSourceOffset(source, start, end, boundary.node.data, boundary.offset, edge, !!boundary.node.parentElement?.closest("pre"));
}

function utf8Offset(source: string, offset: number) {
  return new TextEncoder().encode(source.slice(0, offset)).length;
}

export function MarkdownRenderer({ markdown, onOpenExternal, citations = [], onCitationClick, onTextSelection }: {
  markdown: string;
  onOpenExternal: (event: MouseEvent<HTMLAnchorElement>, url: string) => void;
  citations?: MarkdownCitation[];
  onCitationClick?: (citation: MarkdownCitation["value"]) => void;
  onTextSelection?: (selection?: MarkdownTextSelection) => void;
}) {
  const bomOffset = markdown.startsWith("\uFEFF") ? 1 : 0;
  const parserMarkdown = bomOffset ? markdown.slice(bomOffset) : markdown;
  const prepared = useMemo(() => {
    const sourceCitations = bomOffset
      ? citations.map((citation) => ({ ...citation, index: Math.max(0, citation.index - 1) }))
      : citations;
    const result = prepareMathDelimiters(addCitationLinks(parserMarkdown, sourceCitations));
    return { ...result, sourceOffset: (offset: number, edge: "start" | "end") => result.sourceOffset(offset, edge) + bomOffset };
  }, [bomOffset, citations, parserMarkdown]);
  const rehypePlugins: PluggableList = [rehypeKeepFencedMathAsCode];
  if (onTextSelection && !citations.length) {
    rehypePlugins.push([rehypeSourceRanges, { sourceOffset: prepared.sourceOffset }]);
  }
  rehypePlugins.push([rehypeKatex, { throwOnError: false }]);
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
  function updateSelection(event: MouseEvent<HTMLDivElement> | KeyboardEvent<HTMLDivElement>) {
    if (!onTextSelection || citations.length) return;
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || !selection.toString().trim()) {
      onTextSelection(undefined);
      return;
    }
    const range = selection.getRangeAt(0);
    const root = event.currentTarget;
    const start = sourceBoundary(root, markdown, range.startContainer, range.startOffset, "start");
    const end = sourceBoundary(root, markdown, range.endContainer, range.endOffset, "end");
    if (start === undefined || end === undefined || start >= end) {
      onTextSelection(undefined);
      return;
    }
    const safeStart = start > 0 && /[\uDC00-\uDFFF]/.test(markdown[start]) && /[\uD800-\uDBFF]/.test(markdown[start - 1])
      ? start - 1 : start;
    const safeEnd = end < markdown.length && /[\uDC00-\uDFFF]/.test(markdown[end]) && /[\uD800-\uDBFF]/.test(markdown[end - 1])
      ? end + 1 : end;
    const rect = range.getBoundingClientRect();
    let contextStart = Math.max(0, safeStart - 150);
    let contextEnd = Math.min(markdown.length, safeEnd + 150);
    if (contextStart > 0 && /[\uDC00-\uDFFF]/.test(markdown[contextStart]) && /[\uD800-\uDBFF]/.test(markdown[contextStart - 1])) contextStart--;
    if (contextEnd < markdown.length && /[\uDC00-\uDFFF]/.test(markdown[contextEnd]) && /[\uD800-\uDBFF]/.test(markdown[contextEnd - 1])) contextEnd++;
    onTextSelection({
      start: utf8Offset(markdown, safeStart),
      end: utf8Offset(markdown, safeEnd),
      quote: selection.toString(),
      excerpt: markdown.slice(contextStart, contextEnd),
      bounds: { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom },
    });
  }

  return <div className="markdown-renderer" onMouseUp={onTextSelection ? updateSelection : undefined}
    onKeyUp={onTextSelection ? updateSelection : undefined}>
    <Markdown remarkPlugins={[remarkGfm, remarkMath]} rehypePlugins={rehypePlugins}
      skipHtml urlTransform={safeMarkdownUrl} components={components}>
      {prepared.markdown}
    </Markdown>
  </div>;
}
