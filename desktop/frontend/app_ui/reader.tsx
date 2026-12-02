import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { Channel } from "@tauri-apps/api/core";
import { call, errorMessage } from "./commands";
import { Confirm } from "./confirm";
import { ChatSession, type ChatConnection, type ChatThreadSummary, type ChatTextSelection, type ChatCitationTarget, type ExplanationHandoff } from "../agent_ui/chat_ui/ChatSession";
import type { AnnotationLaunchContext } from "../agent_ui/chat_ui/chatTypes";
import type { ChatAnnotationMark } from "../agent_ui/chat_ui/chatTypes";
import type { Theme } from "./settings";
import type { ChatModelOption, DefaultModels, ModelCatalogState, ModelSource, ReasoningEffort } from "./models";
import { PdfViewer, pdfSelectionClientRect, type PdfAnnotationMark, type PdfTextSelection, type PdfViewState } from "../source/PDF/PdfViewer";
import type { PdfSelection } from "../source/PDF/document";
import { connectPdfParser, releasePdfDocument } from "../source/PDF/document";
import { SourceOverview } from "../source_ui/SourceOverview";
import { AnnotationWindow, type AnnotationPosition } from "../agent_ui/annotation_ui/AnnotationWindow";

type Source = { id: string; name: string };
type ImportResult = { imported: Source[]; errors: string[] };
type InitProgress = { phase: string; currentPage: number; totalPages: number };
type SourceOverviewContent = { markdown: string; citations: { title: string; url: string }[]; notes: string[] };
type InitResult = ({ status: "completed" } & SourceOverviewContent) | { status: "cancelled" };
type CitationJump = { sourceId: string; pageNumber: number };
type ExplanationTab = { key: string; initialThread: string | null; threadId: string | null; title: string; autoSend?: ExplanationHandoff };
type AnnotationOwner = { kind: "explanation" | "annotation"; id: string };
type AnnotationAnchor =
  | { kind: "pdf"; selection: PdfSelection; range: Range; label: string; quote: string; excerpt: string }
  | { kind: "chat"; owner: AnnotationOwner; parentThreadId: string; messageId: string; role: "user" | "assistant"; start: number; end: number; label: string; quote: string; excerpt: string };
type AnnotationSession = { id: string; anchor: AnnotationAnchor; position: AnnotationPosition; open: boolean; zIndex: number; threadId: string | null; title: string; autoSend?: ExplanationHandoff };
type AnnotationMarkerGroup = { key: string; ids: string[]; number: number; top: number };
type PendingAnnotationCleanup = { sessionId: string; threadId?: string };
const clamp = (value: number) => Math.min(70, Math.max(30, value));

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

export function Reader({ hidden, openSettings, modelSource, defaultModels, defaultReasoningEffort, modelCatalog, reloadModelCatalog, theme }: {
  hidden: boolean;
  openSettings: () => void;
  modelSource: ModelSource;
  defaultModels: DefaultModels;
  defaultReasoningEffort: ReasoningEffort;
  modelCatalog: ModelCatalogState;
  reloadModelCatalog: (source: ModelSource) => Promise<void>;
  theme: Theme;
}) {
  const [sources, setSources] = useState<Source[]>([]);
  const [activeId, setActiveId] = useState<string>();
  const [split, setSplit] = useState(50);
  const [menuOpen, setMenuOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirmRemoval, setConfirmRemoval] = useState<string>();
  const [initializationPrompt, setInitializationPrompt] = useState<Source[]>();
  const [errors, setErrors] = useState<string[]>([]);
  const [pdfViewStates, setPdfViewStates] = useState<Record<string, PdfViewState>>({});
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
  const [explanationTabs, setExplanationTabs] = useState<ExplanationTab[]>(() => {
    const tab = { key: crypto.randomUUID(), initialThread: null, threadId: null, title: "新对话" };
    return [tab];
  });
  const [activeExplanationTabKey, setActiveExplanationTabKey] = useState(() => explanationTabs[0].key);
  const [overviews, setOverviews] = useState<Record<string, SourceOverviewContent>>({});
  const [overviewSourceId, setOverviewSourceId] = useState<string>();
  const [citationJump, setCitationJump] = useState<CitationJump>();
  const [initializingSourceId, setInitializingSourceId] = useState<string>();
  const [initProgress, setInitProgress] = useState<(InitProgress & { sourceId: string })>();
  const [initErrors, setInitErrors] = useState<Record<string, string>>({});
  const [pendingTextSelection, setPendingTextSelection] = useState<PdfTextSelection>();
  const [annotations, setAnnotations] = useState<AnnotationSession[]>([]);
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
  const pendingRemoval = sources.find((source) => source.id === confirmRemoval);
  const chatModels = modelCatalog.models;
  const chatModelsLoading = modelCatalog.loading;
  const chatModelsError = modelCatalog.error;
  const defaultModel = chatModels.find((model) => model.preferenceKey === defaultModels[modelSource]) ?? chatModels[0];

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
      if (event.target instanceof Element && event.target.closest(".pdf-scroll")) setPendingTextSelection(undefined);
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
    if (chatkitConnection && chatModels.length > 0) setChatStarted(true);
  }, [chatkitConnection, chatModels]);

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
    if (deletingExplanationKeyRef.current) return;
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
      await deleteChatKitSession(chatkitConnection, key, tab.threadId ?? undefined);
      setAnnotations((current) => current.filter((item) => !dependentIds.has(item.id)));
      const cleanupFailures: PendingAnnotationCleanup[] = [];
      for (const annotation of dependentAnnotations) {
        try { await deleteChatKitSession(chatkitConnection, annotation.id, annotation.threadId ?? undefined); }
        catch { cleanupFailures.push({ sessionId: annotation.id, threadId: annotation.threadId ?? undefined }); }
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

  async function importFiles() {
    setMenuOpen(false);
    if (busy || initializingSourceId) return;
    setBusy(true);
    setErrors([]);
    let imported: Source[] = [];
    try {
      const result = await call<ImportResult>("import_sources");
      imported = result.imported;
      if (imported.length) {
        setSources((current) => [...current, ...imported]);
        setPdfViewStates((current) => Object.fromEntries([...imported.map((source) => [source.id, { page: 1, zoom: 1, fitWidth: 0 } as PdfViewState]), ...Object.entries(current)]));
        setActiveId(imported.at(-1)?.id);
      }
      setErrors(result.errors);
    } catch (err) {
      setErrors([errorMessage(err)]);
    } finally {
      setBusy(false);
      if (imported.length) setInitializationPrompt(imported);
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
    if (!target || busy || initializingSourceId || retryingAnnotationCleanup) return;
    removingSourceId.current = id;
    const currentAnnotations = annotationSessionsRef.current;
    const roots = currentAnnotations.filter((item) => item.anchor.kind === "pdf" && item.anchor.selection.sourceId === id);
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
      setAnnotations((current) => current.filter((item) => !removedAnnotationIds.has(item.id)));
      setPendingTextSelection((current) => current?.selection.sourceId === id ? undefined : current);
      if (overviewSourceId === id) setOverviewSourceId(undefined);
      setActiveId((currentId) => currentId === id ? remaining[Math.min(index, remaining.length - 1)]?.id : currentId);
      const cleanupFailures: PendingAnnotationCleanup[] = [];
      for (const annotation of targetAnnotations) {
        try {
          await deleteChatKitSession(chatkitConnection, annotation.id, annotation.threadId ?? undefined);
        } catch {
          cleanupFailures.push({ sessionId: annotation.id, threadId: annotation.threadId ?? undefined });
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
    if (retryingAnnotationCleanup || !pendingAnnotationCleanup.length) return;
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
    if ((initializingSourceId || busy) && !batchInitialization.current) return false;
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

  const createAnnotation = useCallback((anchor: AnnotationAnchor, bounds: { left: number; top: number; right: number; bottom: number }, autoSend?: ExplanationHandoff) => {
    if (anchor.kind === "pdf" && removingSourceId.current === anchor.selection.sourceId) return;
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
  }, []);

  const createChatAnnotation = useCallback((owner: AnnotationOwner, selection: ChatTextSelection) => {
    if (retiringAnnotationIds.current.has(owner.id)
      || (owner.kind === "explanation" && deletingExplanationKeyRef.current === owner.id)) return;
    const parentThreadId = owner.kind === "explanation"
      ? explanationTabs.find((tab) => tab.key === owner.id)?.threadId
      : annotationSessionsRef.current.find((item) => item.id === owner.id)?.threadId;
    if (!parentThreadId) return;
    const roleLabel = selection.role === "user" ? "用户消息" : "OpenRead 回复";
    const label = `${owner.kind === "explanation" ? "Explanation" : "批注讨论"} · ${roleLabel}`;
    createAnnotation({ kind: "chat", owner, parentThreadId, messageId: selection.messageId, role: selection.role,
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
    const scroll = layout.current?.querySelector<HTMLElement>(".pdf-scroll");
    if (!body || !scroll || !activeId || overviewSourceId === activeId) return [];
    const viewport = scroll.getBoundingClientRect();
    const markers: { id: string; rawTop: number }[] = [];
    annotations.forEach((item) => {
      if (item.open || item.anchor.kind !== "pdf" || item.anchor.selection.sourceId !== activeId) return;
      const liveRect = item.anchor.range.startContainer.isConnected ? item.anchor.range.getBoundingClientRect() : undefined;
      const rect = liveRect?.width && liveRect.height ? liveRect : pdfSelectionClientRect(item.anchor.selection);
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
  }, [activeId, anchorLayoutVersion, annotations, overviewSourceId]);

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
    if (deletingAnnotationId) return;
    const currentAnnotations = annotationSessionsRef.current;
    const item = currentAnnotations.find((annotation) => annotation.id === id);
    if (!item) { setConfirmAnnotationDeletion(undefined); return; }
    const descendants = annotationTree(currentAnnotations, [item]).filter((annotation) => annotation.id !== id);
    const removedIds = new Set([id, ...descendants.map((annotation) => annotation.id)]);
    retiringAnnotationIds.current = new Set([...retiringAnnotationIds.current, ...removedIds]);
    setDeletingAnnotationId(id);
    setAnnotationDeleteError("");
    try {
      await deleteChatKitSession(chatkitConnection, item.id, item.threadId ?? undefined);
      setAnnotations((current) => current.filter((annotation) => !removedIds.has(annotation.id)));
      const cleanupFailures: PendingAnnotationCleanup[] = [];
      for (const descendant of descendants) {
        try { await deleteChatKitSession(chatkitConnection, descendant.id, descendant.threadId ?? undefined); }
        catch { cleanupFailures.push({ sessionId: descendant.id, threadId: descendant.threadId ?? undefined }); }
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
  }, [chatkitConnection, deletingAnnotationId]);
  const refreshAnnotationAnchors = useCallback(() => setAnchorLayoutVersion((version) => version + 1), []);
  const handoffAnnotation = useCallback((id: string, handoff: ExplanationHandoff) => {
    if (retiringAnnotationIds.current.has(id)) return;
    const item = annotationSessionsRef.current.find((annotation) => annotation.id === id);
    if (!item || (item.anchor.kind === "pdf" && removingSourceId.current === item.anchor.selection.sourceId)) return;
    const replacement: AnnotationSession = { ...item, id: crypto.randomUUID(), position: { ...item.position }, open: true,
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
        {menuOpen && <div className="popover"><button onClick={importFiles} disabled={busy || !!initializingSourceId}>导入 PDF…</button></div>}
      </div>
    </header>
    <div className="reader-body" ref={readerBody} onPointerDownCapture={(event) => {
      const target = event.target;
      if (target instanceof Element && !target.closest(".annotation-group-popover, .annotation-marker")) setOpenAnnotationGroup(undefined);
      if (target instanceof Element && !target.closest(".pdf-scroll, .selection-action")) setPendingTextSelection(undefined);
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
              <button className="quiet tab-trash" onClick={() => setConfirmRemoval(source.id)} disabled={busy || !!initializingSourceId}
                title={`移除「${source.name}」`} aria-label={`移除「${source.name}」`}>
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
                  <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
                </svg>
              </button>
            </div>)}
          </div>
          <button className="quiet add" onClick={importFiles} disabled={busy || !!initializingSourceId} title="导入 PDF" aria-label="导入 PDF">＋</button>
        </div>
        {errors.length > 0 && <ul className="source-errors error" role="alert">
          {errors.map((error, index) => <li key={index}>{error}</li>)}
        </ul>}
        {pendingAnnotationCleanup.length > 0 && <div className="annotation-cleanup-notice" role="alert">
          <span>文档已移除，{pendingAnnotationCleanup.length} 条批注对话暂未清理。</span>
          <button disabled={retryingAnnotationCleanup || busy} onClick={() => void retryAnnotationCleanup()}>
            {retryingAnnotationCleanup ? "正在重试…" : "重试清理"}
          </button>
        </div>}
        {active ? <>
          <div className="pdf-viewer-shell" hidden={overviewSourceId === active.id}>
            <PdfViewer key={active.id} sourceId={active.id} name={active.name} state={pdfViewStates[active.id] ?? { page: 1, zoom: 1, fitWidth: 0 }}
              annotationMarks={annotationMarks}
              onState={(state) => {
                setPdfViewStates((current) => ({ ...current, [active.id]: state }));
                setPendingTextSelection(undefined);
                refreshAnnotationAnchors();
              }}
              onTextSelection={setPendingTextSelection}
              onPageGeometryChange={refreshAnnotationAnchors}
              citationJump={citationJump} onCitationJumped={clearCitationJump}
              initialization={{
                hasOverview: !!overviews[active.id],
                busy: initializingSourceId === active.id,
                progress: initProgress?.sourceId === active.id ? initProgress : undefined,
                error: initErrors[active.id] ?? "",
                disabled: busy || !parserReady || chatModelsLoading || !defaultModel || (!!initializingSourceId && initializingSourceId !== active.id),
                initialize: () => void initializeSource(active),
                viewOverview: () => setOverviewSourceId(active.id),
                cancel: () => void cancelInitialization(active.id),
              }} />
          </div>
          {overviewSourceId === active.id && overviews[active.id] && <SourceOverview name={active.name}
            {...overviews[active.id]} onBack={() => setOverviewSourceId(undefined)} />}
        </> :
          <button className="source-empty" onClick={importFiles} disabled={busy || !!initializingSourceId}>
            <span aria-hidden="true">＋</span><strong>{busy ? "正在导入…" : "导入文档"}</strong>
            <small>点击此处或上方的 ＋ 选择 PDF</small>
          </button>}
        {active && parserError && <p className="pdf-error error" role="alert">{parserError}</p>}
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
                disabled={!!deletingExplanationKey} title={`删除「${tab.title}」`}
                aria-label={`删除 Explanation 对话「${tab.title}」`}>
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
                  <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7" />
                </svg>
              </button>
            </div>)}
          </div>
          <button className="quiet add" onClick={() => createExplanationTab()} title="新建 Explanation 对话" aria-label="新建 Explanation 对话">＋</button>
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
                onThreadIdChange={updateExplanationThreadId} onThreadsChange={updateExplanationThreads} />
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
        left: Math.max(8, Math.min(bodySize.width - 172, pendingTextSelection.bounds.left - (readerBody.current?.getBoundingClientRect().left ?? 0))),
        top: Math.max(8, pendingTextSelection.bounds.top - (readerBody.current?.getBoundingClientRect().top ?? 0) - 38),
      }} disabled={!chatStarted || !chatkitConnection || chatModels.length === 0}
        onClick={() => {
          const selection = pendingTextSelection.selection;
          const label = `${sources.find((source) => source.id === selection.sourceId)?.name ?? "当前 PDF"} · 第 ${selection.pageNumber} 页`;
          createAnnotation({ kind: "pdf", selection, range: pendingTextSelection.range, quote: selection.text, excerpt: pendingTextSelection.excerpt, label }, pendingTextSelection.bounds);
          setPendingTextSelection(undefined);
        }}>
        向 OpenRead 提问
      </button>}
      {chatStarted && chatkitConnection && annotations.map((item, index) => <AnnotationWindow key={item.id} id={item.id}
        number={index + 1} quote={item.anchor.quote} anchorLabel={item.anchor.label} position={item.position} bounds={bodySize} open={item.open}
        annotationContext={item.anchor.kind === "pdf"
          ? { kind: "source", source_id: item.anchor.selection.sourceId, page_number: item.anchor.selection.pageNumber, excerpt: item.anchor.excerpt }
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
        onThreadsChange={updateAnnotationThreads} onCitationClick={openCitation} />)}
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
