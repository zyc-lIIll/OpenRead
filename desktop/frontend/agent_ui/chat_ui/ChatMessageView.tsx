import { useCallback, useEffect, useLayoutEffect, useRef, useState, type MouseEvent } from "react";
import { MarkdownRenderer, type MarkdownCitation } from "../../source/markdown/MarkdownRenderer";
import type { ChatAnnotationMark, ChatCitation, ChatCitationTarget, ChatMessage, ChatTextSelection } from "./chatTypes";
import "./chat.css";

type MarkGroup = { key: string; left: number; top: number; items: ChatAnnotationMark[] };

function rangeAt(root: HTMLElement, start: number, end: number) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let node: Node | null;
  let offset = 0;
  let startNode: Node | undefined;
  let startOffset = 0;
  let endNode: Node | undefined;
  let endOffset = 0;
  while ((node = walker.nextNode())) {
    const length = node.textContent?.length ?? 0;
    const next = offset + length;
    if (!startNode && start >= offset && start <= next) {
      startNode = node;
      startOffset = Math.max(0, start - offset);
    }
    if (startNode && end >= offset && end <= next) {
      endNode = node;
      endOffset = Math.max(0, end - offset);
      break;
    }
    offset = next;
  }
  if (!startNode || !endNode) return undefined;
  const range = document.createRange();
  range.setStart(startNode, startOffset);
  range.setEnd(endNode, endOffset);
  return range;
}

function textRange(root: HTMLElement, start: number, end: number, quote: string) {
  const exact = rangeAt(root, start, end);
  if (exact?.toString() === quote) return exact;
  if (!quote) return undefined;
  const text = root.textContent ?? "";
  let nearest = -1;
  for (let index = text.indexOf(quote); index >= 0; index = text.indexOf(quote, index + 1)) {
    if (nearest < 0 || Math.abs(index - start) < Math.abs(nearest - start)) nearest = index;
  }
  return nearest < 0 ? undefined : rangeAt(root, nearest, nearest + quote.length);
}

function selectedOffsets(root: HTMLElement, range: Range) {
  const before = document.createRange();
  before.selectNodeContents(root);
  before.setEnd(range.startContainer, range.startOffset);
  const start = before.toString().length;
  const quote = range.toString();
  return { start, end: start + quote.length, quote };
}

function anchorExcerpt(text: string, start: number, end: number) {
  const before = Array.from(text.slice(0, start)).slice(-150).join("");
  const quote = text.slice(start, end);
  const after = Array.from(text.slice(end)).slice(0, 150).join("");
  return `${before}${quote}${after}`;
}

function citationLabel(citation: ChatCitation) {
  if (citation.source.type === "url") return "↗";
  const page = citation.source.data?.pageNumber;
  return typeof page === "string" || typeof page === "number" ? `p.${page}` : "引用";
}

export function ChatMessageView({ message, marks, selectionEnabled, onCitationClick, onOpenExternal, onCreateAnnotation, onOpenAnnotation }: {
  message: ChatMessage;
  marks: ChatAnnotationMark[];
  selectionEnabled: boolean;
  onCitationClick: (target: ChatCitationTarget) => void;
  onOpenExternal: (url: string) => void;
  onCreateAnnotation: (selection: ChatTextSelection) => void;
  onOpenAnnotation: (id: string) => void;
}) {
  const body = useRef<HTMLDivElement>(null);
  const [selectionAction, setSelectionAction] = useState<{ selection: ChatTextSelection; left: number; top: number }>();
  const [openGroup, setOpenGroup] = useState<string>();
  const [markGroups, setMarkGroups] = useState<MarkGroup[]>([]);

  const updateSelectionAction = useCallback(() => {
    const root = body.current;
    const selection = window.getSelection();
    if (!selectionEnabled || message.pending || !root || !selection || selection.isCollapsed || !selection.rangeCount) {
      setSelectionAction(undefined);
      return;
    }
    const range = selection.getRangeAt(0);
    if (!root.contains(range.startContainer) || !root.contains(range.endContainer)) {
      setSelectionAction(undefined);
      return;
    }
    const offsets = selectedOffsets(root, range);
    if (!offsets.quote.trim()) { setSelectionAction(undefined); return; }
    const excerpt = anchorExcerpt(root.textContent ?? "", offsets.start, offsets.end);
    const rect = range.getBoundingClientRect();
    const rootRect = root.closest<HTMLElement>(".chat-message")?.getBoundingClientRect() ?? root.getBoundingClientRect();
    setSelectionAction({
      selection: { messageId: message.id, serverMessageId: message.serverId ?? message.id, role: message.role, ...offsets, excerpt,
        bounds: { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom } },
      left: Math.max(4, Math.min(rootRect.width - 170, rect.left - rootRect.left)),
      top: Math.max(0, rect.top - rootRect.top - 34),
    });
  }, [message.id, message.pending, message.role, message.serverId, selectionEnabled]);

  useEffect(() => {
    const keyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") setSelectionAction(undefined);
    };
    document.addEventListener("selectionchange", updateSelectionAction);
    document.addEventListener("keydown", keyDown);
    return () => {
      document.removeEventListener("selectionchange", updateSelectionAction);
      document.removeEventListener("keydown", keyDown);
    };
  }, [updateSelectionAction]);

  useLayoutEffect(() => {
    const root = body.current;
    if (!root || !marks.length) { setMarkGroups([]); return; }
    const measure = () => {
      const article = root.closest<HTMLElement>(".chat-message");
      if (!article) { setMarkGroups([]); return; }
      const articleRect = article.getBoundingClientRect();
      const listRect = article.closest<HTMLElement>(".chat-message-list")?.getBoundingClientRect() ?? articleRect;
      const positions: { mark: ChatAnnotationMark; top: number }[] = [];
      for (const mark of marks) {
        const range = textRange(root, mark.start, mark.end, mark.quote);
        const rect = (range ?? root).getBoundingClientRect();
        if (rect?.width && rect.height) positions.push({
          mark,
          top: Math.max(0, Math.min(articleRect.height - 20, rect.top - articleRect.top + rect.height / 2 - 10)),
        });
      }
      positions.sort((a, b) => a.top - b.top);
      const groups: { items: ChatAnnotationMark[]; sum: number; lastTop: number }[] = [];
      for (const position of positions) {
        const previous = groups.at(-1);
        if (previous && position.top - previous.lastTop < 29) {
          previous.items.push(position.mark);
          previous.sum += position.top;
          previous.lastTop = position.top;
        } else groups.push({ items: [position.mark], sum: position.top, lastTop: position.top });
      }
      setMarkGroups(groups.map((group) => ({
        key: group.items.map((item) => item.id).join("|"),
        items: group.items,
        left: listRect.left - articleRect.left - 26,
        top: Math.max(0, Math.min(articleRect.height - 20, group.sum / group.items.length)),
      })));
    };
    measure();
    const scroll = root.closest<HTMLElement>(".chat-message-scroll");
    scroll?.addEventListener("scroll", measure, { passive: true });
    window.addEventListener("resize", measure);
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    return () => {
      scroll?.removeEventListener("scroll", measure);
      window.removeEventListener("resize", measure);
      observer.disconnect();
    };
  }, [marks, message.parts]);

  useEffect(() => {
    if (openGroup && !markGroups.some((group) => group.key === openGroup)) setOpenGroup(undefined);
  }, [markGroups, openGroup]);

  function onMouseUp(event: MouseEvent<HTMLDivElement>) {
    updateSelectionAction();
    event.stopPropagation();
  }

  return <article className={`chat-message chat-message-${message.role}`} data-chat-message-id={message.id}>
    <div ref={body} className="chat-message-body" onMouseUp={onMouseUp}>
      {message.parts.map((part, partIndex) => {
        const citations: MarkdownCitation[] = part.citations.map((citation, index) => ({
          index: citation.index,
          label: citationLabel(citation),
          key: `${message.id}:${partIndex}:${index}`,
          value: citation,
        }));
        return <MarkdownRenderer key={`${message.id}:${partIndex}`} markdown={part.text}
          citations={citations} onCitationClick={(value) => {
            const citation = value as ChatCitation;
            if (citation.source.type === "url") onOpenExternal(citation.source.url);
            else onCitationClick(citation.source);
          }}
          onOpenExternal={(event, url) => { event.preventDefault(); onOpenExternal(url); }} />;
      })}
    </div>
    {markGroups.map((group) => <span key={group.key} className="chat-annotation-pin-wrap"
      style={{ left: group.left, top: group.top }}>
      <button type="button" className="chat-annotation-pin" aria-label={group.items.length === 1 ? "恢复批注" : `查看 ${group.items.length} 条批注`}
        title={group.items.length === 1 ? "恢复批注" : `${group.items.length} 条批注`} onClick={() => {
          if (group.items.length === 1) onOpenAnnotation(group.items[0].id);
          else setOpenGroup((current) => current === group.key ? undefined : group.key);
        }}>{group.items.length}</button>
      {openGroup === group.key && <div className="chat-annotation-list" role="dialog" aria-label={`${group.items.length} 条批注`}>
        {group.items.map((item) => <button key={item.id} type="button" onClick={() => onOpenAnnotation(item.id)}>
          <strong>{item.title || "批注讨论"}</strong><span>{item.quote}</span>
        </button>)}
      </div>}
    </span>)}
    {selectionEnabled && selectionAction && <button type="button" className="chat-selection-action"
      style={{ left: selectionAction.left, top: selectionAction.top }}
      onPointerDown={(event) => event.preventDefault()}
      onClick={() => { onCreateAnnotation(selectionAction.selection); setSelectionAction(undefined); }}>
      向 OpenRead 提问
    </button>}
  </article>;
}
