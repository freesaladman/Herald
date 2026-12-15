import { useCallback, useEffect, useRef, useState } from "react";
import { OpenWindowIcon } from "../OpenWindowIcon";
import {
  activateRecord,
  ApiError,
  explainHooks,
  listHookRuns,
  previewRunNow,
  runHookNow,
  type Event,
  type HookExplain,
  type HookRun,
  type HookRunRecord,
} from "../api";

function message(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : String(e);
}

function localTime(utc: string | null): string {
  if (!utc) return "";
  const d = new Date(utc);
  return Number.isNaN(d.getTime()) ? utc : d.toLocaleString();
}

function RunLine({ run }: { run: HookRun }) {
  return (
    <div className="detail-run">
      <div>
        {`${run.hook} | ${localTime(run.startedUtc)} | exit ${run.exitCode ?? "none"}`}
      </div>
      {run.error && <div className="detail-error">{run.error}</div>}
      {run.stderrTail && <pre className="detail-pre">{run.stderrTail}</pre>}
    </div>
  );
}

function Confirm({
  preview,
  running,
  onRun,
  onCancel,
}: {
  preview: HookExplain;
  running: boolean;
  onRun: () => void;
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
      <div id="run-now-title">{`Run hook ${preview.hook} now`}</div>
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
            disabled={running}
            onClick={onRun}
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

const RUN_PAGE = 20;

// Keyed by event id so state resets on selection change.
export function EventDetail({
  event,
  onClose,
}: {
  event: Event;
  onClose: () => void;
}) {
  return <EventDetailBody key={event.id} event={event} onClose={onClose} />;
}

function EventDetailBody({
  event,
  onClose,
}: {
  event: Event;
  onClose: () => void;
}) {
  const [runs, setRuns] = useState<HookRunRecord[]>([]);
  const [moreRuns, setMoreRuns] = useState(false);
  const [explain, setExplain] = useState<HookExplain[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<HookExplain | null>(null);
  const [running, setRunning] = useState<string | null>(null);
  const [result, setResult] = useState<HookRun | null>(null);
  const [runError, setRunError] = useState<string | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const openerRef = useRef<HTMLButtonElement | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const refreshRuns = useCallback(async (id: string) => {
    try {
      const r = (await listHookRuns({ eventId: id, limit: RUN_PAGE })) ?? [];
      if (alive.current) {
        setRuns(r);
        setMoreRuns(r.length >= RUN_PAGE);
      }
    } catch (e) {
      if (alive.current) setError(message(e));
    }
  }, []);

  useEffect(() => {
    const id = event.id;
    listHookRuns({ eventId: id, limit: RUN_PAGE })
      .then((r) => {
        if (!alive.current) return;
        setRuns(r ?? []);
        setMoreRuns((r ?? []).length >= RUN_PAGE);
      })
      .catch((e) => alive.current && setError(message(e)));
    explainHooks(id)
      .then((x) => alive.current && setExplain(x ?? []))
      .catch((e) => alive.current && setError(message(e)));
  }, [event.id]);

  // The opener is disabled while the dialog is up, so refocus once it closes.
  useEffect(() => {
    if (confirm === null && !running) openerRef.current?.focus();
  }, [confirm, running]);

  const loadMoreRuns = async () => {
    const id = event.id;
    try {
      const r =
        (await listHookRuns({
          eventId: id,
          beforeId: runs[runs.length - 1]?.id ?? null,
          limit: RUN_PAGE,
        })) ?? [];
      if (!alive.current) return;
      setRuns((prev) => [...prev, ...r]);
      setMoreRuns(r.length >= RUN_PAGE);
    } catch (e) {
      if (alive.current) setError(message(e));
    }
  };

  const open = () => {
    activateRecord(event.id).catch((e) => setError(message(e)));
  };

  const preview = async (name: string, opener: HTMLButtonElement) => {
    const id = event.id;
    openerRef.current = opener;
    setRunError(null);
    setResult(null);
    setPreviewing(true);
    try {
      const p = await previewRunNow(name, id);
      if (alive.current) setConfirm(p);
    } catch (e) {
      if (alive.current) setRunError(message(e));
    } finally {
      if (alive.current) setPreviewing(false);
    }
  };

  const run = async () => {
    if (!confirm) return;
    const id = event.id;
    const name = confirm.hook;
    setRunning(name);
    try {
      const r = await runHookNow(name, id);
      if (!alive.current) return;
      setConfirm(null);
      setResult(r);
      await refreshRuns(id);
    } catch (e) {
      if (alive.current) {
        setConfirm(null);
        setRunError(message(e));
      }
    } finally {
      if (alive.current) setRunning(null);
    }
  };

  const fields: Array<[string, string]> = [
    ["type", event.type],
    ["title", event.title],
    ["occurred", localTime(event.occurredUtc)],
    ["detected", localTime(event.detectedUtc)],
    ["connection", event.connection.id],
    ["severity", event.severity],
    ["level", event.level],
    ["actor", event.actor?.displayName ?? ""],
    ["subject", event.subjectKey],
    ["id", event.id],
  ];

  return (
    <div className="event-detail">
      <div className="detail-header">
        {event.url ? (
          <button
            type="button"
            className="link detail-title detail-title-link"
            title="Opens the record, marks it viewed and fires record.activated hooks"
            onClick={open}
          >
            <span className="detail-title-text">{event.title}</span>
            <OpenWindowIcon />
          </button>
        ) : (
          <span className="detail-title" title={event.title}>
            {event.title}
          </span>
        )}
        <button
          type="button"
          className="btn btn-ghost btn-muted"
          aria-label="Close detail"
          onClick={onClose}
        >
          [x]
        </button>
      </div>
      <div className="detail-body">
        {error && (
          <div className="detail-error" role="alert">
            {error}
          </div>
        )}
        <dl className="detail-fields">
          {fields.map(([k, v]) => (
            <div key={k}>
              <dt>{k}</dt>
              <dd>{v}</dd>
            </div>
          ))}
        </dl>

        <h3 className="detail-h">Hooks (dry run)</h3>
        {explain.length === 0 && <div className="muted">no hooks configured</div>}
        {explain.map((x) => (
          <div key={x.hook} className="detail-hook">
            <div>
              {`${x.hook} | ${x.enabled ? "enabled" : "disabled"} | ${
                x.matched ? "matched" : "not matched"
              }`}
            </div>
            {x.reason && <div className="muted">{x.reason}</div>}
            {x.argv && <pre className="detail-pre">{x.argv.join("\n")}</pre>}
            {x.openUrl && <pre className="detail-pre">{x.openUrl}</pre>}
            {x.error && <div className="detail-error">{x.error}</div>}
            <button
              type="button"
              className="btn btn-ghost"
              disabled={running !== null || previewing || confirm !== null}
              onClick={(e) => void preview(x.hook, e.currentTarget)}
            >
              {`Run now ${x.hook}`}
            </button>
          </div>
        ))}
        {confirm && (
          <Confirm
            preview={confirm}
            running={running !== null}
            onRun={() => void run()}
            onCancel={() => setConfirm(null)}
          />
        )}
        {runError && (
          <div className="detail-error" role="alert">
            {runError}
          </div>
        )}
        {result && (
          <div className="detail-result" aria-label="Run result">
            <RunLine run={result} />
          </div>
        )}

        <h3 className="detail-h">Hook runs</h3>
        {runs.length === 0 && <div className="muted">no runs</div>}
        {runs.map((r) => (
          <RunLine key={r.id} run={r} />
        ))}
        {moreRuns && (
          <button type="button" className="btn btn-ghost" onClick={() => void loadMoreRuns()}>
            Load more
          </button>
        )}

        <h3 className="detail-h">Raw JSON</h3>
        <pre className="detail-pre">{JSON.stringify(event, null, 2)}</pre>
      </div>
    </div>
  );
}
