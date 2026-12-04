import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent, type PointerEvent } from "react";
import { Channel } from "@tauri-apps/api/core";
import { call, errorMessage } from "./commands";
import { Confirm } from "./confirm";
import { ChatSession, type ChatConnection, type ChatThreadSummary, type ChatTextSelection, type ChatCitationTarget, type ExplanationHandoff } from "../agent_ui/chat_ui/ChatSession";
import { chatRequest } from "../agent_ui/chat_ui/chatTransport";
import type { AnnotationLaunchContext } from "../agent_ui/chat_ui/chatTypes";
import type { ChatAnnotationMark } from "../agent_ui/chat_ui/chatTypes";
import type { Theme } from "./settings";
import type { ChatModelOption, DefaultModels, ModelCatalogState, ModelSource, ReasoningEffort } from "./models";
import { PdfViewer, pdfSelectionClientRect, type PdfAnnotationMark, type PdfTextSelection, type PdfViewState } from "../source/PDF/PdfViewer";
import type { PdfSelection } from "../source/PDF/document";
import { connectPdfParser, releasePdfDocument } from "../source/PDF/document";
import { MarkdownRenderer, renderedOffsetForSource, safeExternalUrl, type MarkdownTextSelection } from "../source/markdown/MarkdownRenderer";
import { SourceOverview } from "../source_ui/SourceOverview";
import { AnnotationWindow, type AnnotationPosition } from "../agent_ui/annotation_ui/AnnotationWindow";

type Source = { id: string; name: string; format?: "pdf" | "markdown" };
type ImportResult = { imported: Source[]; errors: string[] };
type InitProgress = { phase: string; currentPage: number; totalPages: number };
type SourceOverviewContent = { markdown: string; citations: { title: string; url: string }[]; notes: string[] };
type InitResult = ({ status: "completed" } & SourceOverviewContent) | { status: "cancelled" };
type CitationJump = { sourceId: string; pageNumber: number };
type ExplanationTab = { key: string; initialThread: string | null; threadId: string | null; title: string; autoSend?: ExplanationHandoff };
type AnnotationOwner = { kind: "explanation" | "annotation"; id: string };
type AnnotationAnchor =
  | { kind: "pdf"; selection: PdfSelection; range: Range; label: string; quote: string; excerpt: string }
  | { kind: "markdown"; sourceId: string; sourceRange: { start: number; end: number }; range: Range; label: string; quote: string; excerpt: string }
  | { kind: "chat"; owner: AnnotationOwner; parentThreadId: string; messageId: string; serverMessageId?: string; role: "user" | "assistant"; start: number; end: number; label: string; quote: string; excerpt: string };
type PendingTextSelection =
  | { kind: "pdf"; selection: PdfTextSelection }
  | { kind: "markdown"; sourceId: string; selection: MarkdownTextSelection; range: Range };
type AnnotationSession = { id: string; clientSessionId?: string; restoreThread?: boolean; anchor: AnnotationAnchor; position: AnnotationPosition; open: boolean; zIndex: number; threadId: string | null; title: string; autoSend?: ExplanationHandoff };
type AnnotationMarkerGroup = { key: string; ids: string[]; number: number; top: number };
type PendingAnnotationCleanup = { sessionId: string; threadId?: string };
type ArchiveConversation = {
  id: string;
  kind: "explanation" | "annotation";
  title?: string;
  createdAt?: string;
  messages: { id: string; role: "user" | "assistant"; createdAt?: string; parts: { text: string; citations: { offset: number; target: { type: "source"; sourceId: string; pageNumber: number } | { type: "url"; url: string; title?: string } }[] }[] }[];
};
type ArchiveAnnotation = {
  id: string;
  title?: string;
  discussionId?: string;
  parentAnnotationId?: string;
  anchor:
    | { type: "pdf"; sourceId: string; pageNumber: number; rect: PdfSelection["rect"]; quote: string; excerpt: string }
    | { type: "markdown"; sourceId: string; sourceRange: { start: number; end: number }; quote: string; excerpt: string }
    | { type: "conversation"; conversationId: string; messageId: string; role: "user" | "assistant"; start: number; end: number; quote: string; excerpt: string };
};
export type ArchiveBootstrap = {
  sources: Source[];
  overviews: Record<string, SourceOverviewContent>;
  conversations: ArchiveConversation[];
  annotations: ArchiveAnnotation[];
};
const clamp = (value: number) => Math.min(70, Math.max(30, value));
const ownValue = <T,>(values: Record<string, T>, key: string) =>
  Object.prototype.hasOwnProperty.call(values, key) ? values[key] : undefined;

function archiveExplanationTabs(archive?: ArchiveBootstrap): ExplanationTab[] {
  const tabs = archive?.conversations
    .filter((conversation) => conversation.kind === "explanation")
    .map((conversation) => ({
      key: crypto.randomUUID(),
      initialThread: conversation.id,
      threadId: null,
      title: conversation.title?.trim() || "新对话",
    })) ?? [];
  return tabs.length ? tabs : [{ key: crypto.randomUUID(), initialThread: null, threadId: null, title: "新对话" }];
}

function archiveAnnotationSessions(archive: ArchiveBootstrap | undefined, tabs: ExplanationTab[]): AnnotationSession[] {
  if (!archive) return [];
  return archive.annotations.map((item, index) => {
    const archiveAnchor = item.anchor;
    let anchor: AnnotationAnchor;
    if (archiveAnchor.type === "pdf") {
      const range = document.createRange();
      range.selectNodeContents(document.body);
      range.collapse(true);
      const sourceName = archive.sources.find((source) => source.id === archiveAnchor.sourceId)?.name ?? "当前 PDF";
      anchor = {
        kind: "pdf",
        selection: {
          sourceId: archiveAnchor.sourceId,
          pageNumber: archiveAnchor.pageNumber,
          rect: archiveAnchor.rect,
          text: archiveAnchor.quote,
        },
        range,
        label: `${sourceName} · 第 ${archiveAnchor.pageNumber} 页`,
        quote: archiveAnchor.quote,
        excerpt: archiveAnchor.excerpt,
      };
    } else if (archiveAnchor.type === "markdown") {
      const range = document.createRange();
      range.selectNodeContents(document.body);
      range.collapse(true);
      const sourceName = archive.sources.find((source) => source.id === archiveAnchor.sourceId)?.name ?? "当前 Markdown";
      anchor = {
        kind: "markdown",
        sourceId: archiveAnchor.sourceId,
        sourceRange: archiveAnchor.sourceRange,
        range,
        label: `${sourceName} · Markdown`,
        quote: archiveAnchor.quote,
        excerpt: archiveAnchor.excerpt,
      };
    } else {
      const owner: AnnotationOwner = item.parentAnnotationId
        ? { kind: "annotation", id: item.parentAnnotationId }
        : { kind: "explanation", id: tabs.find((tab) => tab.initialThread === archiveAnchor.conversationId)?.key ?? "" };
      anchor = {
        kind: "chat",
        owner,
        parentThreadId: archiveAnchor.conversationId,
        messageId: archiveAnchor.messageId,
        serverMessageId: archiveAnchor.messageId,
        role: archiveAnchor.role,
        start: archiveAnchor.start,
        end: archiveAnchor.end,
        label: owner.kind === "explanation" ? "Explanation · 对话消息" : "批注讨论 · 对话消息",
        quote: archiveAnchor.quote,
        excerpt: archiveAnchor.excerpt,
      };
    }
    return {
      id: item.id,
      clientSessionId: crypto.randomUUID(),
      restoreThread: !!item.discussionId,
      anchor,
      position: { left: 32 + (index % 4) * 18, top: 32 + (index % 6) * 18, width: 420, height: 540 },
      open: false,
      zIndex: 25 + index,
      threadId: item.discussionId ?? null,
      title: item.title ?? "",
    };
  });
}

function object(value: unknown): Record<string, unknown> | undefined {
  return value && typeof value === "object" ? value as Record<string, unknown> : undefined;
}

function archiveConversation(value: unknown, kind: ArchiveConversation["kind"], sourceIds: Set<string>): ArchiveConversation {
  const thread = object(value);
  if (!thread || typeof thread.id !== "string") throw new Error("无法读取完整的聊天记录。");
  const id = thread.id;
  const rawItems = object(thread.items)?.data;
  if (!Array.isArray(rawItems)) throw new Error("无法读取完整的聊天记录。");
  const messages = rawItems.flatMap((value): ArchiveConversation["messages"] => {
    const item = object(value);
    const type = item?.type;
    if (type !== "user_message" && type !== "assistant_message") return [];
    if (typeof item?.id !== "string") throw new Error("聊天消息缺少稳定 ID。");
    const content = Array.isArray(item.content) ? item.content : [];
    const parts = content.flatMap((value): ArchiveConversation["messages"][number]["parts"] => {
      const part = object(value);
      if (typeof part?.text !== "string") return [];
      const annotations = Array.isArray(part.annotations) ? part.annotations : [];
      const citations = annotations.flatMap((value): ArchiveConversation["messages"][number]["parts"][number]["citations"] => {
        const annotation = object(value);
        const source = object(annotation?.source);
        const offset = annotation?.index;
        if (!Number.isInteger(offset) || (offset as number) < 0 || !source) throw new Error("聊天引用格式无效。");
        if (source.type === "entity") {
          const data = object(source.data);
          const sourceId = typeof data?.sourceId === "string" ? data.sourceId : source.id;
          const pageValue = data?.pageNumber;
          const pageNumber = typeof pageValue === "number" ? pageValue : Number(pageValue);
          if (typeof sourceId !== "string" || !Number.isInteger(pageNumber) || pageNumber < 1) {
            throw new Error("Source 引用目标无效。");
          }
          if (!sourceIds.has(sourceId)) return [];
          return [{ offset: offset as number, target: { type: "source", sourceId, pageNumber } }];
        }
        if (source.type === "url" && typeof source.url === "string") {
          const url = safeExternalUrl(source.url);
          if (!url) return [];
          return [{ offset: offset as number, target: {
            type: "url",
            url,
            ...(typeof source.title === "string" ? { title: source.title } : {}),
          } }];
        }
        throw new Error("聊天引用目标类型不受支持。");
      });
      return [{ text: part.text, citations }];
    });
    return [{
      id: item.id,
      role: type === "user_message" ? "user" : "assistant",
      ...(typeof item.created_at === "string" ? { createdAt: item.created_at } : {}),
      parts,
    }];
  });
  return {
    id,
    kind,
    ...(typeof thread.title === "string" ? { title: thread.title } : {}),
    ...(typeof thread.created_at === "string" ? { createdAt: thread.created_at } : {}),
    messages,
  };
}

function archiveAnnotation(item: AnnotationSession): ArchiveAnnotation {
  const anchor = item.anchor;
  return {
    id: item.id,
    ...(item.title ? { title: item.title } : {}),
    ...(item.threadId ? { discussionId: item.threadId } : {}),
    ...(anchor.kind === "chat" && anchor.owner.kind === "annotation" ? { parentAnnotationId: anchor.owner.id } : {}),
    anchor: anchor.kind === "pdf"
      ? { type: "pdf", sourceId: anchor.selection.sourceId, pageNumber: anchor.selection.pageNumber,
        rect: anchor.selection.rect, quote: anchor.quote, excerpt: anchor.excerpt }
      : anchor.kind === "markdown"
        ? { type: "markdown", sourceId: anchor.sourceId, sourceRange: anchor.sourceRange, quote: anchor.quote, excerpt: anchor.excerpt }
        : { type: "conversation", conversationId: anchor.parentThreadId, messageId: anchor.serverMessageId ?? anchor.messageId,
          role: anchor.role, start: anchor.start, end: anchor.end, quote: anchor.quote, excerpt: anchor.excerpt },
  };
}

function sourceAnchorId(anchor: AnnotationAnchor) {
  if (anchor.kind === "pdf") return anchor.selection.sourceId;
  if (anchor.kind === "markdown") return anchor.sourceId;
  return undefined;
}

function utf8CharacterOffset(source: string, byteOffset: number) {
  let bytes = 0;
  let characters = 0;
  for (const character of source) {
    if (bytes >= byteOffset) break;
    const codePoint = character.codePointAt(0)!;
    bytes += codePoint <= 0x7f ? 1 : codePoint <= 0x7ff ? 2 : codePoint <= 0xffff ? 3 : 4;
    characters += character.length;
  }
  return characters;
}

function markdownAnchorRect(scroll: HTMLElement, source: string, sourceRange: { start: number; end: number }) {
  const start = utf8CharacterOffset(source, sourceRange.start);
  const match = [...scroll.querySelectorAll<HTMLElement>("[data-source-start][data-source-end]")]
    .filter((element) => Number(element.dataset.sourceStart) <= start && Number(element.dataset.sourceEnd) > start)
    .reduce<HTMLElement | undefined>((best, element) => {
      if (!best) return element;
      const span = Number(element.dataset.sourceEnd) - Number(element.dataset.sourceStart);
      const bestSpan = Number(best.dataset.sourceEnd) - Number(best.dataset.sourceStart);
      return span < bestSpan || (span === bestSpan && best.contains(element)) ? element : best;
    }, undefined);
  if (!match) return undefined;
  if (match.dataset.sourceAtomic === "true") return match.getBoundingClientRect();
  const walker = document.createTreeWalker(match, NodeFilter.SHOW_TEXT);
  const text = walker.nextNode();
  if (!(text instanceof Text) || !text.length) return match.getBoundingClientRect();
  let offset = renderedOffsetForSource(source, Number(match.dataset.sourceStart), Number(match.dataset.sourceEnd), text.data, start, !!match.closest("pre"));
  offset = Math.max(0, Math.min(text.length - 1, offset));
  if (offset > 0 && offset < text.length && /[\uDC00-\uDFFF]/.test(text.data[offset]) && /[\uD800-\uDBFF]/.test(text.data[offset - 1])) offset--;
  const end = offset + (/[\uD800-\uDBFF]/.test(text.data[offset]) ? 2 : 1);
  const range = document.createRange();
  range.setStart(text, offset);
  range.setEnd(text, Math.min(text.length, end));
  return range.getBoundingClientRect();
}

async function deleteChatKitSession(connection: ChatConnection | undefined, sessionId: string, threadId?: string) {
  if (!connection) throw new Error("聊天服务暂不可用，请重试。");
  const response = await fetch(connection.url, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${connection.token}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ type: "threads.delete", params: {
      client_session_id: sessionId,
      ...(threadId ? { thread_id: threadId } : {}),
    } }),
  });
  if (!response.ok) throw new Error("删除批注对话失败，请重试。");
}

function annotationTree(sessions: AnnotationSession[], roots: AnnotationSession[]) {
  const ids = new Set(roots.map((item) => item.id));
  let changed = true;
  while (changed) {
    changed = false;
    for (const item of sessions) {
      if (item.anchor.kind === "chat" && item.anchor.owner.kind === "annotation"
        && ids.has(item.anchor.owner.id) && !ids.has(item.id)) {
        ids.add(item.id);
        changed = true;
      }
    }
  }
  return sessions.filter((item) => ids.has(item.id));
}

export function Reader({ hidden, openSettings, modelSource, defaultModels, defaultReasoningEffort, modelCatalog, reloadModelCatalog, theme, archive }: {
  hidden: boolean;
  openSettings: () => void;
  modelSource: ModelSource;
  defaultModels: DefaultModels;
  defaultReasoningEffort: ReasoningEffort;
  modelCatalog: ModelCatalogState;
  reloadModelCatalog: (source: ModelSource) => Promise<void>;
  theme: Theme;
  archive?: ArchiveBootstrap;
}) {
  const [sources, setSources] = useState<Source[]>(() => archive?.sources ?? []);
  const [activeId, setActiveId] = useState<string | undefined>(() => archive?.sources[0]?.id);
  const [split, setSplit] = useState(50);
  const [menuOpen, setMenuOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [generationSessions, setGenerationSessions] = useState<Set<string>>(() => new Set());
  const [acrExportState, setAcrExportState] = useState<"waiting" | "saving">();
  const [confirmRemoval, setConfirmRemoval] = useState<string>();
  const [initializationPrompt, setInitializationPrompt] = useState<Source[]>();
  const [errors, setErrors] = useState<string[]>([]);
  const [markdownTexts, setMarkdownTexts] = useState<Record<string, string>>({});
  const [markdownErrors, setMarkdownErrors] = useState<Record<string, string>>({});
  const [readingMarkdownId, setReadingMarkdownId] = useState<string>();
  const [pdfViewStates, setPdfViewStates] = useState<Record<string, PdfViewState>>(() =>
    Object.fromEntries((archive?.sources ?? []).map((source) => [source.id, { page: 1, zoom: 1, fitWidth: 0 }])));
  const [parserError, setParserError] = useState("");
  const [parserReady, setParserReady] = useState(false);
  const [chatkitConnection, setChatkitConnection] = useState<ChatConnection>();
  const [chatStarted, setChatStarted] = useState(false);
  const [connectionError, setConnectionError] = useState("");
  const [chatkitRetry, setChatkitRetry] = useState(0);
  const [chatReasoningEffort, setChatReasoningEffort] = useState<ReasoningEffort>(defaultReasoningEffort);
  const [confirmExplanationRemoval, setConfirmExplanationRemoval] = useState<string>();
  const [deletingExplanationKey, setDeletingExplanationKey] = useState<string>();
  const [explanationDeleteError, setExplanationDeleteError] = useState("");
  const [explanationTabs, setExplanationTabs] = useState<ExplanationTab[]>(() => archiveExplanationTabs(archive));
  const [activeExplanationTabKey, setActiveExplanationTabKey] = useState(() => explanationTabs[0].key);
  const [overviews, setOverviews] = useState<Record<string, SourceOverviewContent>>(() => archive?.overviews ?? {});
  const [overviewSourceId, setOverviewSourceId] = useState<string>();
  const [citationJump, setCitationJump] = useState<CitationJump>();
  const [initializingSourceId, setInitializingSourceId] = useState<string>();
  const [initProgress, setInitProgress] = useState<(InitProgress & { sourceId: string })>();
  const [initErrors, setInitErrors] = useState<Record<string, string>>({});
  const [pendingTextSelection, setPendingTextSelection] = useState<PendingTextSelection>();
  const [annotations, setAnnotations] = useState<AnnotationSession[]>(() => archiveAnnotationSessions(archive, explanationTabs));
  const [openAnnotationGroup, setOpenAnnotationGroup] = useState<string>();
  const [confirmAnnotationDeletion, setConfirmAnnotationDeletion] = useState<string>();
  const [deletingAnnotationId, setDeletingAnnotationId] = useState<string>();
  const [annotationDeleteError, setAnnotationDeleteError] = useState("");
  const [pendingAnnotationCleanup, setPendingAnnotationCleanup] = useState<PendingAnnotationCleanup[]>([]);
  const [retryingAnnotationCleanup, setRetryingAnnotationCleanup] = useState(false);
  const annotationSessionsRef = useRef(annotations);
  annotationSessionsRef.current = annotations;
  const [bodySize, setBodySize] = useState({ width: 0, height: 0 });
  const [anchorLayoutVersion, setAnchorLayoutVersion] = useState(0);
  const annotationZ = useRef(24);
  const removingSourceId = useRef<string | undefined>(undefined);
  const batchInitialization = useRef(false);
  const batchCanceled = useRef(false);
  const deletingExplanationKeyRef = useRef<string | undefined>(undefined);
  const retiringAnnotationIds = useRef(new Set<string>());
  const activeExplanationTabKeyRef = useRef(activeExplanationTabKey);
  activeExplanationTabKeyRef.current = activeExplanationTabKey;
  const layout = useRef<HTMLDivElement>(null);
  const readerBody = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const active = sources.find((source) => source.id === activeId);
  const activeFormat = active?.format ?? "pdf";
  const activeViewState = active ? ownValue(pdfViewStates, active.id) : undefined;
  const activeMarkdown = active && activeFormat === "markdown" ? ownValue(markdownTexts, active.id) : undefined;
  const activeOverview = active ? ownValue(overviews, active.id) : undefined;
  const activeInitError = active ? ownValue(initErrors, active.id) ?? "" : "";
  const pendingRemoval = sources.find((source) => source.id === confirmRemoval);
  const chatModels = modelCatalog.models;
  const chatModelsLoading = modelCatalog.loading;
  const chatModelsError = modelCatalog.error;
  const defaultModel = chatModels.find((model) => model.preferenceKey === defaultModels[modelSource]) ?? chatModels[0];
  const canExportAcr = sources.length > 0 || explanationTabs.some((tab) => !!(tab.threadId ?? tab.initialThread)) || annotations.length > 0;

  useEffect(() => {
    if (!active || activeFormat !== "markdown" || ownValue(markdownTexts, active.id) !== undefined) return;
    let current = true;
    setReadingMarkdownId(active.id);
    setMarkdownErrors((errors) => { const next = { ...errors }; delete next[active.id]; return next; });
    void call<string>("read_markdown_source", { sourceId: active.id })
      .then((markdown) => { if (current) setMarkdownTexts((texts) => ({ ...texts, [active.id]: markdown })); })
      .catch((error) => { if (current) setMarkdownErrors((errors) => ({ ...errors, [active.id]: errorMessage(error) })); })
      .finally(() => { if (current) setReadingMarkdownId(undefined); });
    return () => { current = false; };
  }, [active?.id, activeFormat, markdownTexts]);

  const onGenerationChange = useCallback((sessionId: string, generating: boolean) => {
    setGenerationSessions((current) => {
      if (current.has(sessionId) === generating) return current;
      const next = new Set(current);
      if (generating) next.add(sessionId);
      else next.delete(sessionId);
      return next;
    });
  }, []);

  useEffect(() => {
    const body = readerBody.current;
    if (!body) return;
    const update = () => {
      const rect = body.getBoundingClientRect();
      setBodySize({ width: rect.width, height: rect.height });
      setAnchorLayoutVersion((version) => version + 1);
    };
    const onScroll = (event: Event) => {
      update();
      if (event.target instanceof Element && event.target.closest(".pdf-scroll, .markdown-source-scroll")) setPendingTextSelection(undefined);
    };
    const onResize = () => { update(); setPendingTextSelection(undefined); };
    const observer = new ResizeObserver(update);
    observer.observe(body);
    body.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onResize);
    update();
    return () => {
      observer.disconnect();
      body.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onResize);
    };
  }, []);

  useEffect(() => {
    if (!bodySize.width || !bodySize.height) return;
    setAnnotations((current) => current.map((item) => {
      const width = Math.min(item.position.width, bodySize.width);
      const height = Math.min(item.position.height, bodySize.height);
      return { ...item, position: { ...item.position, width, height,
        left: Math.max(0, Math.min(bodySize.width - width, item.position.left)),
        top: Math.max(0, Math.min(bodySize.height - height, item.position.top)) } };
    }));
  }, [bodySize]);

  useEffect(() => setPendingTextSelection(undefined), [activeId]);

  useEffect(() => {
    void connectPdfParser().then(() => setParserReady(true)).catch((err) => setParserError(errorMessage(err)));
  }, []);

  useEffect(() => {
    let active = true;
    setConnectionError("");
    void call<ChatConnection>("get_chatkit_connection").then((connection) => {
      if (active) setChatkitConnection(connection);
    }).catch((err) => {
      if (active) setConnectionError(errorMessage(err));
    });
    return () => { active = false; };
  }, [chatkitRetry]);

  useEffect(() => {
    if (chatkitConnection && (chatModels.length > 0 || archive)) setChatStarted(true);
  }, [archive, chatkitConnection, chatModels]);

  useEffect(() => setChatReasoningEffort(defaultReasoningEffort), [defaultReasoningEffort]);

  const createExplanationTab = useCallback((autoSend?: ExplanationHandoff) => {
    const tab: ExplanationTab = {
      key: crypto.randomUUID(),
      initialThread: null,
      threadId: null,
      title: "新对话",
      autoSend,
    };
    setExplanationTabs((current) => [...current, tab]);
    activeExplanationTabKeyRef.current = tab.key;
    setActiveExplanationTabKey(tab.key);
  }, []);

  const selectExplanationTab = useCallback((key: string) => {
    activeExplanationTabKeyRef.current = key;
    setActiveExplanationTabKey(key);
  }, []);

  const updateExplanationThreadId = useCallback((key: string, threadId: string | null) => {
    setExplanationTabs((current) => {
      return current.map((tab) => tab.key === key ? { ...tab, threadId } : tab);
    });
  }, []);

  const updateExplanationThreads = useCallback((key: string, threadId: string, threads: ChatThreadSummary[]) => {
    const title = threads.find((thread) => thread.id === threadId)?.title;
    if (!title) return;
    setExplanationTabs((current) => current.map((tab) =>
      tab.key === key && tab.threadId === threadId ? { ...tab, title } : tab));
  }, []);

  async function removeExplanationThread(key: string) {
    if (deletingExplanationKeyRef.current || acrExportState) return;
    const tab = explanationTabs.find((item) => item.key === key);
    if (!tab) return;
    setConfirmExplanationRemoval(undefined);
    setExplanationDeleteError("");
    deletingExplanationKeyRef.current = key;
    setDeletingExplanationKey(key);
    const currentAnnotations = annotationSessionsRef.current;
    const roots = currentAnnotations.filter((item) => item.anchor.kind === "chat"
      && item.anchor.owner.kind === "explanation" && item.anchor.owner.id === key);
    const dependentAnnotations = annotationTree(currentAnnotations, roots);
    const dependentIds = new Set(dependentAnnotations.map((item) => item.id));
    retiringAnnotationIds.current = new Set([...retiringAnnotationIds.current, ...dependentIds]);
    try {
      await deleteChatKitSession(chatkitConnection, key, tab.threadId ?? tab.initialThread ?? undefined);
      setAnnotations((current) => current.filter((item) => !dependentIds.has(item.id)));
      const cleanupFailures: PendingAnnotationCleanup[] = [];
      for (const annotation of dependentAnnotations) {
        const sessionId = annotation.clientSessionId ?? annotation.id;
        try { await deleteChatKitSession(chatkitConnection, sessionId, annotation.threadId ?? undefined); }
        catch { cleanupFailures.push({ sessionId, threadId: annotation.threadId ?? undefined }); }
      }
      if (cleanupFailures.length) setPendingAnnotationCleanup((current) => [...current, ...cleanupFailures]);

      const index = explanationTabs.findIndex((item) => item.key === key);
      const replacement = { key: crypto.randomUUID(), initialThread: null, threadId: null, title: "新对话" };
      const shouldSelectNext = activeExplanationTabKeyRef.current === key;
      const next = explanationTabs[index + 1] ?? explanationTabs[index - 1] ?? replacement;
      setExplanationTabs((current) => {
        const remaining = current.filter((item) => item.key !== key);
        if (!remaining.length) return [replacement];
        return shouldSelectNext && !remaining.some((item) => item.key === next.key)
          ? [...remaining, replacement]
          : remaining;
      });
      if (shouldSelectNext) {
        const activeKey = next.key;
        activeExplanationTabKeyRef.current = activeKey;
        setActiveExplanationTabKey(activeKey);
      }
    } catch (error) {
      setExplanationDeleteError(error instanceof Error ? error.message : errorMessage(error));
    } finally {
      const remaining = new Set(retiringAnnotationIds.current);
      dependentIds.forEach((id) => remaining.delete(id));
      retiringAnnotationIds.current = remaining;
      deletingExplanationKeyRef.current = undefined;
      setDeletingExplanationKey(undefined);
    }
  }

  useEffect(() => {
    if (!menuOpen) return;
    const close = (event: globalThis.PointerEvent) => {
      if (!menu.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMenuOpen(false);
        menu.current?.querySelector("button")?.focus();
      }
    };
    document.addEventListener("pointerdown", close);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", escape);
    };
  }, [menuOpen]);

  useEffect(() => {
    if (acrExportState !== "waiting" || generationSessions.size > 0) return;
    setAcrExportState("saving");
    void (async () => {
      try {
        const threads = new Map<string, ArchiveConversation["kind"]>();
        for (const tab of explanationTabs) {
          const id = tab.threadId ?? tab.initialThread;
          if (id) threads.set(id, "explanation");
        }
        for (const annotation of annotations) {
          if (!annotation.threadId) continue;
          if (threads.has(annotation.threadId) && threads.get(annotation.threadId) !== "annotation") {
            throw new Error("对话类型冲突，无法导出 ACR。");
          }
          threads.set(annotation.threadId, "annotation");
        }

        const sourceIds = new Set(sources.filter((source) => source.format !== "markdown").map((source) => source.id));
        const conversations: ArchiveConversation[] = [];
        for (const [id, kind] of threads) {
          if (!chatkitConnection) throw new Error("聊天服务暂不可用，无法读取完整对话。");
          const response = await chatRequest(chatkitConnection, { type: "threads.get_by_id", params: { thread_id: id } });
          conversations.push(archiveConversation(await response.json(), kind, sourceIds));
        }
        const exportOverviews = Object.fromEntries(Object.entries(overviews).map(([id, overview]) => [id, {
          ...overview,
          citations: overview.citations.flatMap((citation) => {
            const url = safeExternalUrl(citation.url);
            return url ? [{ ...citation, url }] : [];
          }),
        }]));
        const snapshot = {
          overviews: exportOverviews,
          conversations,
          annotations: annotations.map(archiveAnnotation),
        };
        await call<boolean>("export_acr", { snapshot });
      } catch (error) {
        setErrors([errorMessage(error)]);
      } finally {
        setAcrExportState(undefined);
      }
    })();
  }, [acrExportState, annotations, chatkitConnection, deletingAnnotationId, deletingExplanationKey, explanationTabs, generationSessions, overviews, retryingAnnotationCleanup, sources]);

  function exportAcr() {
    setMenuOpen(false);
    if (busy || initializingSourceId || deletingExplanationKey || deletingAnnotationId || retryingAnnotationCleanup || acrExportState) return;
    setErrors([]);
    setAcrExportState("waiting");
  }

  async function openAcr() {
    setMenuOpen(false);
    try {
      await call<boolean>("open_acr");
    } catch (err) {
      setErrors([errorMessage(err)]);
    }
  }

  async function importFiles() {
    setMenuOpen(false);
    if (busy || initializingSourceId || acrExportState) return;
    setBusy(true);
    setErrors([]);
    let imported: Source[] = [];
    let initializeAfterImport: Source[] = [];
    try {
      const result = await call<ImportResult>("import_sources");
      imported = result.imported;
      initializeAfterImport = imported.filter((source) => source.format !== "markdown");
      if (imported.length) {
        setSources((current) => [...current, ...imported]);
        setPdfViewStates((current) => Object.fromEntries([...initializeAfterImport.map((source) => [source.id, { page: 1, zoom: 1, fitWidth: 0 } as PdfViewState]), ...Object.entries(current)]));
        setActiveId(imported.at(-1)?.id);
      }
      setErrors(result.errors);
    } catch (err) {
      setErrors([errorMessage(err)]);
    } finally {
      setBusy(false);
      if (initializeAfterImport.length) setInitializationPrompt(initializeAfterImport);
    }
  }

  async function initializeImported(sourcesToInitialize: Source[]) {
    setInitializationPrompt(undefined);
    if (!defaultModel) {
      const message = "当前没有可用模型，请先在设置中配置模型。";
      setInitErrors((current) => ({
        ...current,
        ...Object.fromEntries(sourcesToInitialize.map((source) => [source.id, message])),
      }));
      setActiveId(sourcesToInitialize[0]?.id);
      return;
    }
    batchInitialization.current = true;
    batchCanceled.current = false;
    const failed: string[] = [];
    try {
      for (const source of sourcesToInitialize) {
        setActiveId(source.id);
        const completed = await initializeSource(source);
        if (batchCanceled.current) break;
        if (!completed) failed.push(source.id);
      }
    } finally {
      batchInitialization.current = false;
      batchCanceled.current = false;
      if (failed.length) setActiveId(failed[0]);
    }
  }

  async function removeSource(id: string) {
    const target = sources.find((source) => source.id === id);
    if (!target || busy || initializingSourceId || retryingAnnotationCleanup || acrExportState) return;
    removingSourceId.current = id;
    const currentAnnotations = annotationSessionsRef.current;
    const roots = currentAnnotations.filter((item) => sourceAnchorId(item.anchor) === id);
    const targetAnnotations = annotationTree(currentAnnotations, roots);
    const removedAnnotationIds = new Set(targetAnnotations.map((item) => item.id));
    retiringAnnotationIds.current = new Set([...retiringAnnotationIds.current, ...removedAnnotationIds]);
    setConfirmRemoval(undefined);
    setBusy(true);
    setErrors([]);
    try {
      await call("remove_source", { id });
      releasePdfDocument(id);
      const index = sources.indexOf(target);
      const remaining = sources.filter((source) => source.id !== id);
      setSources(remaining);
      setPdfViewStates((current) => { const next = { ...current }; delete next[id]; return next; });
      setOverviews((current) => { const next = { ...current }; delete next[id]; return next; });
      setInitErrors((current) => { const next = { ...current }; delete next[id]; return next; });
      setMarkdownTexts((current) => { const next = { ...current }; delete next[id]; return next; });
      setMarkdownErrors((current) => { const next = { ...current }; delete next[id]; return next; });
      setAnnotations((current) => current.filter((item) => !removedAnnotationIds.has(item.id)));
      setPendingTextSelection((current) => current && (current.kind === "pdf" ? current.selection.selection.sourceId : current.sourceId) === id ? undefined : current);
      if (overviewSourceId === id) setOverviewSourceId(undefined);
      setActiveId((currentId) => currentId === id ? remaining[Math.min(index, remaining.length - 1)]?.id : currentId);
      const cleanupFailures: PendingAnnotationCleanup[] = [];
      for (const annotation of targetAnnotations) {
        const sessionId = annotation.clientSessionId ?? annotation.id;
        try {
          await deleteChatKitSession(chatkitConnection, sessionId, annotation.threadId ?? undefined);
        } catch {
          cleanupFailures.push({ sessionId, threadId: annotation.threadId ?? undefined });
        }
      }
      if (cleanupFailures.length) setPendingAnnotationCleanup((current) => [...current, ...cleanupFailures]);
    } catch (err) {
      setErrors([errorMessage(err)]);
    } finally {
      const remainingRetiring = new Set(retiringAnnotationIds.current);
      removedAnnotationIds.forEach((annotationId) => remainingRetiring.delete(annotationId));
      retiringAnnotationIds.current = remainingRetiring;
      if (removingSourceId.current === id) removingSourceId.current = undefined;
      setBusy(false);
    }
  }

  async function retryAnnotationCleanup() {
    if (retryingAnnotationCleanup || acrExportState || !pendingAnnotationCleanup.length) return;
    setRetryingAnnotationCleanup(true);
    const failures: PendingAnnotationCleanup[] = [];
    const attemptedIds = new Set(pendingAnnotationCleanup.map((pending) => pending.sessionId));
    for (const pending of pendingAnnotationCleanup) {
      try {
        await deleteChatKitSession(chatkitConnection, pending.sessionId, pending.threadId);
      } catch {
        failures.push(pending);
      }
    }
    setPendingAnnotationCleanup((current) => [
      ...current.filter((pending) => !attemptedIds.has(pending.sessionId)),
      ...failures,
    ]);
    setRetryingAnnotationCleanup(false);
  }

  async function initializeSource(source: Source): Promise<boolean> {
    if (source.format === "markdown") return false;
    if (acrExportState || ((initializingSourceId || busy) && !batchInitialization.current)) return false;
    if (!defaultModel) {
      setInitErrors((current) => ({ ...current, [source.id]: "当前没有可用模型，请先在设置中配置模型。" }));
      return false;
    }
    setInitErrors((current) => { const next = { ...current }; delete next[source.id]; return next; });
    setInitializingSourceId(source.id);
    setInitProgress({ sourceId: source.id, phase: "reading", currentPage: 0, totalPages: 0 });
    const progress = new Channel<InitProgress>();
    progress.onmessage = (value) => setInitProgress({ ...value, sourceId: source.id });
    try {
      const result = await call<InitResult>("initialize_source", {
        sourceId: source.id,
        modelRouteId: defaultModel.id,
        reasoningEffort: modelSource === "chatgpt" ? defaultReasoningEffort : "auto",
        progress,
      });
      if (result.status === "completed") {
        setOverviews((current) => ({ ...current, [source.id]: result }));
        return true;
      }
      return false;
    } catch (err) {
      setInitErrors((current) => ({ ...current, [source.id]: errorMessage(err) }));
      return false;
    } finally {
      setInitializingSourceId(undefined);
      setInitProgress(undefined);
    }
  }

  async function cancelInitialization(sourceId: string) {
    if (batchInitialization.current) batchCanceled.current = true;
    try {
      await call("cancel_source_initialization", { sourceId });
    } catch (err) {
      setInitErrors((current) => ({ ...current, [sourceId]: errorMessage(err) }));
    }
  }

  const openCitation = useCallback((target: ChatCitationTarget) => {
    if (target.type !== "entity") return;
    const sourceId = target.data?.sourceId;
    const pageNumber = Number(target.data?.pageNumber);
    if (typeof sourceId !== "string" || !sources.some((source) => source.id === sourceId) || !Number.isInteger(pageNumber) || pageNumber < 1) return;
    setOverviewSourceId(undefined);
    setCitationJump({ sourceId, pageNumber });
    setActiveId(sourceId);
  }, [sources]);

  const clearCitationJump = useCallback((sourceId: string) => {
    setCitationJump((current) => current?.sourceId === sourceId ? undefined : current);
  }, []);

  const openMarkdownLink = useCallback((event: MouseEvent<HTMLAnchorElement>, url: string) => {
    event.preventDefault();
    void call("open_external_url", { url }).catch((error) => setErrors([errorMessage(error)]));
  }, []);

  const createAnnotation = useCallback((anchor: AnnotationAnchor, bounds: { left: number; top: number; right: number; bottom: number }, autoSend?: ExplanationHandoff) => {
    if (acrExportState) return;
    if (sourceAnchorId(anchor) && removingSourceId.current === sourceAnchorId(anchor)) return;
    const body = readerBody.current?.getBoundingClientRect();
    if (!body) return;
    const width = Math.min(460, body.width);
    const height = Math.min(570, body.height);
    const selectedRight = bounds.right || body.left + body.width / 2;
    const selectedTop = bounds.top || body.top + 40;
    const left = selectedRight > body.left + body.width / 2
      ? (bounds.left || body.left + body.width / 2) - width - 12
      : selectedRight + 12;
    const session: AnnotationSession = {
      id: crypto.randomUUID(), anchor,
      position: {
        left: Math.max(0, Math.min(body.width - width, left - body.left)),
        top: Math.max(0, Math.min(body.height - height, selectedTop - body.top - 32)),
        width, height,
      },
      open: true, zIndex: ++annotationZ.current, threadId: null, title: "", autoSend,
    };
    setAnnotations((current) => [...current, session]);
  }, [acrExportState]);

  const createChatAnnotation = useCallback((owner: AnnotationOwner, selection: ChatTextSelection) => {
    if (retiringAnnotationIds.current.has(owner.id)
      || (owner.kind === "explanation" && deletingExplanationKeyRef.current === owner.id)) return;
    const parentThreadId = owner.kind === "explanation"
      ? explanationTabs.find((tab) => tab.key === owner.id)?.threadId
      : annotationSessionsRef.current.find((item) => item.id === owner.id)?.threadId;
    if (!parentThreadId) return;
    const roleLabel = selection.role === "user" ? "用户消息" : "OpenRead 回复";
    const label = `${owner.kind === "explanation" ? "Explanation" : "批注讨论"} · ${roleLabel}`;
    createAnnotation({ kind: "chat", owner, parentThreadId, messageId: selection.messageId, serverMessageId: selection.serverMessageId, role: selection.role,
      start: selection.start, end: selection.end, quote: selection.quote, excerpt: selection.excerpt, label }, selection.bounds);
  }, [createAnnotation, explanationTabs]);

  const chatMarksFor = (owner: AnnotationOwner): ChatAnnotationMark[] => annotations.flatMap((item) => {
    const anchor = item.anchor;
    if (item.open || anchor.kind !== "chat" || anchor.owner.kind !== owner.kind || anchor.owner.id !== owner.id) return [];
    return [{ id: item.id, messageId: anchor.messageId, start: anchor.start, end: anchor.end, quote: anchor.quote, title: item.title }];
  });

  const annotationMarks = useMemo<PdfAnnotationMark[]>(() => annotations
    .filter((item) => !item.open && item.anchor.kind === "pdf" && item.anchor.selection.sourceId === activeId)
    .map((item) => item.anchor.kind === "pdf" ? ({ id: item.id, selection: item.anchor.selection }) : undefined)
    .filter((item): item is PdfAnnotationMark => !!item), [activeId, annotations]);

  const annotationMarkers = useMemo(() => {
    const body = readerBody.current?.getBoundingClientRect();
    const scroll = layout.current?.querySelector<HTMLElement>(activeFormat === "markdown" ? ".markdown-source-scroll" : ".pdf-scroll");
    if (!body || !scroll || !activeId || overviewSourceId === activeId) return [];
    const viewport = scroll.getBoundingClientRect();
    const markers: { id: string; rawTop: number }[] = [];
    annotations.forEach((item) => {
      if (item.open) return;
      let rect: DOMRect | undefined;
      if (item.anchor.kind === "pdf" && item.anchor.selection.sourceId === activeId) {
        const liveRect = item.anchor.range.startContainer.isConnected ? item.anchor.range.getBoundingClientRect() : undefined;
        rect = liveRect?.width && liveRect.height ? liveRect : pdfSelectionClientRect(item.anchor.selection);
      } else if (item.anchor.kind === "markdown" && item.anchor.sourceId === activeId && activeMarkdown !== undefined) {
        const liveRect = item.anchor.range.startContainer.isConnected ? item.anchor.range.getBoundingClientRect() : undefined;
        rect = liveRect?.width && liveRect.height ? liveRect : markdownAnchorRect(scroll, activeMarkdown, item.anchor.sourceRange);
      }
      if (!rect || !rect.width || !rect.height) return;
      if (rect.right <= viewport.left || rect.left >= viewport.right || rect.bottom <= viewport.top || rect.top >= viewport.bottom) return;
      markers.push({ id: item.id,
        rawTop: Math.max(0, Math.min(body.height - 29, rect.top - body.top + rect.height / 2 - 14.5)) });
    });
    const groups: { ids: string[]; sum: number; lastTop: number }[] = [];
    for (const marker of markers.sort((a, b) => a.rawTop - b.rawTop)) {
      const previous = groups.at(-1);
      if (previous && marker.rawTop - previous.lastTop < 29) {
        previous.ids.push(marker.id);
        previous.sum += marker.rawTop;
        previous.lastTop = marker.rawTop;
      } else {
        groups.push({ ids: [marker.id], sum: marker.rawTop, lastTop: marker.rawTop });
      }
    }
    const maxTop = Math.max(0, body.height - 29);
    return groups.map((group) => {
      const top = Math.max(0, Math.min(maxTop, group.sum / group.ids.length));
      return { key: group.ids.join("|"), ids: group.ids, number: group.ids.length, top };
    });
  }, [activeFormat, activeId, activeMarkdown, anchorLayoutVersion, annotations, overviewSourceId]);

  const activeAnnotationGroup = annotationMarkers.find((group) => group.key === openAnnotationGroup);
  useEffect(() => {
    if (openAnnotationGroup && !activeAnnotationGroup) setOpenAnnotationGroup(undefined);
  }, [activeAnnotationGroup, openAnnotationGroup]);
  useEffect(() => {
    if (!openAnnotationGroup) return;
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpenAnnotationGroup(undefined);
    };
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [openAnnotationGroup]);

  const repositionAnnotation = useCallback((id: string, position: AnnotationPosition) => {
    setAnnotations((current) => current.map((item) => item.id === id ? { ...item, position } : item));
  }, []);
  const closeAnnotation = useCallback((id: string) => {
    setAnnotations((current) => current.map((item) => item.id === id ? { ...item, open: false } : item));
  }, []);
  const raiseAnnotation = useCallback((id: string) => {
    const zIndex = ++annotationZ.current;
    setAnnotations((current) => current.map((item) => item.id === id ? { ...item, zIndex } : item));
  }, []);
  const openAnnotation = useCallback((id: string) => {
    if (retiringAnnotationIds.current.has(id)) return;
    const zIndex = ++annotationZ.current;
    setOpenAnnotationGroup(undefined);
    setAnnotations((current) => current.map((item) => item.id === id ? { ...item, open: true, zIndex } : item));
  }, []);
  const deleteAnnotation = useCallback(async (id: string) => {
    if (deletingAnnotationId || acrExportState) return;
    const currentAnnotations = annotationSessionsRef.current;
    const item = currentAnnotations.find((annotation) => annotation.id === id);
    if (!item) { setConfirmAnnotationDeletion(undefined); return; }
    const descendants = annotationTree(currentAnnotations, [item]).filter((annotation) => annotation.id !== id);
    const removedIds = new Set([id, ...descendants.map((annotation) => annotation.id)]);
    retiringAnnotationIds.current = new Set([...retiringAnnotationIds.current, ...removedIds]);
    setDeletingAnnotationId(id);
    setAnnotationDeleteError("");
    try {
      const sessionId = item.clientSessionId ?? item.id;
      await deleteChatKitSession(chatkitConnection, sessionId, item.threadId ?? undefined);
      setAnnotations((current) => current.filter((annotation) => !removedIds.has(annotation.id)));
      const cleanupFailures: PendingAnnotationCleanup[] = [];
      for (const descendant of descendants) {
        const descendantSessionId = descendant.clientSessionId ?? descendant.id;
        try { await deleteChatKitSession(chatkitConnection, descendantSessionId, descendant.threadId ?? undefined); }
        catch { cleanupFailures.push({ sessionId: descendantSessionId, threadId: descendant.threadId ?? undefined }); }
      }
      if (cleanupFailures.length) setPendingAnnotationCleanup((current) => [...current, ...cleanupFailures]);
      setOpenAnnotationGroup(undefined);
      setConfirmAnnotationDeletion(undefined);
    } catch (error) {
      setAnnotationDeleteError(errorMessage(error));
    } finally {
      const remaining = new Set(retiringAnnotationIds.current);
      removedIds.forEach((annotationId) => remaining.delete(annotationId));
      retiringAnnotationIds.current = remaining;
      setDeletingAnnotationId(undefined);
    }
  }, [acrExportState, chatkitConnection, deletingAnnotationId]);
  const refreshAnnotationAnchors = useCallback(() => setAnchorLayoutVersion((version) => version + 1), []);
  useEffect(() => {
    if (activeFormat !== "markdown") return;
    const article = layout.current?.querySelector<HTMLElement>(".markdown-source-content");
    if (!article) return;
    const observer = new ResizeObserver(refreshAnnotationAnchors);
    observer.observe(article);
    refreshAnnotationAnchors();
    return () => observer.disconnect();
  }, [activeFormat, activeId, activeMarkdown, refreshAnnotationAnchors]);
  const handoffAnnotation = useCallback((id: string, handoff: ExplanationHandoff) => {
    if (retiringAnnotationIds.current.has(id)) return;
    const item = annotationSessionsRef.current.find((annotation) => annotation.id === id);
    if (!item || (sourceAnchorId(item.anchor) && removingSourceId.current === sourceAnchorId(item.anchor))) return;
    const replacement: AnnotationSession = { ...item, id: crypto.randomUUID(), clientSessionId: undefined, restoreThread: false, position: { ...item.position }, open: true,
      zIndex: ++annotationZ.current, threadId: null, title: "", autoSend: handoff };
    setAnnotations((current) => [...current.map((annotation) => annotation.id === id ? { ...annotation, open: false } : annotation), replacement]);
  }, []);
  const updateAnnotationThread = useCallback((id: string, _tabKey: string, threadId: string | null) => {
    setAnnotations((current) => current.map((item) => item.id === id ? {
      ...item, threadId, title: threadId ? item.title : "", autoSend: threadId ? undefined : item.autoSend,
    } : item));
  }, []);
  const updateAnnotationThreads = useCallback((id: string, _tabKey: string, threadId: string, threads: ChatThreadSummary[]) => {
    const title = threads.find((thread) => thread.id === threadId)?.title?.trim();
    if (!title) return;
    setAnnotations((current) => current.map((item) => item.id === id && item.threadId === threadId ? { ...item, title } : item));
  }, []);

  function resize(event: PointerEvent<HTMLDivElement>) {
    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
    const bounds = layout.current?.getBoundingClientRect();
    if (bounds) {
      setSplit(clamp(((event.clientX - bounds.left - 4.5) / (bounds.width - 9)) * 100));
      setAnchorLayoutVersion((version) => version + 1);
    }
  }

  return <main className="reader" hidden={hidden}>
    <header className="topbar">
      <button className="reader-brand" onClick={() => { setMenuOpen(false); openSettings(); }} aria-label="OpenRead 设置" title="设置">
        <span className="reader-brand-mark" aria-hidden="true">
          <img className="brand-mark-light" src={new URL("./assets/openread-logo.png", import.meta.url).href} alt="" />
          <img className="brand-mark-dark" src={new URL("./assets/openread-logo-dark.png", import.meta.url).href} alt="" />
        </span>
        <strong>OpenRead</strong>
      </button>
      <div ref={menu} className="file-menu">
        <button className="quiet" aria-expanded={menuOpen} onClick={() => setMenuOpen(!menuOpen)}>文件</button>
        {menuOpen && <div className="popover">
          <button onClick={openAcr} disabled={busy || !!initializingSourceId || !!acrExportState}>打开 ACR…</button>
          <button onClick={importFiles} disabled={busy || !!initializingSourceId || !!acrExportState}>导入 PDF 或 Markdown…</button>
          <button onClick={exportAcr} disabled={!canExportAcr || busy || !!initializingSourceId || !!deletingExplanationKey || !!deletingAnnotationId || retryingAnnotationCleanup || !!acrExportState}>导出 ACR…</button>
        </div>}
      </div>
      {acrExportState && <span className="acr-export-status" role="status" aria-live="polite">
        {acrExportState === "waiting" ? <>等待对话生成结束… <button className="quiet" onClick={() => setAcrExportState(undefined)}>取消</button></> : "正在导出 ACR…"}
      </span>}
    </header>
    <div className="reader-body" ref={readerBody} onPointerDownCapture={(event) => {
      const target = event.target;
      if (target instanceof Element && !target.closest(".annotation-group-popover, .annotation-marker")) setOpenAnnotationGroup(undefined);
      if (target instanceof Element && !target.closest(".pdf-scroll, .markdown-source-scroll, .selection-action")) setPendingTextSelection(undefined);
    }}>
      <aside className="annotation-gutter" aria-label="批注标记">
        {annotationMarkers.map((marker) => {
          const label = marker.number === 1 ? "打开批注" : `查看 ${marker.number} 条批注`;
          return <button key={marker.key} className="annotation-marker" style={{ top: marker.top }}
            aria-label={label} title={label} aria-expanded={marker.ids.length > 1 && openAnnotationGroup === marker.key}
            onClick={() => marker.ids.length === 1
              ? openAnnotation(marker.ids[0])
              : setOpenAnnotationGroup((current) => current === marker.key ? undefined : marker.key)}>
            <span className="annotation-marker-number">{marker.number}</span>
          </button>;
        })}
      </aside>
      {activeAnnotationGroup && <div className="annotation-group-popover" role="dialog" aria-label={`${activeAnnotationGroup.ids.length} 条批注讨论`}
        style={{ zIndex: annotationZ.current + 1, left: Math.max(8, Math.min(50, bodySize.width - 290)), top: Math.max(8, Math.min(bodySize.height - 240, activeAnnotationGroup.top - 8)) }}>
        <div className="annotation-group-heading">
          <strong>{activeAnnotationGroup.ids.length} 条讨论</strong>
          <button className="quiet" aria-label="关闭讨论列表" onClick={() => setOpenAnnotationGroup(undefined)}>×</button>
        </div>
        <div className="annotation-group-items">
          {activeAnnotationGroup.ids.map((id) => {
            const item = annotations.find((annotation) => annotation.id === id);
            if (!item) return null;
            return <button key={id} className="annotation-group-item" onClick={() => openAnnotation(id)}>
              <span className="annotation-group-copy">
                {item.title && <strong>{item.title}</strong>}
                <span>{item.anchor.quote}</span>
              </span>
              <small>{item.anchor.label}</small>
            </button>;
          })}
        </div>
      </div>}
      <div className="reader-layout" ref={layout} style={{ gridTemplateColumns: `minmax(0, ${split}fr) 9px minmax(0, ${100 - split}fr)` }}>
      <section className="pane" aria-label="Source">
        <div className="pane-heading"><svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 2.5h7l3.5 3.5v11.5H5zM12 2.5V6h3.5M7.5 9h6M7.5 12h6" /></svg><strong>Source</strong></div>
        <div className="tabbar">
          <div className="tabs" aria-label="Source 文件">
            {sources.map((source) => <div key={source.id} className="source-tab" data-source-id={source.id} data-active={source.id === activeId}>
              <button className="tab" aria-pressed={source.id === activeId} disabled={!!initializingSourceId && initializingSourceId !== source.id}
                title={source.name} onClick={() => setActiveId(source.id)}>{source.name}</button>
              <button className="quiet tab-trash" onClick={() => setConfirmRemoval(source.id)} disabled={busy || !!initializingSourceId || !!acrExportState}
                title={`移除「${source.name}」`} aria-label={`移除「${source.name}」`}>
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
                  <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
                </svg>
              </button>
            </div>)}
          </div>
          <button className="quiet add" onClick={importFiles} disabled={busy || !!initializingSourceId || !!acrExportState} title="导入 PDF 或 Markdown" aria-label="导入 PDF 或 Markdown">＋</button>
        </div>
        {errors.length > 0 && <ul className="source-errors error" role="alert">
          {errors.map((error, index) => <li key={index}>{error}</li>)}
        </ul>}
        {pendingAnnotationCleanup.length > 0 && <div className="annotation-cleanup-notice" role="alert">
          <span>文档已移除，{pendingAnnotationCleanup.length} 条批注对话暂未清理。</span>
          <button disabled={retryingAnnotationCleanup || busy || !!acrExportState} onClick={() => void retryAnnotationCleanup()}>
            {retryingAnnotationCleanup ? "正在重试…" : "重试清理"}
          </button>
        </div>}
        {active && activeFormat === "markdown" ? <div className="markdown-source-scroll">
          {activeMarkdown !== undefined ? <article className="source-overview-content markdown-source-content markdown-source" data-source-id={active.id}>
            <MarkdownRenderer markdown={activeMarkdown} onOpenExternal={openMarkdownLink}
              onTextSelection={(selection) => {
                const browserSelection = window.getSelection();
                if (!selection || !browserSelection?.rangeCount) {
                  setPendingTextSelection(undefined);
                  return;
                }
                setPendingTextSelection({ kind: "markdown", sourceId: active.id, selection,
                  range: browserSelection.getRangeAt(0).cloneRange() });
              }} />
          </article> : markdownErrors[active.id]
            ? <p className="markdown-source-error error" role="alert">{markdownErrors[active.id]}</p>
            : <p className="markdown-source-loading" role="status">{readingMarkdownId === active.id ? "正在读取 Markdown…" : "正在准备 Markdown…"}</p>}
        </div> : active ? <>
          <div className="pdf-viewer-shell" hidden={overviewSourceId === active.id}>
            <PdfViewer key={active.id} sourceId={active.id} name={active.name} state={activeViewState ?? { page: 1, zoom: 1, fitWidth: 0 }}
              annotationMarks={annotationMarks}
              onState={(state) => {
                setPdfViewStates((current) => ({ ...current, [active.id]: state }));
                setPendingTextSelection(undefined);
                refreshAnnotationAnchors();
              }}
              onTextSelection={(selection) => setPendingTextSelection(selection ? { kind: "pdf", selection } : undefined)}
              onPageGeometryChange={refreshAnnotationAnchors}
              citationJump={citationJump} onCitationJumped={clearCitationJump}
              initialization={{
                hasOverview: !!activeOverview,
                busy: initializingSourceId === active.id,
                progress: initProgress?.sourceId === active.id ? initProgress : undefined,
                error: activeInitError,
                disabled: busy || !!acrExportState || !parserReady || chatModelsLoading || !defaultModel || (!!initializingSourceId && initializingSourceId !== active.id),
                initialize: () => void initializeSource(active),
                viewOverview: () => setOverviewSourceId(active.id),
                cancel: () => void cancelInitialization(active.id),
              }} />
          </div>
          {overviewSourceId === active.id && activeOverview && <SourceOverview name={active.name}
            {...activeOverview} onBack={() => setOverviewSourceId(undefined)} />}
        </> :
          <button className="source-empty" onClick={importFiles} disabled={busy || !!initializingSourceId}>
            <span aria-hidden="true">＋</span><strong>{busy ? "正在导入…" : "导入文档"}</strong>
          <small>点击此处或上方的 ＋ 选择 PDF 或 Markdown</small>
          </button>}
        {active && activeFormat === "pdf" && parserError && <p className="pdf-error error" role="alert">{parserError}</p>}
      </section>
      <div className="splitter" role="separator" aria-label="调整两栏宽度" aria-orientation="vertical"
        aria-valuemin={30} aria-valuemax={70} aria-valuenow={Math.round(split)} tabIndex={0}
        onPointerDown={(event) => { if (event.button === 0) event.currentTarget.setPointerCapture(event.pointerId); }}
        onPointerMove={resize} onKeyDown={(event) => {
          if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
            event.preventDefault();
            setSplit(clamp(split + (event.key === "ArrowRight" ? 3 : -3)));
          }
        }} />
      <section className="pane" aria-label="Explanation">
        <div className="pane-heading"><svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 4.5h14v10H9l-4 3v-3H3zM6.5 8h.01M10 8h.01M13.5 8h.01" /></svg><strong>Explanation</strong></div>
        <div className="tabbar">
          <div className="tabs" aria-label="Explanation 对话">
            {explanationTabs.map((tab) => <div key={tab.key} className="source-tab" data-active={tab.key === activeExplanationTabKey}>
              <button className="tab" aria-pressed={tab.key === activeExplanationTabKey} title={tab.title}
                disabled={deletingExplanationKey === tab.key}
                onClick={() => selectExplanationTab(tab.key)}>{tab.title}</button>
              <button className="quiet tab-trash" onClick={() => setConfirmExplanationRemoval(tab.key)}
                disabled={!!deletingExplanationKey || !!acrExportState} title={`删除「${tab.title}」`}
                aria-label={`删除 Explanation 对话「${tab.title}」`}>
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
                  <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
                </svg>
              </button>
            </div>)}
          </div>
          <button className="quiet add" onClick={() => createExplanationTab()} disabled={!!acrExportState} title="新建 Explanation 对话" aria-label="新建 Explanation 对话">＋</button>
        </div>
        {explanationDeleteError && <p className="error explanation-delete-error" role="alert">{explanationDeleteError}</p>}
        {chatStarted && chatkitConnection ? <div className="chat-container">
          <div className="explanation-chat-sessions">
            {explanationTabs.map((tab) => <div key={tab.key} className="explanation-chat-session" hidden={tab.key !== activeExplanationTabKey}>
              <ChatSession connection={chatkitConnection} models={chatModels} defaultPreferenceKey={defaultModel?.preferenceKey}
                modelSource={modelSource} reasoningEffort={chatReasoningEffort} onReasoningEffortChange={setChatReasoningEffort}
                theme={theme} tabKey={tab.key} annotationMarks={chatMarksFor({ kind: "explanation", id: tab.key })}
                initialThread={tab.initialThread} autoSend={tab.autoSend} onCitationClick={openCitation}
                onCreateAnnotation={(selection) => createChatAnnotation({ kind: "explanation", id: tab.key }, selection)}
                onOpenAnnotation={openAnnotation}
                onHandoff={createExplanationTab} onRetryHandoff={createExplanationTab}
                onThreadIdChange={updateExplanationThreadId} onThreadsChange={updateExplanationThreads}
                onGenerationChange={onGenerationChange} inputLocked={!!acrExportState}
                allowOfferResolution={acrExportState === "waiting"} />
            </div>)}
          </div>
          {(chatModelsLoading || connectionError || chatModelsError || chatModels.length === 0) && <div className="chat-status-banner" role={connectionError || chatModelsError ? "alert" : "status"}>
            {connectionError || chatModelsError ? <>
              <span>{connectionError || chatModelsError}</span>
              <button onClick={() => { setChatkitRetry((current) => current + 1); void reloadModelCatalog(modelSource); }}>重试</button>
            </> : chatModelsLoading ? <span>正在更新可用模型…</span> : <>
              <span>当前没有可用模型。请检查 API 服务商或 ChatGPT 账号设置。</span>
              <button onClick={openSettings}>打开设置</button>
            </>}
          </div>}
        </div> : chatModelsLoading || (!chatkitConnection && !connectionError) ? <div className="chat-state" role="status">正在准备聊天…</div> :
          connectionError || chatModelsError ? <div className="chat-state" role="alert">
            <p>{connectionError || chatModelsError}</p>
            <button onClick={() => { setChatkitRetry((current) => current + 1); void reloadModelCatalog(modelSource); }}>重试</button>
          </div> : <div className="chat-state">
            <p>当前没有可用模型。请先配置 API 服务商，或连接有额度权限的 ChatGPT 账号。</p>
              <button onClick={openSettings}>打开设置</button>
          </div>}
      </section>
      </div>
      {pendingTextSelection && <button className="selection-action" style={{
        left: Math.max(8, Math.min(bodySize.width - 172, pendingTextSelection.selection.bounds.left - (readerBody.current?.getBoundingClientRect().left ?? 0))),
        top: Math.max(8, pendingTextSelection.selection.bounds.top - (readerBody.current?.getBoundingClientRect().top ?? 0) - 38),
      }} disabled={!chatStarted || !chatkitConnection || chatModels.length === 0 || !!acrExportState}
        onClick={() => {
          if (pendingTextSelection.kind === "pdf") {
            const selection = pendingTextSelection.selection;
            const source = selection.selection;
            const label = `${sources.find((item) => item.id === source.sourceId)?.name ?? "当前 PDF"} · 第 ${source.pageNumber} 页`;
            createAnnotation({ kind: "pdf", selection: source, range: selection.range, quote: source.text, excerpt: selection.excerpt, label }, selection.bounds);
          } else {
            const selection = pendingTextSelection.selection;
            const label = `${sources.find((source) => source.id === pendingTextSelection.sourceId)?.name ?? "当前 Markdown"} · Markdown`;
            createAnnotation({ kind: "markdown", sourceId: pendingTextSelection.sourceId,
              sourceRange: { start: selection.start, end: selection.end }, range: pendingTextSelection.range,
              quote: selection.quote, excerpt: selection.excerpt, label }, selection.bounds);
          }
          setPendingTextSelection(undefined);
        }}>
        向 OpenRead 提问
      </button>}
      {chatStarted && chatkitConnection && annotations.map((item, index) => <AnnotationWindow key={item.id} id={item.id}
        sessionId={item.clientSessionId ?? item.id} initialThread={item.restoreThread ? item.threadId : null}
        number={index + 1} quote={item.anchor.quote} anchorLabel={item.anchor.label} position={item.position} bounds={bodySize} open={item.open}
        annotationContext={item.anchor.kind === "pdf"
          ? { kind: "source", source_id: item.anchor.selection.sourceId, page_number: item.anchor.selection.pageNumber, excerpt: item.anchor.excerpt }
          : item.anchor.kind === "markdown"
            ? { kind: "markdown", source_id: item.anchor.sourceId, source_range: item.anchor.sourceRange }
            : { kind: "thread", parent_thread_id: item.anchor.parentThreadId, excerpt: item.anchor.excerpt }}
        zIndex={item.zIndex} onFocus={raiseAnnotation}
        connection={chatkitConnection} models={chatModels} defaultPreferenceKey={defaultModel?.preferenceKey}
        modelSource={modelSource} reasoningEffort={chatReasoningEffort} onReasoningEffortChange={setChatReasoningEffort} theme={theme}
        annotationMarks={chatMarksFor({ kind: "annotation", id: item.id })}
        onCreateAnnotation={(selection) => createChatAnnotation({ kind: "annotation", id: item.id }, selection)}
        onOpenAnnotation={openAnnotation}
        autoSend={item.autoSend} onPositionChange={repositionAnnotation} onClose={closeAnnotation}
        onDelete={(id) => { setAnnotationDeleteError(""); setConfirmAnnotationDeletion(id); }}
        onHandoff={handoffAnnotation} onRetryHandoff={handoffAnnotation}
        onThreadIdChange={updateAnnotationThread}
        onThreadsChange={updateAnnotationThreads} onGenerationChange={onGenerationChange}
        inputLocked={!!acrExportState} allowOfferResolution={acrExportState === "waiting"} onCitationClick={openCitation} />)}
    </div>
    {confirmRemoval && pendingRemoval && <Confirm message={`移除「${pendingRemoval.name}」？原文件会保留。`}
      action="移除" cancel={() => setConfirmRemoval(undefined)} confirm={() => void removeSource(confirmRemoval)} />}
    {confirmExplanationRemoval && <Confirm
      message="删除后无法找回该对话以及相关的批注，确定要删除吗？"
      action="删除" cancel={() => setConfirmExplanationRemoval(undefined)}
      confirm={() => void removeExplanationThread(confirmExplanationRemoval)} />}
    {confirmAnnotationDeletion && <Confirm
      message="删除后将移除原文标记和这段批注讨论，无法恢复。确定删除吗？"
      action={deletingAnnotationId === confirmAnnotationDeletion ? "正在删除…" : "删除批注"}
      busy={deletingAnnotationId === confirmAnnotationDeletion} error={annotationDeleteError}
      cancel={() => { setConfirmAnnotationDeletion(undefined); setAnnotationDeleteError(""); }}
      confirm={() => void deleteAnnotation(confirmAnnotationDeletion)} />}
    {initializationPrompt && <Confirm className="source-initial-prompt"
      message="如果不进行 Source 初始化，可能影响 Explanation 的体验。是否对本次导入的所有 Source 进行初始化？"
      action="是" cancelLabel="否" cancel={() => setInitializationPrompt(undefined)}
      confirm={() => void initializeImported(initializationPrompt)} />}
  </main>;
}
