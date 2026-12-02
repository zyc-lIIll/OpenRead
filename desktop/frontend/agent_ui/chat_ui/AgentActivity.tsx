import "./chat.css";

export function AgentActivity({ status, text }: { status: string; text: string }) {
  return <div className="chat-activity" role="status" aria-live="polite">
    <span className="chat-activity-dot" aria-hidden="true" />
    <div>
      <span>{status}</span>
      {text && <p>{text}</p>}
    </div>
  </div>;
}
