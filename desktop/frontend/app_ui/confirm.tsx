import { useEffect, useRef } from "react";

export function Confirm({ message, action, cancel, confirm, cancelLabel = "取消", className = "", busy = false, error }: {
  message: string; action: string; cancel: () => void; confirm: () => void; cancelLabel?: string; className?: string; busy?: boolean; error?: string;
}) {
  const dialog = useRef<HTMLDialogElement>(null);

  useEffect(() => { dialog.current?.showModal(); }, []);

  return <dialog ref={dialog} className={`confirm-dialog ${className}`} aria-label={message}
    onCancel={(event) => { event.preventDefault(); if (!busy) cancel(); }}>
    <p>{message}</p>
    {error && <p className="error" role="alert">{error}</p>}
    <div className="row form-actions">
      <button autoFocus disabled={busy} onClick={cancel}>{cancelLabel}</button>
      <button className="primary" disabled={busy} onClick={confirm}>{action}</button>
    </div>
  </dialog>;
}
