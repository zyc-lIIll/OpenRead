import { useCallback, useRef, type PointerEvent, type KeyboardEvent } from "react";
import type { Entity } from "@openai/chatkit-react";
import { ChatKitChat, type ChatKitConnection, type ChatKitThreadSummary, type ExplanationHandoff } from "../chat_ui/ChatKitChat";
import type { Theme } from "../../app_ui/settings";
import type { ChatModelOption, ModelSource, ReasoningEffort } from "../../app_ui/models";
import type { PdfSelection } from "../../source/PDF/document";
import "./annotation.css";

export type AnnotationPosition = { left: number; top: number; width: number; height: number };

export function AnnotationWindow({ id, number, source, sourceName, position, bounds, open, connection, models, defaultPreferenceKey,
  modelSource, reasoningEffort, theme, initialDraft, autoSend, onPositionChange, onClose, onHandoff,
  onThreadIdChange, onThreadReset, onThreadsChange, onCitationClick, zIndex, onFocus }: {
  id: string;
  number: number;
  source: PdfSelection;
  sourceName: string;
  position: AnnotationPosition;
  bounds: { width: number; height: number };
  open: boolean;
  connection: ChatKitConnection;
  models: ChatModelOption[];
  defaultPreferenceKey?: string;
  modelSource: ModelSource;
  reasoningEffort: ReasoningEffort;
  theme: Theme;
  initialDraft?: string;
  autoSend?: ExplanationHandoff;
  onPositionChange: (id: string, position: AnnotationPosition) => void;
  onClose: (id: string) => void;
  onHandoff: (id: string, handoff: ExplanationHandoff) => void;
  onThreadIdChange: (id: string, tabKey: string, threadId: string | null) => void;
  onThreadReset: (id: string, tabKey: string) => void;
  onThreadsChange: (id: string, tabKey: string, threadId: string, threads: ChatKitThreadSummary[]) => void;
  onCitationClick: (entity: Entity) => void;
  zIndex: number;
  onFocus: (id: string) => void;
}) {
  const gesture = useRef<{ id: number; side: string; x: number; y: number; rect: AnnotationPosition } | undefined>(undefined);
  const handlePositionChange = useCallback((next: AnnotationPosition) => onPositionChange(id, next), [id, onPositionChange]);
  const handleClose = useCallback(() => onClose(id), [id, onClose]);
  const handleFocus = useCallback(() => onFocus(id), [id, onFocus]);
  const handleHandoff = useCallback((handoff: ExplanationHandoff) => onHandoff(id, handoff), [id, onHandoff]);
  const handleThreadIdChange = useCallback((tabKey: string, threadId: string | null) => onThreadIdChange(id, tabKey, threadId), [id, onThreadIdChange]);
  const handleThreadReset = useCallback((tabKey: string) => onThreadReset(id, tabKey), [id, onThreadReset]);
  const handleThreadsChange = useCallback((tabKey: string, threadId: string, threads: ChatKitThreadSummary[]) => onThreadsChange(id, tabKey, threadId, threads), [id, onThreadsChange]);

  function start(event: PointerEvent<HTMLElement>, side: string) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    gesture.current = { id: event.pointerId, side, x: event.clientX, y: event.clientY, rect: position };
  }

  function move(event: PointerEvent<HTMLElement>) {
    const drag = gesture.current;
    if (!drag || drag.id !== event.pointerId) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    const minWidth = Math.min(320, bounds.width);
    const minHeight = Math.min(280, bounds.height);
    const width = drag.side === "move" ? drag.rect.width
      : Math.min(Math.max(minWidth, drag.rect.width + (drag.side.includes("e") ? dx : drag.side.includes("w") ? -dx : 0)), bounds.width);
    const height = drag.side === "move" ? drag.rect.height
      : Math.min(Math.max(minHeight, drag.rect.height + (drag.side.includes("s") ? dy : drag.side.includes("n") ? -dy : 0)), bounds.height);
    const left = drag.side === "move" ? drag.rect.left + dx : drag.side.includes("w") ? drag.rect.left + drag.rect.width - width : drag.rect.left;
    const top = drag.side === "move" ? drag.rect.top + dy : drag.side.includes("n") ? drag.rect.top + drag.rect.height - height : drag.rect.top;
    handlePositionChange({ left: Math.max(0, Math.min(bounds.width - width, left)), top: Math.max(0, Math.min(bounds.height - height, top)), width, height });
  }

  function finish(event: PointerEvent<HTMLElement>) {
    if (gesture.current?.id === event.pointerId) gesture.current = undefined;
  }

  function resizeByKey(event: KeyboardEvent<HTMLDivElement>, side: string) {
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
    event.preventDefault();
    const dx = event.key === "ArrowRight" ? 16 : event.key === "ArrowLeft" ? -16 : 0;
    const dy = event.key === "ArrowDown" ? 16 : event.key === "ArrowUp" ? -16 : 0;
    const minWidth = Math.min(320, bounds.width);
    const minHeight = Math.min(280, bounds.height);
    const width = Math.min(bounds.width, Math.max(minWidth, position.width + (side.includes("e") ? dx : side.includes("w") ? -dx : 0)));
    const height = Math.min(bounds.height, Math.max(minHeight, position.height + (side.includes("s") ? dy : side.includes("n") ? -dy : 0)));
    handlePositionChange({
      left: Math.max(0, Math.min(bounds.width - width, side.includes("w") ? position.left + position.width - width : position.left)),
      top: Math.max(0, Math.min(bounds.height - height, side.includes("n") ? position.top + position.height - height : position.top)),
      width, height,
    });
  }

  return <section className="annotation-window" hidden={!open} aria-label={`批注 ${number}`}
    style={{ left: position.left, top: position.top, width: position.width, height: position.height, zIndex }}
    onPointerDownCapture={handleFocus}
    onPointerMove={move} onPointerUp={finish} onPointerCancel={finish}>
    <div className="annotation-dragbar" onPointerDown={(event) => start(event, "move")}>
      <span className="annotation-window-index">{number}</span>
      <div className="annotation-window-title"><strong>批注讨论</strong><small>暂用 Explanation 聊天服务</small></div>
      <button type="button" className="quiet annotation-window-close" aria-label="收起批注" title="收起并保留数字标记"
        onPointerDown={(event) => event.stopPropagation()} onClick={handleClose}>×</button>
    </div>
    <div className="annotation-source-card">
      <small>{sourceName} · 第 {source.pageNumber} 页</small>
      <blockquote>{source.text}</blockquote>
    </div>
    <div className="annotation-chat-region">
      {/* shortcut: share Explanation ChatKit until Annotation backend and message selection support exist. */}
      <ChatKitChat connection={connection} models={models} defaultPreferenceKey={defaultPreferenceKey}
        modelSource={modelSource} reasoningEffort={reasoningEffort} theme={theme} tabKey={id}
        initialThread={null} autoSend={autoSend} initialDraft={initialDraft} onCitationClick={onCitationClick}
        onHandoff={handleHandoff} onThreadIdChange={handleThreadIdChange} onThreadReset={handleThreadReset} onThreadsChange={handleThreadsChange} />
    </div>
    {(["n", "s", "e", "w", "nw", "ne", "sw", "se"] as const).map((side) => <div key={side}
      className={`annotation-resize annotation-resize-${side}`} role="separator" tabIndex={0}
      aria-label={`调整批注窗口${side}`} onKeyDown={(event) => resizeByKey(event, side)}
      onPointerDown={(event) => start(event, side)} />)}
  </section>;
}
