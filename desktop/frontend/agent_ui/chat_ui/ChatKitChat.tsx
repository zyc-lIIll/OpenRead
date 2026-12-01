import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChatKit, useChatKit, type Entity, type UseChatKitOptions } from "@openai/chatkit-react";
import type { Theme } from "../../app_ui/settings";
import type { ChatModelOption, ModelSource, ReasoningEffort } from "../../app_ui/models";
import "./chatkit.css";

export type ChatKitConnection = { url: string; token: string };
export type ExplanationHandoff = { text: string; model: string };
export type ChatKitThreadSummary = { id: string; title: string | null };
const chatKitDomainKey = import.meta.env.VITE_CHATKIT_DOMAIN_KEY?.trim() || "local-dev";

type ChatKitActions = {
  setThreadId(threadId: string | null): Promise<void>;
  setComposerValue(value: { text?: string; selectedModelId?: string }): Promise<void>;
  sendUserMessage(value: { text: string; model: string; newThread: boolean }): Promise<void>;
  sendCustomAction(action: { type: string; payload?: Record<string, unknown> }): Promise<void>;
};

let chatKitScript: Promise<void> | undefined;

function loadChatKitScript() {
  if (customElements.get("openai-chatkit")) return Promise.resolve();
  if (chatKitScript) return chatKitScript;
  chatKitScript = new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = "https://cdn.platform.openai.com/deployments/chatkit/chatkit.js";
    script.async = true;
    script.onload = () => customElements.whenDefined("openai-chatkit").then(() => resolve(), reject);
    script.onerror = () => {
      script.remove();
      chatKitScript = undefined;
      reject(new Error("ChatKit 脚本加载失败。"));
    };
    document.head.append(script);
  });
  return chatKitScript;
}

export function ChatKitChat({ connection, models, defaultPreferenceKey, modelSource, reasoningEffort, theme, tabKey, initialThread,
  autoSend, initialDraft, onCitationClick, onHandoff, onThreadIdChange, onThreadReset, onThreadsChange }: {
  connection: ChatKitConnection;
  models: ChatModelOption[];
  defaultPreferenceKey?: string;
  modelSource: ModelSource;
  reasoningEffort: ReasoningEffort;
  theme: Theme;
  tabKey: string;
  initialThread: string | null;
  autoSend?: ExplanationHandoff;
  initialDraft?: string;
  onCitationClick: (entity: Entity) => void;
  onHandoff: (handoff: ExplanationHandoff) => void;
  onThreadIdChange: (tabKey: string, threadId: string | null) => void;
  onThreadReset: (tabKey: string) => void;
  onThreadsChange: (tabKey: string, threadId: string, threads: ChatKitThreadSummary[]) => void;
}) {
  const [attempt, setAttempt] = useState(0);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");

  useEffect(() => {
    let active = true;
    setStatus("loading");
    void loadChatKitScript().then(
      () => { if (active) setStatus("ready"); },
      () => { if (active) setStatus("error"); },
    );
    return () => { active = false; };
  }, [attempt]);

  if (status === "loading") return <div className="chatkit-state" role="status">正在加载聊天…</div>;
  if (status === "error") return <div className="chatkit-state" role="alert">
    <p>聊天界面暂时无法加载，请检查网络后重试。</p>
    <button onClick={() => setAttempt((current) => current + 1)}>重试</button>
  </div>;
  return <ChatKitSession connection={connection} models={models} defaultPreferenceKey={defaultPreferenceKey}
    modelSource={modelSource} reasoningEffort={reasoningEffort} theme={theme} initialThread={initialThread}
    tabKey={tabKey}
    autoSend={autoSend} initialDraft={initialDraft} onCitationClick={onCitationClick}
    onHandoff={onHandoff} onThreadIdChange={onThreadIdChange} onThreadReset={onThreadReset} onThreadsChange={onThreadsChange} />;
}

function ChatKitSession({ connection, models, defaultPreferenceKey, modelSource, reasoningEffort, theme, tabKey, initialThread,
  autoSend, initialDraft, onCitationClick, onHandoff, onThreadIdChange, onThreadReset, onThreadsChange }: {
  connection: ChatKitConnection;
  models: ChatModelOption[];
  defaultPreferenceKey?: string;
  modelSource: ModelSource;
  reasoningEffort: ReasoningEffort;
  theme: Theme;
  tabKey: string;
  initialThread: string | null;
  autoSend?: ExplanationHandoff;
  initialDraft?: string;
  onCitationClick: (entity: Entity) => void;
  onHandoff: (handoff: ExplanationHandoff) => void;
  onThreadIdChange: (tabKey: string, threadId: string | null) => void;
  onThreadReset: (tabKey: string) => void;
  onThreadsChange: (tabKey: string, threadId: string, threads: ChatKitThreadSummary[]) => void;
}) {
  const [activity, setActivity] = useState<{ replyId: string; segmentId: number; text: string; status: string } | null>(null);
  const [assistantStatus, setAssistantStatus] = useState<{ replyId: string; status: "thinking" | "reconnecting"; attempt?: number } | null>(null);
  const [systemIsDark, setSystemIsDark] = useState(() => window.matchMedia("(prefers-color-scheme: dark)").matches);
  const activeOfferRef = useRef<{ replyId: string; offerId: string } | null>(null);
  const [offer, setOffer] = useState<{
    replyId: string;
    offerId: string;
    text: string;
    model: string;
  } | null>(null);
  const [failedForward, setFailedForward] = useState<{ text: string; model: string } | null>(null);
  const [failedAction, setFailedAction] = useState<{ replyId: string; offerId: string } | null>(null);
  const [resolvingOfferId, setResolvingOfferId] = useState<string | null>(null);
  const [retryingForward, setRetryingForward] = useState(false);
  const [retryingAction, setRetryingAction] = useState(false);
  const controlRef = useRef<ChatKitActions | null>(null);
  const resolvingOfferRef = useRef<string | null>(null);
  const retryingForwardRef = useRef(false);
  const retryingActionRef = useRef(false);
  const autoSendStartedRef = useRef(false);
  const initialDraftStartedRef = useRef(false);
  const handedOffOffersRef = useRef(new Set<string>());
  const reasoningEffortRef = useRef(reasoningEffort);
  reasoningEffortRef.current = reasoningEffort;
  const fetchWithToken = useCallback<typeof fetch>((input, init = {}) => {
    const headers = new Headers(input instanceof Request ? input.headers : undefined);
    new Headers(init.headers).forEach((value, key) => headers.set(key, value));
    headers.set("Authorization", `Bearer ${connection.token}`);
    headers.delete("X-OpenRead-Reasoning-Effort");
    if (modelSource === "chatgpt") headers.set("X-OpenRead-Reasoning-Effort", reasoningEffortRef.current);
    return window.fetch(input, { ...init, headers });
  }, [connection.token, modelSource]);
  const refreshThreads = useCallback(async (threadId: string) => {
    try {
      const response = await fetchWithToken(connection.url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ type: "threads.list", params: {} }),
      });
      if (!response.ok) return;
      const value: unknown = await response.json();
      if (!value || typeof value !== "object" || !Array.isArray((value as { data?: unknown }).data)) return;
      const threads = (value as { data: unknown[] }).data.flatMap((item): ChatKitThreadSummary[] => {
        if (!item || typeof item !== "object") return [];
        const thread = item as Record<string, unknown>;
        if (typeof thread.id !== "string") return [];
        return [{
          id: thread.id,
          title: typeof thread.title === "string" ? thread.title : null,
        }];
      });
      onThreadsChange(tabKey, threadId, threads);
    } catch {
      // The active ChatKit session still works if tab metadata cannot be refreshed.
    }
  }, [connection.url, fetchWithToken, onThreadsChange, tabKey]);
  const sendHandoff = useCallback(async (handoff: ExplanationHandoff) => {
    try {
      await controlRef.current?.sendUserMessage({ ...handoff, newThread: true });
    } catch {
      try {
        await controlRef.current?.setComposerValue({ text: handoff.text, selectedModelId: handoff.model });
      } catch {}
      setFailedForward(handoff);
    }
  }, []);
  const onReady = useCallback(() => {
    if (autoSend && !autoSendStartedRef.current) {
      autoSendStartedRef.current = true;
      void sendHandoff(autoSend);
    } else if (initialDraft && !initialDraftStartedRef.current) {
      initialDraftStartedRef.current = true;
      void controlRef.current?.setComposerValue({ text: initialDraft }).catch(() => {});
    }
  }, [autoSend, initialDraft, sendHandoff]);
  const scheme = theme === "system"
    ? systemIsDark ? "dark" : "light"
    : theme === "black" ? "dark" : "light";
  useEffect(() => {
    const preference = window.matchMedia("(prefers-color-scheme: dark)");
    const update = () => setSystemIsDark(preference.matches);
    preference.addEventListener("change", update);
    return () => preference.removeEventListener("change", update);
  }, []);
  const onEffect = useCallback(({ name, data }: { name: string; data?: Record<string, unknown> }) => {
    if (name === "openread.agent.status") {
      const replyId = typeof data?.reply_id === "string" ? data.reply_id : "";
      const status = data?.status;
      if (!replyId) return;
      if (status === "clear") {
        setAssistantStatus((current) => current?.replyId === replyId ? null : current);
      } else if (status === "thinking" || status === "reconnecting") {
        const attempt = typeof data?.attempt === "number" ? data.attempt : undefined;
        setAssistantStatus({ replyId, status, attempt });
      }
      return;
    }
    if (name === "openread.agent.activity") {
      const replyId = typeof data?.reply_id === "string" ? data.reply_id : "";
      const segmentId = typeof data?.segment_id === "number" ? data.segment_id : 0;
      const kind = typeof data?.kind === "string" ? data.kind : "";
      const text = typeof data?.text === "string" ? data.text : "";
      setOffer((current) => current?.replyId === replyId ? current : null);
      if (kind === "clear") {
        setActivity((current) => current?.replyId === replyId && current.segmentId === segmentId ? null : current);
      } else if (kind === "text") {
        setActivity((current) => {
          const prior = current?.replyId === replyId && current.segmentId === segmentId ? current : null;
          return { replyId, segmentId, text: `${prior?.text ?? ""}${text}`.slice(-2400), status: prior?.status ?? "正在整理资料…" };
        });
      } else {
        const status = kind === "search" ? "正在联网搜索…"
          : kind === "tool_start" ? "正在调用资料工具…"
            : kind === "tool_done" ? "资料工具已返回。" : "正在处理…";
        setActivity((current) => ({
          replyId,
          segmentId,
          text: current?.replyId === replyId && current.segmentId === segmentId ? current.text : "",
          status,
        }));
      }
      return;
    }
    if (name === "openread.explanation.offer") {
      const replyId = typeof data?.reply_id === "string" ? data.reply_id : "";
      const offerId = typeof data?.offer_id === "string" ? data.offer_id : "";
      const text = typeof data?.text === "string" ? data.text : "";
      const model = typeof data?.model === "string" ? data.model : "";
      if (replyId && offerId && text && model) {
        activeOfferRef.current = { replyId, offerId };
        setOffer({ replyId, offerId, text, model });
        setFailedForward(null);
        setFailedAction(null);
      }
      return;
    }
    if (name === "openread.explanation.draft") {
      const offerId = typeof data?.offer_id === "string" ? data.offer_id : "";
      const text = typeof data?.text === "string" ? data.text : "";
      const model = typeof data?.model === "string" ? data.model : "";
      if (!offerId || !text || !model || handedOffOffersRef.current.has(offerId)) return;
      handedOffOffersRef.current.add(offerId);
      if (activeOfferRef.current?.offerId === offerId) activeOfferRef.current = null;
      if (resolvingOfferRef.current === offerId) {
        resolvingOfferRef.current = null;
        setResolvingOfferId(null);
      }
      setActivity(null);
      setAssistantStatus(null);
      setOffer((current) => current?.offerId === offerId ? null : current);
      setFailedForward(null);
      setFailedAction((current) => current?.offerId === offerId ? null : current);
      onHandoff({ text, model });
      return;
    }
    if (name === "openread.explanation.dismissed") {
      const replyId = typeof data?.reply_id === "string" ? data.reply_id : "";
      const offerId = typeof data?.offer_id === "string" ? data.offer_id : "";
      const activeOffer = activeOfferRef.current;
      const matches = (current: { replyId: string; offerId: string } | null) =>
        (!replyId && !offerId) || (!!current &&
          ((!!replyId && current.replyId === replyId) || (!!offerId && current.offerId === offerId)));
      const matchesActiveOffer = matches(activeOffer);
      if (matchesActiveOffer) activeOfferRef.current = null;
      setOffer((current) => matches(current) ? null : current);
      setFailedAction((current) => matches(current) ? null : current);
      if ((!replyId && !offerId) || (offerId && resolvingOfferRef.current === offerId) ||
        (matchesActiveOffer && activeOffer && resolvingOfferRef.current === activeOffer.offerId)) {
        resolvingOfferRef.current = null;
        setResolvingOfferId(null);
      }
    }
  }, [onHandoff]);
  const onResponseStart = useCallback(() => {
    setActivity(null);
    setAssistantStatus(null);
    activeOfferRef.current = null;
    setOffer(null);
    setFailedAction(null);
    resolvingOfferRef.current = null;
    setResolvingOfferId(null);
    setFailedForward(null);
  }, []);
  const onResponseEnd = useCallback(() => {
    setActivity(null);
    setAssistantStatus(null);
    const hasPendingAction = activeOfferRef.current?.offerId === resolvingOfferRef.current;
    if (!hasPendingAction) {
      activeOfferRef.current = null;
      resolvingOfferRef.current = null;
      setResolvingOfferId(null);
    }
    setOffer(null);
  }, []);
  const onError = useCallback(() => {
    setActivity(null);
    setAssistantStatus(null);
    const hasPendingAction = activeOfferRef.current?.offerId === resolvingOfferRef.current;
    if (!hasPendingAction) {
      activeOfferRef.current = null;
      resolvingOfferRef.current = null;
      setResolvingOfferId(null);
    }
    setOffer(null);
  }, []);
  const onThreadChange = useCallback(({ threadId }: { threadId: string | null }) => {
    setActivity(null);
    setAssistantStatus(null);
    activeOfferRef.current = null;
    setOffer(null);
    resolvingOfferRef.current = null;
    setResolvingOfferId(null);
    setFailedForward(null);
    setFailedAction(null);
    if (threadId || !initialThread) onThreadIdChange(tabKey, threadId);
    if (threadId) void refreshThreads(threadId);
  }, [initialThread, onThreadIdChange, refreshThreads, tabKey]);
  const options = useMemo<UseChatKitOptions>(() => ({
    api: { url: connection.url, domainKey: chatKitDomainKey, fetch: fetchWithToken },
    initialThread,
    locale: "zh-CN",
    frameTitle: "OpenRead 对话",
    theme: {
      colorScheme: scheme,
      radius: "soft",
      density: "compact",
      color: {
        accent: { primary: scheme === "dark" ? "#78aaff" : "#1769f6", level: 2 },
        surface: { background: scheme === "dark" ? "#202224" : theme === "warm" ? "#fffaf0" : "#ffffff", foreground: scheme === "dark" ? "#f0f1f2" : "#17191e" },
      },
    },
    header: { enabled: false },
    history: { enabled: false },
    composer: {
      placeholder: "向 OpenRead 提问…",
      attachments: { enabled: false },
      models: models.map((model, index) => ({ id: model.id, label: model.label, default: defaultPreferenceKey
        ? model.preferenceKey === defaultPreferenceKey
        : index === 0 })),
    },
    entities: { onClick: onCitationClick },
    thread: { autoScroll: true },
    onResponseStart,
    onResponseEnd,
    onError,
    onReady,
    onThreadChange,
    onEffect,
  }), [connection.url, defaultPreferenceKey, fetchWithToken, initialThread, models, onCitationClick, onEffect, onError, onReady, onResponseEnd, onResponseStart, onThreadChange, scheme, theme]);
  const { control, setThreadId, setComposerValue, sendUserMessage, sendCustomAction } = useChatKit(options);
  controlRef.current = { setThreadId, setComposerValue, sendUserMessage, sendCustomAction };
  const resolveOffer = async (accepted: boolean) => {
    if (!offer) return;
    if (resolvingOfferRef.current === offer.offerId) return;
    resolvingOfferRef.current = offer.offerId;
    setResolvingOfferId(offer.offerId);
    try {
      await sendCustomAction({
        type: "open_explanation",
        payload: { offer_id: offer.offerId, accepted },
      });
      if (!accepted) setOffer(null);
    } catch {
      if (accepted && activeOfferRef.current?.offerId === offer.offerId) {
        activeOfferRef.current = null;
        setOffer(null);
        setFailedAction({ replyId: offer.replyId, offerId: offer.offerId });
      }
    } finally {
      if (resolvingOfferRef.current === offer.offerId) {
        resolvingOfferRef.current = null;
        setResolvingOfferId(null);
      }
    }
  };
  const retryAction = async () => {
    if (!failedAction || resolvingOfferRef.current || retryingActionRef.current) return;
    const action = failedAction;
    retryingActionRef.current = true;
    resolvingOfferRef.current = action.offerId;
    setResolvingOfferId(action.offerId);
    setRetryingAction(true);
    try {
      await sendCustomAction({
        type: "open_explanation",
        payload: { offer_id: action.offerId, accepted: true },
      });
      setFailedAction((current) => current?.offerId === action.offerId ? null : current);
    } catch {
      // Keep the retry banner until the server confirms the action.
    } finally {
      if (resolvingOfferRef.current === action.offerId) {
        resolvingOfferRef.current = null;
        setResolvingOfferId(null);
      }
      retryingActionRef.current = false;
      setRetryingAction(false);
    }
  };
  const retryForward = async () => {
    if (!failedForward || retryingForwardRef.current) return;
    retryingForwardRef.current = true;
    setRetryingForward(true);
    const handoff = failedForward;
    try {
      onThreadReset(tabKey);
      await controlRef.current?.setThreadId(null);
      await controlRef.current?.sendUserMessage({ ...handoff, newThread: true });
      setFailedForward(null);
    } catch {
      try {
        await controlRef.current?.setComposerValue({ text: handoff.text, selectedModelId: handoff.model });
      } catch {}
      setFailedForward(handoff);
    } finally {
      retryingForwardRef.current = false;
      setRetryingForward(false);
    }
  };

  return <div className="chatkit-session">
    <ChatKit control={control} className="chatkit-widget" aria-label="Explanation 对话" />
    {failedForward && <div className="chatkit-banner" role="alert">
      新建对话未能自动完成。原问题已保留，
      <button disabled={retryingForward} onClick={() => void retryForward()}>
        {retryingForward ? "正在重试…" : "重试新建并发送"}
      </button>
    </div>}
    {failedAction && <div className="chatkit-banner" role="alert">
      新建确认未能完成，原问题仍在当前对话中。
      <button disabled={retryingAction} onClick={() => void retryAction()}>
        {retryingAction ? "正在重试…" : "重试确认"}
      </button>
    </div>}
    {offer && <div className="chatkit-banner" role="group" aria-label="新建 Explanation 对话">
      <span>要把这条问题放到新的 Explanation 对话吗？</span>
      <button disabled={resolvingOfferId === offer.offerId} onClick={() => void resolveOffer(true)}>
        {resolvingOfferId === offer.offerId ? "正在处理…" : "新开对话"}
      </button>
      <button disabled={resolvingOfferId === offer.offerId} onClick={() => void resolveOffer(false)}>暂不</button>
    </div>}
    {!offer && (assistantStatus || activity) && <div className="chatkit-activity" role="status" aria-live="polite">
      <span>{assistantStatus
        ? assistantStatus.status === "thinking"
          ? "正在进行思考..."
          : `正在尝试重新连接... 第 ${assistantStatus.attempt ?? 1} 次`
        : activity?.status}</span>
      {!assistantStatus && activity?.text && <p>{activity.text}</p>}
    </div>}
  </div>;
}
