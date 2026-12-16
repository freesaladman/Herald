import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { OpenWindowIcon } from "../OpenWindowIcon";
import { RunNowConfirm } from "./RunNowConfirm";
import {
  activateRecord,
  ApiError,
  explainHooks,
  listHooks,
  listHookRuns,
  markViewed,
  queryEvents,
  previewRunNow,
  runHookNow,
  type Event,
  type EventQuery,
  type HookConfig,
  type HookExplain,
  type HookRun,
  type HookRunRecord,
  type SubjectGroup,
} from "../api";

function message(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : String(e);
}

function localTime(utc: string | null): string {
  if (!utc) return "";
  const d = new Date(utc);
  return Number.isNaN(d.getTime()) ? utc : d.toLocaleString();
}

export function RunLine({ run, nullExitFails = false }: { run: HookRun; nullExitFails?: boolean }) {
  // Run-type hooks finish with an exit code, so none and no error means a signal killed it. Action hooks never have one.
  const killed = nullExitFails && !run.error && run.finishedUtc !== null && run.exitCode === null;
  const failed = killed || !!run.error || (run.exitCode !== null && run.exitCode !== 0);
  const state = failed ? "failed" : run.finishedUtc ? "ok" : "started";
  const glyph = state === "ok" ? "\u2713" : state === "failed" ? "\u2717" : "started";
  return (
    <div className="detail-run">
      <div>
        <span
          className={`run-glyph run-glyph-${state}`}
          title={killed ? "killed by signal" : undefined}
        >
          {glyph}
        </span>
        {` ${run.hook} | ${localTime(run.startedUtc)} | exit ${run.exitCode ?? "none"}`}
      </div>
      {run.error && <div className="detail-error">{run.error}</div>}
      {run.stderrTail && <pre className="detail-pre">{run.stderrTail}</pre>}
    </div>
  );
}

function useStoredOpen(key: string): [boolean, () => void] {
  const [open, setOpen] = useState(() => {
    try {
      return localStorage.getItem(key) === "1";
    } catch {
      return false;
    }
  });
  const toggle = () => {
    const next = !open;
    setOpen(next);
    try {
      localStorage.setItem(key, next ? "1" : "0");
    } catch {
      // storage unavailable: state only
    }
  };
  return [open, toggle];
}

function Section({
  storageKey,
  label,
  onCollapse,
  children,
}: {
  storageKey: string;
  label: string;
  onCollapse?: () => void;
  children: ReactNode;
}) {
  const [open, toggle] = useStoredOpen(storageKey);
  return (
    <section className="detail-section">
      <button
        type="button"
        className="detail-section-head"
        aria-expanded={open}
        onClick={() => {
          if (open) onCollapse?.();
          toggle();
        }}
      >
        {`${open ? "v" : ">"} ${label}`}
      </button>
      {open && <div className="detail-section-body">{children}</div>}
    </section>
  );
}

const RUN_PAGE = 20;
const MARK_PAGE = 500;
const MARK_PAGES = 20;

// No connection key in the "all" view: groups there can span connections.
function scoped(connection: string | null, subjectKey: string): EventQuery {
  return connection === null ? { subjectKey } : { connection, subjectKey };
}

// Keyed by event id so state resets on selection change.
export function EventDetail({
  event,
  group = null,
  connection = null,
  onClose,
}: {
  event: Event;
  group?: SubjectGroup | null;
  connection?: string | null;
  onClose: () => void;
}) {
  return <EventDetailBody key={event.id} event={event} group={group} connection={connection} onClose={onClose} />;
}

function EventDetailBody({
  event,
  group,
  connection,
  onClose,
}: {
  event: Event;
  group: SubjectGroup | null;
  connection: string | null;
  onClose: () => void;
}) {
  const [runs, setRuns] = useState<HookRunRecord[]>([]);
  const [moreRuns, setMoreRuns] = useState(false);
  const [explain, setExplain] = useState<HookExplain[]>([]);
  const [hooks, setHooks] = useState<HookConfig[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<HookExplain | null>(null);
  const [running, setRunning] = useState<string | null>(null);
  const [result, setResult] = useState<HookRun | null>(null);
  const [runError, setRunError] = useState<string | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [latest, setLatest] = useState<Event[]>([]);
  const [marked, setMarked] = useState<{ maxSeq: number | undefined; unviewed: number } | null>(
    null,
  );
  const [marking, setMarking] = useState(false);
  const [markMore, setMarkMore] = useState(false);
  const groupSubject = group?.subjectKey ?? null;
  const maxSeq = group?.maxSeq;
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
    listHooks()
      .then((x) => alive.current && setHooks(x ?? []))
      .catch((e) => alive.current && setError(message(e)));
    explainHooks(id)
      .then((x) => alive.current && setExplain(x ?? []))
      .catch((e) => alive.current && setError(message(e)));
  }, [event.id]);

  useEffect(() => {
    if (groupSubject === null) return;
    let cancelled = false;
    queryEvents(scoped(connection, groupSubject), null, 10)
      .then((r) => !cancelled && setLatest(r ?? []))
      .catch((e) => !cancelled && setError(message(e)));
    return () => {
      cancelled = true;
    };
  }, [connection, groupSubject, maxSeq]);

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

  const markGroupViewed = async () => {
    if (groupSubject === null) return;
    setMarking(true);
    setMarkMore(false);
    try {
      let drained = false;
      for (let i = 0; i < MARK_PAGES; i++) {
        const rows =
          (await queryEvents(
            { ...scoped(connection, groupSubject), unviewedOnly: true },
            null,
            MARK_PAGE,
          )) ?? [];
        if (rows.length > 0) await markViewed(rows.map((r) => r.id));
        if (rows.length < MARK_PAGE) {
          drained = true;
          break;
        }
      }
      if (alive.current) {
        if (drained) setMarked({ maxSeq, unviewed: group?.unviewed ?? 0 });
        else setMarkMore(true);
      }
    } catch (e) {
      if (alive.current) setError(message(e));
    } finally {
      if (alive.current) setMarking(false);
    }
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

  // Unknown hook (deleted or not loaded yet) is not assumed to be run-type.
  const isRunHook = (name: string) => {
    const h = hooks.find((x) => x.name === name);
    return h !== undefined && !h.action;
  };

  const activity = group
    ? `${localTime(group.firstUtc)} to ${localTime(group.lastUtc)}`
    : localTime(event.occurredUtc);
  const fields: Array<[string, string]> = [
    ["type", event.type],
    ["from", event.actor?.displayName ?? ""],
    ["activity", activity],
  ];
  const markedCurrent =
    marked !== null && marked.maxSeq === maxSeq && marked.unviewed === group?.unviewed;
  const showMark = group !== null && group.unviewed > 0 && !markedCurrent;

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
        <div className="detail-cols">
          <div className="detail-left">
            <dl className="detail-fields">
              {fields.map(([k, v]) => (
                <div key={k}>
                  <dt>{k}</dt>
                  <dd>{v}</dd>
                </div>
              ))}
            </dl>
            <div className="detail-actions">
              {showMark && (
                <button
                  type="button"
                  className="btn"
                  disabled={marking}
                  onClick={() => void markGroupViewed()}
                >
                  mark viewed
                </button>
              )}
              {showMark && markMore && <span className="detail-note">more remain, click again</span>}
            </div>
          </div>
          <div className="detail-right">
            <h3 className="detail-h">LATEST IN THIS GROUP</h3>
            <ul className="detail-latest" aria-label="Latest in this group">
              {latest.map((l) => (
                <li key={l.id}>
                  <span className="muted">{localTime(l.occurredUtc)}</span>
                  {` ${l.title}`}
                </li>
              ))}
            </ul>
          </div>
        </div>

        <Section storageKey="herald.detail.hookRuns" label="hook runs">
          {runs.length === 0 && <div className="muted">no runs</div>}
          {runs.map((r) => (
            <RunLine key={r.id} run={r} nullExitFails={isRunHook(r.hook)} />
          ))}
          {moreRuns && (
            <button type="button" className="btn btn-ghost" onClick={() => void loadMoreRuns()}>
              Load more
            </button>
          )}
        </Section>

        <Section
          storageKey="herald.detail.dryRun"
          label="dry run"
          onCollapse={() => setConfirm(null)}
        >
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
            <RunNowConfirm
              preview={confirm}
              event={event}
              busy={running !== null}
              onConfirm={() => void run()}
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
              <RunLine run={result} nullExitFails={isRunHook(result.hook)} />
            </div>
          )}
        </Section>

        <Section storageKey="herald.detail.rawJson" label="raw json">
          <pre className="detail-pre">{JSON.stringify(event, null, 2)}</pre>
        </Section>
      </div>
    </div>
  );
}
