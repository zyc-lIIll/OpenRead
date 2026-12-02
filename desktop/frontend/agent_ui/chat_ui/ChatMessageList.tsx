import { useLayoutEffect, useRef } from "react";
import type { ChatAnnotationMark, ChatCitationTarget, ChatMessage, ChatTextSelection } from "./chatTypes";
import { ChatMessageView, type MarkGroup } from "./ChatMessageView";
import { ChatWelcome } from "./ChatWelcome";
import { AgentActivity } from "./AgentActivity";
import "./chat.css";

function groupMarks(marks: ChatAnnotationMark[]) {
  const byMessage = new Map<string, ChatAnnotationMark[]>();
  for (const mark of marks) byMessage.set(mark.messageId, [...(byMessage.get(mark.messageId) ?? []), mark]);
  const result = new Map<string, MarkGroup[]>();
  for (const [messageId, items] of byMessage) {
    const groups: MarkGroup[] = [];
    for (const item of items.sort((a, b) => a.start - b.start)) {
      const current = groups.at(-1);
      if (current && item.start <= current.end + 24) {
        current.end = Math.max(current.end, item.end);
        current.items.push(item);
        current.key = current.items.map((entry) => entry.id).join("|");
      } else groups.push({ key: item.id, start: item.start, end: item.end, items: [item] });
    }
    result.set(messageId, groups);
  }
  return result;
}

export function ChatMessageList({ messages, activity, streamingMessageId, annotationMarks, onCitationClick, onOpenExternal, onCreateAnnotation, onOpenAnnotation }: {
  messages: ChatMessage[];
  activity?: { status: string; text: string };
  streamingMessageId?: string;
  annotationMarks: ChatAnnotationMark[];
  onCitationClick: (target: ChatCitationTarget) => void;
  onOpenExternal: (url: string) => void;
  onCreateAnnotation: (selection: ChatTextSelection) => void;
  onOpenAnnotation: (id: string) => void;
}) {
  const scroll = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const grouped = groupMarks(annotationMarks);

  useLayoutEffect(() => {
    const element = scroll.current;
    if (!element) return;
    if (followRef.current) element.scrollTop = element.scrollHeight;
    followRef.current = element.scrollHeight - element.clientHeight - element.scrollTop < 72;
  }, [activity, messages]);

  return <div ref={scroll} className="chat-message-scroll" onScroll={(event) => {
    const element = event.currentTarget;
    followRef.current = element.scrollHeight - element.clientHeight - element.scrollTop < 72;
  }}>
    {messages.length === 0 ? <ChatWelcome /> : <div className="chat-message-list">
      {messages.map((message) => <ChatMessageView key={message.id} message={message}
        marks={grouped.get(message.id) ?? []} selectionEnabled={!message.pending && message.id !== streamingMessageId} onCitationClick={onCitationClick}
        onOpenExternal={onOpenExternal} onCreateAnnotation={onCreateAnnotation} onOpenAnnotation={onOpenAnnotation} />)}
    </div>}
    {activity && <AgentActivity status={activity.status} text={activity.text} />}
  </div>;
}
