import { useCallback, useRef, type PointerEvent, type KeyboardEvent } from "react";
import { ChatSession, type ChatConnection, type ChatThreadSummary, type ChatTextSelection, type ChatCitationTarget, type ChatAnnotationMark, type ExplanationHandoff } from "../chat_ui/ChatSession";
import type { AnnotationLaunchContext } from "../chat_ui/chatTypes";
import type { Theme } from "../../app_ui/settings";
import type { ChatModelOption, ModelSource, ReasoningEffort } from "../../app_ui/models";
import "./annotation.css";

export type AnnotationPosition = { left: number; top: number; width: number; height: number };

export function AnnotationWindow({ id, sessionId, initialThread, number, quote, anchorLabel, position, bounds, open, connection, models, defaultPreferenceKey,
  modelSource, reasoningEffort, onReasoningEffortChange, theme, annotationContext, autoSend, annotationMarks,
  onPositionChange, onClose, onDelete, onHandoff, onCreateAnnotation, onOpenAnnotation,
  onRetryHandoff, onThreadIdChange, onThreadsChange, onGenerationChange, inputLocked, allowOfferResolution, onCitationClick, zIndex, onFocus }: {
  id: string;
  sessionId?: string;
  initialThread?: string | null;
  number: number;
  quote: string;
  anchorLabel: string;
  position: AnnotationPosition;
  bounds: { width: number; height: number };
  open: boolean;
  connection: ChatConnection;
  models: ChatModelOption[];
  defaultPreferenceKey?: string;
  modelSource: ModelSource;
  reasoningEffort: ReasoningEffort;
  onReasoningEffortChange: (effort: ReasoningEffort) => void;
  theme: Theme;
  annotationContext: AnnotationLaunchContext;
  autoSend?: ExplanationHandoff;
  annotationMarks: ChatAnnotationMark[];
  onPositionChange: (id: string, position: AnnotationPosition) => void;
  onClose: (id: string) => void;
  onDelete: (id: string) => void;
  onHandoff: (id: string, handoff: ExplanationHandoff) => void;
  onCreateAnnotation: (selection: ChatTextSelection) => void;
  onOpenAnnotation: (id: string) => void;
  onRetryHandoff: (id: string, handoff: ExplanationHandoff) => void;
  onThreadIdChange: (id: string, tabKey: string, threadId: string | null) => void;
  onThreadsChange: (id: string, tabKey: string, threadId: string, threads: ChatThreadSummary[]) => void;
  onGenerationChange: (sessionId: string, generating: boolean) => void;
  inputLocked: boolean;
  allowOfferResolution: boolean;
  onCitationClick: (target: ChatCitationTarget) => void;
  zIndex: number;
  onFocus: (id: string) => void;
}) {
  const gesture = useRef<{ id: number; side: string; x: number; y: number; rect: AnnotationPosition } | undefined>(undefined);
  const handlePositionChange = useCallback((next: AnnotationPosition) => onPositionChange(id, next), [id, onPositionChange]);
  const handleClose = useCallback(() => onClose(id), [id, onClose]);
  const handleDelete = useCallback(() => onDelete(id), [id, onDelete]);
  const handleFocus = useCallback(() => onFocus(id), [id, onFocus]);
  const handleHandoff = useCallback((handoff: ExplanationHandoff) => onHandoff(id, handoff), [id, onHandoff]);
  const handleRetryHandoff = useCallback((handoff: ExplanationHandoff) => onRetryHandoff(id, handoff), [id, onRetryHandoff]);
  const handleThreadIdChange = useCallback((tabKey: string, threadId: string | null) => onThreadIdChange(id, tabKey, threadId), [id, onThreadIdChange]);
  const handleThreadsChange = useCallback((tabKey: string, threadId: string, threads: ChatThreadSummary[]) => onThreadsChange(id, tabKey, threadId, threads), [id, onThreadsChange]);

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
      <div className="annotation-window-title"><strong>批注讨论</strong><small>Annotation Agent</small></div>
      <div className="annotation-window-actions" onPointerDown={(event) => event.stopPropagation()}>
        <button type="button" className="quiet annotation-window-delete" aria-label="删除批注" title="删除批注"
          onClick={handleDelete} disabled={inputLocked}>
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
            <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
          </svg>
        </button>
        <button type="button" className="quiet annotation-window-close" aria-label="收起批注" title="收起并保留数字标记"
          onClick={handleClose}>×</button>
      </div>
    </div>
    <div className="annotation-source-card">
      <small>{anchorLabel}</small>
      <blockquote>{quote}</blockquote>
    </div>
    <div className="annotation-chat-region">
      <ChatSession connection={connection} models={models} defaultPreferenceKey={defaultPreferenceKey}
        modelSource={modelSource} reasoningEffort={reasoningEffort} onReasoningEffortChange={onReasoningEffortChange}
        theme={theme} tabKey={sessionId ?? id} annotationMarks={annotationMarks}
        initialThread={initialThread ?? null} autoSend={autoSend} annotationContext={annotationContext} onCitationClick={onCitationClick}
        onCreateAnnotation={onCreateAnnotation} onOpenAnnotation={onOpenAnnotation}
        onHandoff={handleHandoff} onRetryHandoff={handleRetryHandoff}
        onThreadIdChange={handleThreadIdChange} onThreadsChange={handleThreadsChange}
        onGenerationChange={onGenerationChange} inputLocked={inputLocked} allowOfferResolution={allowOfferResolution} />
    </div>
    {(["n", "s", "e", "w", "nw", "ne", "sw", "se"] as const).map((side) => <div key={side}
      className={`annotation-resize annotation-resize-${side}`} role="separator" tabIndex={0}
      aria-label={`调整批注窗口${side}`} onKeyDown={(event) => resizeByKey(event, side)}
      onPointerDown={(event) => start(event, side)} />)}
  </section>;
}
