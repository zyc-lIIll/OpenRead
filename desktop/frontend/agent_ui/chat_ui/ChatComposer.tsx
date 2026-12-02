import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import type { ChatModelOption, ModelSource, ReasoningEffort } from "../../app_ui/models";
import "./chat.css";

export function ChatComposer({ models, defaultPreferenceKey, modelSource, reasoningEffort, onReasoningEffortChange, disabled,
  generating, initialDraft, onSend, onStop }: {
  models: ChatModelOption[];
  defaultPreferenceKey?: string;
  modelSource: ModelSource;
  reasoningEffort: ReasoningEffort;
  onReasoningEffortChange: (effort: ReasoningEffort) => void;
  disabled: boolean;
  generating: boolean;
  initialDraft?: string;
  onSend: (text: string, model: string) => Promise<boolean>;
  onStop: () => void;
}) {
  const defaultModel = useMemo(() => models.find((model) => defaultPreferenceKey
    ? model.preferenceKey === defaultPreferenceKey : false) ?? models[0], [defaultPreferenceKey, models]);
  const [text, setText] = useState(initialDraft ?? "");
  const draftVersion = useRef(0);
  const [model, setModel] = useState("");
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!model || !models.some((item) => item.id === model)) setModel(defaultModel?.id ?? "");
  }, [defaultModel, model, models]);
  async function send() {
    const value = text.trim();
    if (!value || !model || disabled || generating || submitting) return;
    const submittedVersion = draftVersion.current;
    setSubmitting(true);
    try {
      if (await onSend(value, model) && draftVersion.current === submittedVersion) {
        draftVersion.current++;
        setText("");
      }
    } finally {
      setSubmitting(false);
    }
  }

  function keyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      send();
    }
  }

  return <div className="chat-composer">
    <textarea aria-label="向 OpenRead 提问" placeholder="向 OpenRead 提问…" value={text}
      onChange={(event) => { draftVersion.current++; setText(event.currentTarget.value); }} onKeyDown={keyDown} disabled={disabled} rows={2} />
    <div className="chat-composer-tools">
      <label className="chat-model-control">
        <span className="visually-hidden">模型</span>
        <select aria-label="选择模型" value={model} onChange={(event) => setModel(event.currentTarget.value)} disabled={disabled || models.length === 0}>
          {models.map((option) => <option key={option.id} value={option.id}>{option.label}</option>)}
        </select>
      </label>
      {modelSource === "chatgpt" && <label className="chat-reasoning-control">
        <span>思考强度</span>
        <select aria-label="思考强度" value={reasoningEffort} onChange={(event) => onReasoningEffortChange(event.currentTarget.value as ReasoningEffort)}>
          <option value="auto">自动</option><option value="low">低</option><option value="medium">中</option><option value="high">高</option>
        </select>
      </label>}
      <span className="chat-composer-spacer" />
      {generating
        ? <button type="button" className="chat-send chat-stop" onClick={onStop} aria-label="终止回复" title="终止回复">■</button>
        : <button type="button" className="chat-send" onClick={() => void send()} disabled={disabled || submitting || !text.trim() || !model} aria-label="发送" title="发送">↑</button>}
    </div>
  </div>;
}
