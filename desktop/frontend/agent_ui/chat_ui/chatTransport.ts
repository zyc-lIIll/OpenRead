import type { ModelSource, ReasoningEffort } from "../../app_ui/models";
import type { ChatConnection, ExplanationHandoff } from "./chatTypes";

export type ChatEvent = Record<string, unknown>;

function responseError(value: unknown) {
  if (value && typeof value === "object") {
    const error = (value as { error?: unknown }).error;
    if (error && typeof error === "object" && typeof (error as { message?: unknown }).message === "string") {
      return (error as { message: string }).message;
    }
  }
  return "聊天服务暂不可用，请重试。";
}

function headers(connection: ChatConnection, modelSource?: ModelSource, reasoningEffort?: ReasoningEffort) {
  const result = new Headers({
    Authorization: `Bearer ${connection.token}`,
    "Content-Type": "application/json",
  });
  if (modelSource === "chatgpt" && reasoningEffort) {
    result.set("X-OpenRead-Reasoning-Effort", reasoningEffort);
  }
  return result;
}

export async function chatRequest(connection: ChatConnection, request: unknown, options: {
  signal?: AbortSignal;
  modelSource?: ModelSource;
  reasoningEffort?: ReasoningEffort;
} = {}) {
  const response = await fetch(connection.url, {
    method: "POST",
    headers: headers(connection, options.modelSource, options.reasoningEffort),
    body: JSON.stringify(request),
    signal: options.signal,
  });
  if (!response.ok) {
    let value: unknown;
    try { value = await response.json(); } catch {}
    throw new Error(responseError(value));
  }
  return response;
}

export async function* readChatEvents(response: Response, signal?: AbortSignal): AsyncGenerator<ChatEvent> {
  const reader = response.body?.getReader();
  if (!reader) throw new Error("聊天响应流不可用。");
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      if (signal?.aborted) return;
      const { value, done } = await reader.read();
      buffer += decoder.decode(value, { stream: !done });
      buffer = buffer.replace(/\r\n/g, "\n");
      let boundary = buffer.indexOf("\n\n");
      while (boundary >= 0) {
        const frame = buffer.slice(0, boundary);
        buffer = buffer.slice(boundary + 2);
        const data = frame.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5).trimStart()).join("\n");
        if (data) {
          let event: unknown;
          try { event = JSON.parse(data); } catch { throw new Error("聊天响应格式无效。"); }
          if (event && typeof event === "object") yield event as ChatEvent;
        }
        boundary = buffer.indexOf("\n\n");
      }
      if (done) break;
    }
    const tail = buffer.trim();
    if (tail.startsWith("data:")) {
      const event = JSON.parse(tail.slice(5).trimStart()) as unknown;
      if (event && typeof event === "object") yield event as ChatEvent;
    }
  } finally {
    if (!signal?.aborted) void reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}

export function userInput(text: string, model: string) {
  return {
    content: [{ type: "input_text", text }],
    attachments: [],
    inference_options: { model, tool_choice: null },
  };
}

export function handoffAction(threadId: string, offerId: string, accepted: boolean) {
  return {
    type: "threads.custom_action",
    params: { thread_id: threadId, action: { type: "open_explanation", payload: { offer_id: offerId, accepted } } },
  };
}

export function threadSummary(value: unknown): { id: string; title: string | null }[] {
  if (!value || typeof value !== "object" || !Array.isArray((value as { data?: unknown }).data)) return [];
  return (value as { data: unknown[] }).data.flatMap((item) => {
    if (!item || typeof item !== "object" || typeof (item as { id?: unknown }).id !== "string") return [];
    const thread = item as { id: string; title?: unknown };
    return [{ id: thread.id, title: typeof thread.title === "string" ? thread.title : null }];
  });
}

