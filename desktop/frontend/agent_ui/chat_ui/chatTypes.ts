import type { ChatModelOption, ModelSource, ReasoningEffort } from "../../app_ui/models";
import type { Theme } from "../../app_ui/settings";

export type ChatConnection = { url: string; token: string };
export type ChatThreadSummary = { id: string; title: string | null };
export type ExplanationHandoff = { text: string; model: string };
export type AnnotationLaunchContext =
  | { kind: "source"; source_id: string; page_number: number; excerpt: string }
  | { kind: "markdown"; source_id: string; source_range: { start: number; end: number } }
  | { kind: "thread"; parent_thread_id: string; excerpt: string };
export type ChatCitationTarget =
  | { type: "entity"; id: string; title?: string; description?: string; data?: Record<string, unknown> }
  | { type: "url"; url: string; title?: string };
export type ChatCitation = { index: number; source: ChatCitationTarget };
export type ChatPart = { text: string; citations: ChatCitation[] };
export type ChatMessage = {
  id: string;
  serverId?: string;
  role: "user" | "assistant";
  parts: ChatPart[];
  createdAt?: string;
  pending?: boolean;
};
export type ChatTextSelection = {
  messageId: string;
  serverMessageId?: string;
  role: ChatMessage["role"];
  start: number;
  end: number;
  quote: string;
  excerpt: string;
  bounds: { left: number; top: number; right: number; bottom: number };
};
export type ChatAnnotationMark = {
  id: string;
  messageId: string;
  start: number;
  end: number;
  quote: string;
  title: string;
};

export type ChatSessionProps = {
  connection: ChatConnection;
  models: ChatModelOption[];
  defaultPreferenceKey?: string;
  modelSource: ModelSource;
  reasoningEffort: ReasoningEffort;
  onReasoningEffortChange: (effort: ReasoningEffort) => void;
  theme: Theme;
  tabKey: string;
  initialThread: string | null;
  autoSend?: ExplanationHandoff;
  annotationContext?: AnnotationLaunchContext;
  annotationMarks?: ChatAnnotationMark[];
  onCitationClick: (target: ChatCitationTarget) => void;
  onCreateAnnotation: (selection: ChatTextSelection) => void;
  onOpenAnnotation: (id: string) => void;
  onHandoff: (handoff: ExplanationHandoff) => void;
  onRetryHandoff: (handoff: ExplanationHandoff) => void;
  onThreadIdChange: (tabKey: string, threadId: string | null) => void;
  onThreadsChange: (tabKey: string, threadId: string, threads: ChatThreadSummary[]) => void;
  onGenerationChange: (sessionId: string, generating: boolean) => void;
  inputLocked?: boolean;
  allowOfferResolution?: boolean;
};
