import { useCallback, useEffect, useRef, useState } from "react";
import { call, errorMessage } from "../../app_ui/commands";
import { safeExternalUrl } from "../../source/markdown/MarkdownRenderer";
import { ChatComposer } from "./ChatComposer";
import { ChatMessageList } from "./ChatMessageList";
import { chatRequest, handoffAction, readChatEvents, threadSummary, userInput, type ChatEvent } from "./chatTransport";
import type { ChatCitation, ChatMessage, ChatPart, ChatSessionProps, ExplanationHandoff } from "./chatTypes";
import "./chat.css";

type Activity = { replyId: string; segmentId: number; status: string; text: string };
type AssistantStatus = { replyId: string; text: string };
type Offer = { replyId: string; offerId: string; text: string; model: string };

function object(value: unknown): Record<string, unknown> | undefined {
  return value && typeof value === "object" ? value as Record<string, unknown> : undefined;
}

function citations(value: unknown): ChatCitation[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item): ChatCitation[] => {
    const annotation = object(item);
    const source = object(annotation?.source);
    const index = annotation?.index;
    if (!source || !Number.isInteger(index) || (index as number) < 0) return [];
    if (source.type === "entity" && typeof source.id === "string") {
      return [{ index: index as number, source: {
        type: "entity" as const,
        id: source.id,
        ...(typeof source.title === "string" ? { title: source.title } : {}),
        ...(typeof source.description === "string" ? { description: source.description } : {}),
        ...(object(source.data) ? { data: object(source.data) } : {}),
      } }];
    }
    if (source.type === "url" && typeof source.url === "string") {
      return [{ index: index as number, source: { type: "url" as const, url: source.url,
        ...(typeof source.title === "string" ? { title: source.title } : {}) } }];
    }
    return [];
  });
}

function messageFromItem(value: unknown): ChatMessage | undefined {
  const item = object(value);
  if (!item) return undefined;
  const id = item?.id;
  const type = item?.type;
  if (typeof id !== "string" || (type !== "user_message" && type !== "assistant_message")) return undefined;
  const role = type === "user_message" ? "user" : "assistant";
  const rawContent = Array.isArray(item.content) ? item.content : [];
  const parts: ChatPart[] = rawContent.flatMap((value) => {
    const part = object(value);
    if (!part || typeof part.text !== "string") return [];
    return [{ text: part.text, citations: citations(part.annotations) }];
  });
  return { id, role, parts, ...(typeof item.created_at === "string" ? { createdAt: item.created_at } : {}) };
}

function activityLabel(kind: string, name: string) {
  if (kind === "search") return "正在联网搜索…";
  if (kind === "tool_start") {
    if (name === "read_source") return "正在读取文件…";
    if (name === "web_search") return "正在联网搜索…";
    return `正在调用工具 ${name || "资料工具"}…`;
  }
  if (kind === "tool_done") {
    if (name === "read_source") return "已读取文件";
    if (name === "web_search") return "已完成联网搜索";
    return `工具 ${name || "资料工具"} 已完成`;
  }
  return "正在处理…";
}

export function ChatSession({ connection, models, defaultPreferenceKey, modelSource, reasoningEffort,
  onReasoningEffortChange, theme, tabKey, initialThread, autoSend, annotationContext, annotationMarks = [],
  onCitationClick, onCreateAnnotation, onOpenAnnotation, onHandoff, onRetryHandoff,
  onThreadIdChange, onThreadsChange, onGenerationChange, inputLocked = false, allowOfferResolution = false }: ChatSessionProps) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [loadingThread, setLoadingThread] = useState(!!initialThread);
  const [activity, setActivity] = useState<Activity>();
  const [assistantStatus, setAssistantStatus] = useState<AssistantStatus>();
  const [streamingMessageId, setStreamingMessageId] = useState<string>();
  const [offer, setOffer] = useState<Offer>();
  const [resolvingOffer, setResolvingOffer] = useState(false);
  const [generating, setGenerating] = useState(false);
  const [error, setError] = useState("");
  const controller = useRef<AbortController | undefined>(undefined);
  const offerController = useRef<AbortController | undefined>(undefined);
  const offerActionGeneration = useRef(0);
  const seenOfferIds = useRef(new Set<string>());
  const consumedOfferIds = useRef(new Set<string>());
  const threadRef = useRef<string | null>(initialThread);
  const autoSendStarted = useRef(false);
  const resolvingOfferRef = useRef(false);
  const [failedHandoff, setFailedHandoff] = useState<ExplanationHandoff>();
  const [autoSendPending, setAutoSendPending] = useState(!!autoSend);

  useEffect(() => {
    onGenerationChange(tabKey, generating || resolvingOffer || autoSendPending);
    return () => onGenerationChange(tabKey, false);
  }, [autoSendPending, generating, onGenerationChange, resolvingOffer, tabKey]);

  const setThreadId = useCallback((id: string | null) => {
    threadRef.current = id;
    onThreadIdChange(tabKey, id);
  }, [onThreadIdChange, tabKey]);

  const refreshThreads = useCallback(async (id: string) => {
    try {
      const response = await chatRequest(connection, { type: "threads.list", params: {} });
      onThreadsChange(tabKey, id, threadSummary(await response.json()));
    } catch {
      // The active conversation remains usable if its tab title cannot be refreshed.
    }
  }, [connection, onThreadsChange, tabKey]);

  const upsertMessage = useCallback((incoming: ChatMessage) => {
    setMessages((current) => {
      const existing = current.findIndex((item) => item.id === incoming.id || item.serverId === incoming.id);
      if (existing >= 0) return current.map((item, index) => index === existing
        ? { ...incoming, id: item.id, serverId: incoming.id }
        : item);
      if (incoming.role === "user") {
        let pending = -1;
        for (let index = current.length - 1; index >= 0; index--) {
          if (current[index].pending && current[index].role === "user") { pending = index; break; }
        }
        if (pending >= 0) return current.map((item, index) => index === pending
          ? { ...incoming, id: item.id, serverId: incoming.id }
          : item);
      }
      return [...current, { ...incoming, serverId: incoming.id }];
    });
  }, []);

  const updateEvent = useCallback((event: ChatEvent) => {
    const type = event.type;
    if (type === "thread.created") {
      const thread = object(event.thread);
      if (typeof thread?.id === "string") {
        setThreadId(thread.id);
        const items = object(thread.items);
        if (Array.isArray(items?.data)) {
          for (const raw of items.data) {
            const item = messageFromItem(raw);
            if (item) upsertMessage(item);
          }
        }
        void refreshThreads(thread.id);
      }
      return;
    }
    if (type === "thread.item.done" || type === "thread.item.added") {
      const item = messageFromItem(event.item);
      if (item) {
        upsertMessage(item);
        if (type === "thread.item.done" && item.role === "assistant") {
          setStreamingMessageId((current) => current === item.id ? undefined : current);
        }
      }
      return;
    }
    if (type === "thread.item.updated") {
      const itemId = typeof event.item_id === "string" ? event.item_id : "";
      const update = object(event.update);
      if (!itemId || !update) return;
      const contentIndex = Number.isInteger(update.content_index) ? update.content_index as number : 0;
      if (update.type === "assistant_message.content_part.text_delta") setStreamingMessageId(itemId);
      setMessages((current) => {
        const index = current.findIndex((item) => item.id === itemId || item.serverId === itemId);
        const message = index >= 0 ? current[index] : { id: itemId, serverId: itemId, role: "assistant" as const, parts: [] };
        const parts = [...message.parts];
        while (parts.length <= contentIndex) parts.push({ text: "", citations: [] });
        const part = parts[contentIndex];
        if (update.type === "assistant_message.content_part.text_delta" && typeof update.delta === "string") {
          parts[contentIndex] = { ...part, text: part.text + update.delta };
        } else if (update.type === "assistant_message.content_part.done") {
          const finalPart = object(update.content);
          if (typeof finalPart?.text === "string") parts[contentIndex] = {
            text: finalPart.text,
            citations: citations(finalPart.annotations),
          };
        }
        const next = { ...message, parts };
        return index >= 0 ? current.map((item, itemIndex) => itemIndex === index ? next : item) : [...current, next];
      });
      return;
    }
    if (type === "client_effect") {
      const name = event.name;
      const data = object(event.data) ?? {};
      if (name === "openread.agent.status") {
        const replyId = typeof data.reply_id === "string" ? data.reply_id : "";
        if (data.status === "clear") setAssistantStatus((current) => current?.replyId === replyId ? undefined : current);
        else if (data.status === "thinking") setAssistantStatus({ replyId, text: "正在思考…" });
        else if (data.status === "reconnecting") setAssistantStatus({ replyId, text: `正在重新连接… 第 ${typeof data.attempt === "number" ? data.attempt : 1} 次` });
        return;
      }
      if (name === "openread.agent.activity") {
        const replyId = typeof data.reply_id === "string" ? data.reply_id : "";
        const segmentId = typeof data.segment_id === "number" ? data.segment_id : 0;
        const kind = typeof data.kind === "string" ? data.kind : "";
        const text = typeof data.text === "string" ? data.text : "";
        if (kind === "clear") {
          setActivity((current) => current?.replyId === replyId && current.segmentId === segmentId ? undefined : current);
        } else if (kind === "text") {
          setActivity((current) => ({ replyId, segmentId, status: current?.replyId === replyId ? current.status : "正在整理资料…",
            text: `${current?.replyId === replyId ? current.text : ""}${text}`.slice(-2400) }));
        } else {
          setActivity({ replyId, segmentId, status: activityLabel(kind, text), text: "" });
        }
        setAssistantStatus(undefined);
        return;
      }
      if (name === "openread.explanation.offer") {
        if (typeof data.reply_id === "string" && typeof data.offer_id === "string" && typeof data.text === "string" && typeof data.model === "string") {
          if (seenOfferIds.current.has(data.offer_id)) return;
          seenOfferIds.current.add(data.offer_id);
          offerActionGeneration.current++;
          setOffer({ replyId: data.reply_id, offerId: data.offer_id, text: data.text, model: data.model });
          setFailedHandoff(undefined);
        }
        return;
      }
      if (name === "openread.explanation.draft") {
        if (typeof data.text === "string" && typeof data.model === "string") {
          if (typeof data.offer_id === "string") {
            if (consumedOfferIds.current.has(data.offer_id)) return;
            consumedOfferIds.current.add(data.offer_id);
          }
          setOffer(undefined);
          setActivity(undefined);
          setAssistantStatus(undefined);
          onHandoff({ text: data.text, model: data.model });
        }
        return;
      }
      if (name === "openread.explanation.dismissed") setOffer(undefined);
      return;
    }
    if (type === "error") {
      const message = object(event)?.message;
      setError(typeof message === "string" ? message : "模型响应失败，请重试。");
      setActivity(undefined);
      setAssistantStatus(undefined);
    }
  }, [onHandoff, refreshThreads, setThreadId, upsertMessage]);

  const sendMessage = useCallback(async (text: string, model: string, newThread = false): Promise<void> => {
    if (!text.trim() || !model || controller.current) return;
    const pendingId = `pending:${crypto.randomUUID()}`;
    setMessages((current) => [...current, { id: pendingId, role: "user", parts: [{ text, citations: [] }], pending: true }]);
    setError("");
    setActivity(undefined);
    setAssistantStatus(undefined);
    setOffer(undefined);
    setFailedHandoff(undefined);
    const abortController = new AbortController();
    controller.current = abortController;
    setGenerating(true);
    try {
      const currentThread = newThread ? null : threadRef.current;
      const request = currentThread
        ? { type: "threads.add_user_message", params: { thread_id: currentThread, input: userInput(text, model) } }
        : { type: "threads.create", params: {
          client_session_id: tabKey,
          input: userInput(text, model),
          ...(annotationContext ? { agent: { type: "annotation", context: annotationContext } } : {}),
        } };
      const response = await chatRequest(connection, request, { signal: abortController.signal, modelSource, reasoningEffort });
      let streamFailed = false;
      for await (const event of readChatEvents(response, abortController.signal)) {
        if (event.type === "error") streamFailed = true;
        updateEvent(event);
      }
      if (streamFailed) {
        setMessages((current) => current.filter((item) => item.id !== pendingId || !item.pending));
        if (newThread && autoSend?.text === text) setFailedHandoff({ text, model });
        return;
      }
    } catch (cause) {
      setMessages((current) => current.filter((item) => item.id !== pendingId || !item.pending));
      if (!abortController.signal.aborted) setError(errorMessage(cause));
      if (newThread && autoSend?.text === text) setFailedHandoff({ text, model });
    } finally {
      if (controller.current === abortController) controller.current = undefined;
      setGenerating(false);
      setStreamingMessageId(undefined);
      setActivity(undefined);
      setAssistantStatus(undefined);
    }
  }, [annotationContext, autoSend, connection, modelSource, reasoningEffort, tabKey, updateEvent]);

  const openExternal = useCallback((url: string) => {
    const safe = safeExternalUrl(url);
    if (!safe) return;
    void call("open_external_url", { url: safe }).catch((cause) => setError(errorMessage(cause)));
  }, []);

  useEffect(() => {
    if (!initialThread) { setLoadingThread(false); return; }
    let active = true;
    setLoadingThread(true);
    void chatRequest(connection, { type: "threads.get_by_id", params: { thread_id: initialThread } })
      .then((response) => response.json())
      .then((value: unknown) => {
        if (!active) return;
        const thread = object(value);
        const items = object(thread?.items);
        if (Array.isArray(items?.data)) setMessages(items.data.flatMap((item) => {
          const message = messageFromItem(item);
          return message ? [message] : [];
        }));
        if (typeof thread?.id === "string") setThreadId(thread.id);
      })
      .catch((cause) => { if (active) setError(errorMessage(cause)); })
      .finally(() => { if (active) setLoadingThread(false); });
    return () => { active = false; };
  }, [connection, initialThread, setThreadId]);

  useEffect(() => {
    if (!autoSend || autoSendStarted.current) return;
    autoSendStarted.current = true;
    void sendMessage(autoSend.text, autoSend.model, true).finally(() => setAutoSendPending(false));
  }, [autoSend, sendMessage]);

  useEffect(() => () => {
    offerActionGeneration.current++;
    controller.current?.abort();
    offerController.current?.abort();
  }, []);

  async function resolveOffer(accepted: boolean) {
    if (!offer || !threadRef.current || resolvingOfferRef.current) return;
    const actionGeneration = offerActionGeneration.current;
    const actionController = new AbortController();
    offerController.current = actionController;
    resolvingOfferRef.current = true;
    setResolvingOffer(true);
    setError("");
    let receivedDraft = false;
    try {
      const response = await chatRequest(connection, handoffAction(threadRef.current, offer.offerId, accepted), { signal: actionController.signal });
      for await (const event of readChatEvents(response, actionController.signal)) {
        if (actionController.signal.aborted || offerActionGeneration.current !== actionGeneration) break;
        if (event.type === "client_effect" && event.name === "openread.explanation.draft") receivedDraft = true;
        updateEvent(event);
      }
      if (accepted && !receivedDraft) {
        if (offerActionGeneration.current === actionGeneration) {
          setOffer(offer);
          setError("新对话未能完成，请重试。");
        }
      } else if (!accepted) setOffer(undefined);
    } catch (cause) {
      if (!actionController.signal.aborted && offerActionGeneration.current === actionGeneration) {
        setOffer(offer);
        setError(errorMessage(cause));
      }
    } finally {
      if (offerController.current === actionController) offerController.current = undefined;
      resolvingOfferRef.current = false;
      setResolvingOffer(false);
    }
  }

  function retryHandoff() {
    if (!failedHandoff || controller.current) return;
    onRetryHandoff(failedHandoff);
    setFailedHandoff(undefined);
  }

  const displayStatus = assistantStatus ? { status: assistantStatus.text, text: "" }
    : activity ? { status: activity.status, text: activity.text } : undefined;
  const composerDisabled = models.length === 0 || resolvingOffer || loadingThread || inputLocked;

  return <section className="chat-session" data-chat-theme={theme} data-chat-session={tabKey} aria-label="OpenRead 对话">
    <ChatMessageList messages={messages} activity={displayStatus} streamingMessageId={streamingMessageId} annotationMarks={annotationMarks}
      onCitationClick={onCitationClick} onOpenExternal={openExternal}
      onCreateAnnotation={onCreateAnnotation} onOpenAnnotation={onOpenAnnotation} />
    {offer && <div className="chat-offer" role="group" aria-label="新建 Explanation 对话">
      {error && <span className="chat-offer-error" role="alert">{error}</span>}
      <span>要把这条问题放到新的 Explanation 对话吗？</span>
      <button type="button" disabled={resolvingOffer || (inputLocked && !allowOfferResolution)} onClick={() => void resolveOffer(true)}>{resolvingOffer ? "正在处理…" : "新开对话"}</button>
      <button type="button" disabled={resolvingOffer || (inputLocked && !allowOfferResolution)} onClick={() => void resolveOffer(false)}>暂不</button>
    </div>}
    {!offer && (error || failedHandoff) && <div className="chat-error" role="alert">{error || "新建对话未能自动完成，原问题已保留。"}
      {failedHandoff && <button type="button" disabled={inputLocked} onClick={() => void retryHandoff()}>重试新建并发送</button>}
    </div>}
    <ChatComposer models={models} defaultPreferenceKey={defaultPreferenceKey} modelSource={modelSource}
      reasoningEffort={reasoningEffort} onReasoningEffortChange={onReasoningEffortChange}
      disabled={composerDisabled} generating={generating}
      onSend={(text, model) => sendMessage(text, model)} onStop={() => {
        offerActionGeneration.current++;
        setOffer(undefined);
        offerController.current?.abort();
        controller.current?.abort();
      }} />
  </section>;
}

export type { ChatAnnotationMark, ChatCitationTarget, ChatConnection, ChatTextSelection, ChatThreadSummary, ExplanationHandoff } from "./chatTypes";
