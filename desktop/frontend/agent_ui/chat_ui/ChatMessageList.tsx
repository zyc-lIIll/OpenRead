import { useLayoutEffect, useRef } from "react";
import type { ChatAnnotationMark, ChatCitationTarget, ChatMessage, ChatTextSelection } from "./chatTypes";
import { ChatMessageView } from "./ChatMessageView";
import { ChatWelcome } from "./ChatWelcome";
import { AgentActivity } from "./AgentActivity";
import "./chat.css";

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
        marks={annotationMarks.filter((mark) => mark.messageId === message.id)}
        selectionEnabled={!message.pending && message.id !== streamingMessageId} onCitationClick={onCitationClick}
        onOpenExternal={onOpenExternal} onCreateAnnotation={onCreateAnnotation} onOpenAnnotation={onOpenAnnotation} />)}
    </div>}
    {activity && <AgentActivity status={activity.status} text={activity.text} />}
  </div>;
}
