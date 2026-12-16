import { useEffect, useRef } from "react";
import type { Event, HookExplain } from "../api";

// Shows the exact command a hook would run on a test copy of `event`.
export function RunNowConfirm({
  preview,
  event,
  busy,
  onConfirm,
  onCancel,
}: {
  preview: HookExplain;
  event: Pick<Event, "title">;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    ref.current?.focus();
  }, []);
  return (
    <div
      className="detail-confirm"
      role="dialog"
      aria-labelledby="run-now-title"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onCancel();
        }
      }}
    >
      <div id="run-now-title">{`Run ${preview.hook} on ${event.title}`}</div>
      {preview.error ? (
        <div className="detail-error" role="alert">
          {preview.error}
        </div>
      ) : (
        <>
          <div className="muted">
            Runs on a test copy of this event. Exact command:
          </div>
          {preview.argv && (
            <pre className="detail-pre">{preview.argv.join("\n")}</pre>
          )}
          {preview.openUrl && <pre className="detail-pre">{preview.openUrl}</pre>}
        </>
      )}
      <div className="detail-actions">
        {!preview.error && (
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={onConfirm}
          >
            Run
          </button>
        )}
        <button
          type="button"
          className="btn btn-ghost"
          ref={ref}
          onClick={onCancel}
        >
          {preview.error ? "Close" : "Cancel"}
        </button>
      </div>
    </div>
  );
}
