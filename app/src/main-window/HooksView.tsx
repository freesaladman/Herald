import { useCallback, useEffect, useRef, useState } from "react";
import {
  ApiError,
  getEvent,
  lastHookMatch,
  listHookLastRuns,
  listHookRuns,
  listHooks,
  openConfigFile,
  previewRunNow,
  removeHook,
  runHookNow,
  setHookEnabled,
  type ConfigError,
  type Event,
  type HookConfig,
  type HookExplain,
  type HookRun,
  type HookRunRecord,
} from "../api";
import { relativeTime } from "../pane/RecordRow";
import { RunLine } from "./EventDetail";
import { HookEditor } from "./HookEditor";
import { RunNowConfirm } from "./RunNowConfirm";

const PAGE = 20;

function message(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : String(e);
}

function localTime(utc: string | null): string {
  if (!utc) return "";
  const d = new Date(utc);
  return Number.isNaN(d.getTime()) ? utc : d.toLocaleString();
}

function currentOs(): "windows" | "macos" | "linux" {
  const p = navigator.userAgent;
  if (/Windows/i.test(p)) return "windows";
  if (/Mac/i.test(p)) return "macos";
  return "linux";
}

export function hookCommand(h: HookConfig): string {
  if (h.action) return h.action;
  const run = h.run;
  if (!run) return "";
  const argv = run[currentOs()] ?? run.default ?? [];
  return argv.join(" ");
}

function flags(h: HookConfig): string[] {
  const out: string[] = [];
  if (h.catch_up) out.push("catch-up");
  if (h.respect_snooze) out.push("respects snooze");
  if (h.include_test) out.push("test events");
  if (h.detached) out.push("detached");
  return out;
}

function ago(iso: string): string {
  const r = relativeTime(iso);
  if (r === "") return "";
  if (r === "yesterday") return "1d ago";
  return r === "now" ? r : `${r} ago`;
}

function duration(run: HookRunRecord): string {
  if (!run.finishedUtc) return "";
  const ms = Date.parse(run.finishedUtc) - Date.parse(run.startedUtc);
  if (Number.isNaN(ms)) return "";
  return ms < 1000 ? `${Math.max(0, ms)}ms` : `${(ms / 1000).toFixed(1)}s`;
}

type RunState = "ok" | "failed" | "started";

// A run-type hook killed by a signal records no exit code, so null counts as failed there.
function runState(run: HookRunRecord, nullExitFails = false): RunState {
  if (run.error || (run.exitCode !== null && run.exitCode !== 0)) return "failed";
  if (nullExitFails && run.finishedUtc && run.exitCode === null) return "failed";
  return run.finishedUtc ? "ok" : "started";
}

function RunRow({
  run,
  title,
  nullExitFails,
}: {
  run: HookRunRecord;
  title: string;
  nullExitFails: boolean;
}) {
  const [open, setOpen] = useState(false);
  const state = runState(run, nullExitFails);
  const killed = state === "failed" && !run.error && run.exitCode === null;
  const glyph = state === "ok" ? "\u2713" : state === "failed" ? "\u2717" : "started";
  const dur = duration(run);
  return (
    <div className={`run-row run-${state}`}>
      <button
        type="button"
        className="run-line"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="run-when" title={localTime(run.startedUtc)}>
          {ago(run.startedUtc)}
        </span>
        <span
          className={`run-glyph run-glyph-${state}`}
          title={killed ? "killed by signal" : undefined}
        >
          {glyph}
        </span>
        <span className="run-what">{`${run.hook} \u2190 ${title}`}</span>
        {dur && <span className="run-dur">{dur}</span>}
      </button>
      {open && (
        <div className="run-body">
          {run.error && <div className="detail-error">{run.error}</div>}
          {run.stderrTail ? (
            <pre className="detail-pre">{run.stderrTail}</pre>
          ) : (
            <div className="muted">no stderr</div>
          )}
        </div>
      )}
    </div>
  );
}

function Runs({
  hook,
  configErrors,
  writes,
  runHooks,
}: {
  hook: string | null;
  configErrors: ConfigError[];
  writes: number;
  runHooks: ReadonlySet<string>;
}) {
  const [runs, setRuns] = useState<HookRunRecord[]>([]);
  const [more, setMore] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [titles, setTitles] = useState<Record<string, string>>({});
  const gen = useRef(0);
  const asked = useRef(new Set<string>());
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const loadMore = async (beforeId: number | null) => {
    const g = gen.current;
    setLoading(true);
    try {
      const r = (await listHookRuns({ hook, beforeId, limit: PAGE })) ?? [];
      if (!alive.current || gen.current !== g) return;
      setRuns((prev) => [...prev, ...r]);
      setMore(r.length >= PAGE);
    } catch (e) {
      if (alive.current && gen.current === g) setError(message(e));
    } finally {
      if (alive.current && gen.current === g) setLoading(false);
    }
  };

  // Rows from another hook must not linger or be paged from.
  const [shownHook, setShownHook] = useState(hook);
  if (shownHook !== hook) {
    setShownHook(hook);
    setRuns([]);
    setMore(false);
    setLoaded(false);
    setLoading(false);
  }

  useEffect(() => {
    const g = ++gen.current;
    listHookRuns({ hook, beforeId: null, limit: PAGE })
      .then((r) => {
        if (!alive.current || gen.current !== g) return;
        setError(null);
        setLoading(false);
        setRuns(r ?? []);
        setMore((r ?? []).length >= PAGE);
        setLoaded(true);
      })
      .catch((e) => {
        if (!alive.current || gen.current !== g) return;
        setLoading(false);
        setError(message(e));
      });
  }, [hook, configErrors, writes]);

  useEffect(() => {
    for (const r of runs) {
      const id = r.eventId;
      if (asked.current.has(id)) continue;
      asked.current.add(id);
      getEvent(id)
        .then((e) => e?.title || id)
        .catch(() => id)
        .then((t) => {
          if (alive.current) setTitles((p) => ({ ...p, [id]: t }));
        });
    }
  }, [runs]);

  return (
    <div className="hook-runs" aria-label="Runs">
      {error && (
        <div className="detail-error" role="alert">
          {error}
        </div>
      )}
      {loaded && runs.length === 0 && <div className="muted">no runs</div>}
      {runs.map((r) => (
        <RunRow
          key={r.id}
          run={r}
          title={titles[r.eventId] ?? r.eventId}
          nullExitFails={runHooks.has(r.hook)}
        />
      ))}
      {more && (
        <button
          type="button"
          className="btn btn-ghost"
          disabled={loading}
          onClick={() => void loadMore(runs[runs.length - 1]?.id ?? null)}
        >
          Load more
        </button>
      )}
    </div>
  );
}

function DeleteConfirm({
  name,
  busy,
  onDelete,
  onCancel,
}: {
  name: string;
  busy: boolean;
  onDelete: () => void;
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
      aria-labelledby="delete-hook-title"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onCancel();
        }
      }}
    >
      <div id="delete-hook-title">{`Delete hook ${name}`}</div>
      <div className="muted">Removes it from the config file.</div>
      <div className="detail-actions">
        <button type="button" className="btn" disabled={busy} onClick={onDelete}>
          Delete
        </button>
        <button
          type="button"
          className="btn btn-ghost"
          ref={ref}
          onClick={onCancel}
        >
          Cancel
        </button>
      </div>
    </div>
  );
}

// null name = a new hook.
export interface HookEditing {
  name: string | null;
  // Captured on open so a hook that vanishes from the list still saves as an edit.
  original: HookConfig | null;
}

const NO_ERRORS: ConfigError[] = [];
const TEST_WINDOW_HOURS = 168;

// Per-card outcome of the test flow; only one card shows one at a time.
interface TestState {
  name: string;
  info?: string;
  error?: string;
  confirm?: { preview: HookExplain; event: Event };
  result?: HookRun;
}

interface HookStatus {
  kind: "ok" | "failed" | "started" | "never" | "disabled";
  text: string;
  title?: string;
}

function hookStatus(h: HookConfig, last: HookRunRecord | undefined): HookStatus {
  if (!h.enabled) return { kind: "disabled", text: "\u25CB disabled" };
  if (!last) return { kind: "never", text: "\u2013 never ran" };
  const state = runState(last, !h.action);
  const at = state === "started" ? last.startedUtc : (last.finishedUtc ?? last.startedUtc);
  const title = localTime(at);
  if (state === "failed")
    return { kind: "failed", text: `\u2717 failed ${ago(at)}`, title };
  if (state === "started") return { kind: "started", text: `started ${ago(at)}`, title };
  return { kind: "ok", text: `\u2713 ${ago(at)}`, title };
}

// A new configErrors array means the backend reloaded the config; the list reloads with it.
export function HooksView({
  configErrors = NO_ERRORS,
}: {
  configErrors?: ConfigError[];
}) {
  const [hooks, setHooks] = useState<HookConfig[] | null>(null);
  const [lastRuns, setLastRuns] = useState<Record<string, HookRunRecord>>({});
  const [writes, setWrites] = useState(0);
  const [selected, setSelected] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [configError, setConfigError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [editing, setEditing] = useState<HookEditing | null>(null);
  const openerRef = useRef<HTMLButtonElement | null>(null);
  const testOpenerRef = useRef<HTMLButtonElement | null>(null);
  const [test, setTest] = useState<TestState | null>(null);
  const [testing, setTesting] = useState(false);
  const testSeq = useRef(0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const loadLast = useCallback(async () => {
    try {
      const rows = (await listHookLastRuns()) ?? [];
      if (!alive.current) return;
      setLastRuns(Object.fromEntries(rows.map((r) => [r.hook, r])));
    } catch {
      // Status falls back to "never ran"; the hook list has its own error line.
    }
  }, []);

  // Invalidates any in-flight test so a late response cannot land on a reloaded list.
  const resetTest = useCallback(() => {
    testSeq.current += 1;
    setTest(null);
    setTesting(false);
  }, []);

  const reload = useCallback(async () => {
    resetTest();
    try {
      const h = await listHooks();
      if (alive.current) setHooks(h ?? []);
    } catch (e) {
      if (alive.current) setError(message(e));
    }
    await loadLast();
    if (alive.current) setWrites((k) => k + 1);
  }, [loadLast, resetTest]);

  // Content key: unrelated ui-state emits carry a fresh but equal array.
  const errorsKey = JSON.stringify(configErrors);
  useEffect(() => {
    testSeq.current += 1;
  }, [errorsKey]);

  useEffect(() => {
    listHooks()
      .then((h) => alive.current && setHooks(h ?? []))
      .catch((e) => alive.current && setError(message(e)));
    listHookLastRuns()
      .then((rows) => {
        if (alive.current)
          setLastRuns(Object.fromEntries((rows ?? []).map((r) => [r.hook, r])));
      })
      .catch(() => undefined);
  }, [configErrors]);

  // Reset the test when the config errors change (run_hook_now resolves the hook by name at run time).
  const [seenErrors, setSeenErrors] = useState(errorsKey);
  if (seenErrors !== errorsKey) {
    setSeenErrors(errorsKey);
    setTest(null);
    setTesting(false);
  }

  // The opener is gone or disabled while the dialog is up, so refocus once it closes.
  useEffect(() => {
    if (deleting === null) openerRef.current?.focus();
  }, [deleting]);

  const write = async (op: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await op();
    } catch (e) {
      if (alive.current) setError(message(e));
    } finally {
      if (alive.current) setBusy(false);
    }
    await reload();
  };

  const toggle = (h: HookConfig) =>
    write(() => setHookEnabled(h.name, !h.enabled));

  const remove = async () => {
    if (!deleting) return;
    const name = deleting;
    await write(() => removeHook(name));
    if (alive.current) {
      setDeleting(null);
      setSelected((s) => (s === name ? null : s));
    }
  };

  const startTest = async (name: string, opener: HTMLButtonElement) => {
    const seq = ++testSeq.current;
    const live = () => alive.current && testSeq.current === seq;
    testOpenerRef.current = opener;
    setTest({ name });
    setTesting(true);
    try {
      const ev = await lastHookMatch(name, TEST_WINDOW_HOURS);
      if (!live()) return;
      if (!ev) {
        setTest({ name, info: "no matching event in the last 7 days" });
        setTesting(false);
        return;
      }
      const preview = await previewRunNow(name, ev.id);
      if (!live()) return;
      setTest({ name, confirm: { preview, event: ev } });
    } catch (e) {
      if (live()) setTest({ name, error: message(e) });
    } finally {
      if (live()) setTesting(false);
    }
  };

  const confirmTest = async () => {
    if (!test?.confirm) return;
    const { name } = test;
    const ev = test.confirm.event;
    const seq = ++testSeq.current;
    const live = () => alive.current && testSeq.current === seq;
    setTesting(true);
    try {
      const run = await runHookNow(name, ev.id);
      if (live()) setTest({ name, result: run });
    } catch (e) {
      if (live()) setTest({ name, error: message(e) });
    }
    // The run happened even if its display was dropped, so always refresh.
    await loadLast();
    if (alive.current) setWrites((k) => k + 1);
    if (live()) setTesting(false);
  };

  const cancelTest = () => {
    testSeq.current += 1;
    setTest(null);
    setTesting(false);
    testOpenerRef.current?.focus();
  };

  const openConfig = async () => {
    setConfigError(null);
    try {
      await openConfigFile();
    } catch (e) {
      if (alive.current) setConfigError(message(e));
    }
  };

  const list = hooks ?? [];
  const runHooks = new Set(list.filter((h) => !h.action).map((h) => h.name));

  return (
    <div className="hooks-layout">
      <div className="hooks-view">
        <div className="hooks-head">
          <h2 className="page-head">hooks</h2>
          <div className="detail-actions">
            <button
              type="button"
              className="btn"
              aria-label="Add hook"
              disabled={editing !== null}
              onClick={() => setEditing({ name: null, original: null })}
            >
              + add hook
            </button>
            <button type="button" className="btn btn-ghost" onClick={() => void openConfig()}>
              open config
            </button>
          </div>
        </div>
        {configError && (
          <div className="detail-error" role="alert">
            {configError}
          </div>
        )}
        {configErrors.length > 0 && (
          <div className="hooks-banner detail-error" role="alert">
            <div>Config errors</div>
            {configErrors.map((c, i) => (
              <div key={i}>{`${c.path}: ${c.message}`}</div>
            ))}
          </div>
        )}
        {error && (
          <div className="detail-error" role="alert">
            {error}
          </div>
        )}
        {editing && (
          <div className="hook-editor-mount">
            <HookEditor
              key={editing.name ?? "new"}
              original={editing.original}
              onSaved={() => {
                setEditing(null);
                void reload();
              }}
              onClose={() => setEditing(null)}
            />
          </div>
        )}
        {hooks && hooks.length === 0 && <div className="muted">no hooks configured</div>}
        {list.map((h) => {
          const fl = flags(h);
          const st = hookStatus(h, lastRuns[h.name]);
          const sel = selected === h.name;
          return (
            <div
              key={h.name}
              className={`hook-card hook-${st.kind}${sel ? " hook-selected" : ""}`}
              onClick={() => setSelected(sel ? null : h.name)}
            >
              <div className="hook-head">
                <button
                  type="button"
                  className="hook-name"
                  aria-pressed={sel}
                  aria-label={`Select ${h.name}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    setSelected(sel ? null : h.name);
                  }}
                >
                  <span className="hook-tag">[[hook]]</span> <strong>{h.name}</strong>
                </button>
                <span className={`hook-status hook-status-${st.kind}`} title={st.title}>
                  {st.text}
                </span>
              </div>
              <div className="hook-links" onClick={(e) => e.stopPropagation()}>
                <button
                  type="button"
                  className="hook-link"
                  aria-label={`Test ${h.name}`}
                  disabled={testing}
                  onClick={(e) => void startTest(h.name, e.currentTarget)}
                >
                  test
                </button>
                <button
                  type="button"
                  className="hook-link"
                  aria-label={`Edit ${h.name}`}
                  disabled={editing !== null}
                  onClick={() => setEditing({ name: h.name, original: h })}
                >
                  edit
                </button>
                <button
                  type="button"
                  className="hook-link"
                  aria-label={`${h.enabled ? "Disable" : "Enable"} ${h.name}`}
                  disabled={busy || editing?.name === h.name}
                  onClick={() => void toggle(h)}
                >
                  {h.enabled ? "disable" : "enable"}
                </button>
                <button
                  type="button"
                  className="hook-link"
                  aria-label={`Delete ${h.name}`}
                  disabled={busy || deleting !== null || editing?.name === h.name}
                  onClick={(e) => {
                    openerRef.current = e.currentTarget;
                    setDeleting(h.name);
                  }}
                >
                  delete
                </button>
              </div>
              <div className="muted">{`on = ${h.on.join(", ")}`}</div>
              <div className="hook-cmd">
                {h.action ? (
                  <>
                    <span className="muted">action = </span>
                    <span>{h.action}</span>
                  </>
                ) : (
                  <>
                    <span className="muted">run = </span>
                    <span>{hookCommand(h)}</span>
                  </>
                )}
              </div>
              {fl.length > 0 && <div className="muted">{fl.join(" | ")}</div>}
              {test?.name === h.name && (
                <div className="hook-test" onClick={(e) => e.stopPropagation()}>
                  {testing && !test.confirm && !test.result && <div className="muted">testing...</div>}
                  {test.info && <div className="muted">{test.info}</div>}
                  {test.error && (
                    <div className="detail-error" role="alert">
                      {test.error}
                    </div>
                  )}
                  {test.confirm && (
                    <RunNowConfirm
                      preview={test.confirm.preview}
                      event={test.confirm.event}
                      busy={testing}
                      onConfirm={() => void confirmTest()}
                      onCancel={cancelTest}
                    />
                  )}
                  {test.result && (
                    <div className="detail-result" aria-label="Run result">
                      <RunLine run={test.result} nullExitFails={!h.action} />
                    </div>
                  )}
                </div>
              )}
              {deleting === h.name && (
                <div onClick={(e) => e.stopPropagation()}>
                  <DeleteConfirm
                    name={h.name}
                    busy={busy}
                    onDelete={() => void remove()}
                    onCancel={() => setDeleting(null)}
                  />
                </div>
              )}
            </div>
          );
        })}
      </div>
      <aside className="hooks-runs" aria-label="Hook runs">
        <h3 className="hooks-runs-title">{selected ? `RUNS \u00B7 ${selected}` : "RUNS"}</h3>
        <Runs
          hook={selected}
          configErrors={configErrors}
          writes={writes}
          runHooks={runHooks}
        />
      </aside>
    </div>
  );
}
