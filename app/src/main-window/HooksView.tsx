import { useCallback, useEffect, useRef, useState } from "react";
import {
  ApiError,
  listHookRuns,
  listHooks,
  removeHook,
  setHookEnabled,
  type ConfigError,
  type HookConfig,
  type HookRunRecord,
} from "../api";
import { HookEditor } from "./HookEditor";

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

function RunRow({ run }: { run: HookRunRecord }) {
  return (
    <div className="detail-run">
      <div>
        {`${localTime(run.startedUtc)} | event ${run.eventId} | exit ${run.exitCode ?? "none"}`}
      </div>
      {run.error && <div className="detail-error">{run.error}</div>}
      {run.stderrTail && <pre className="detail-pre">{run.stderrTail}</pre>}
    </div>
  );
}

function History({ name }: { name: string }) {
  const [runs, setRuns] = useState<HookRunRecord[]>([]);
  const [more, setMore] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const load = useCallback(
    async (beforeId: number | null) => {
      try {
        const r =
          (await listHookRuns({ hook: name, beforeId, limit: PAGE })) ?? [];
        if (!alive.current) return;
        setRuns((prev) => (beforeId === null ? r : [...prev, ...r]));
        setMore(r.length >= PAGE);
        setLoaded(true);
      } catch (e) {
        if (alive.current) setError(message(e));
      }
    },
    [name],
  );

  useEffect(() => {
    listHookRuns({ hook: name, beforeId: null, limit: PAGE })
      .then((r) => {
        if (!alive.current) return;
        setRuns(r ?? []);
        setMore((r ?? []).length >= PAGE);
        setLoaded(true);
      })
      .catch((e) => alive.current && setError(message(e)));
  }, [name]);

  return (
    <div className="hook-history" aria-label={`Runs of ${name}`}>
      {error && (
        <div className="detail-error" role="alert">
          {error}
        </div>
      )}
      {loaded && runs.length === 0 && <div className="muted">no runs</div>}
      {runs.map((r) => (
        <RunRow key={r.id} run={r} />
      ))}
      {more && (
        <button
          type="button"
          className="btn btn-ghost"
          onClick={() => void load(runs[runs.length - 1]?.id ?? null)}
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

// A new configErrors array means the backend reloaded the config; the list reloads with it.
export function HooksView({
  configErrors = NO_ERRORS,
}: {
  configErrors?: ConfigError[];
}) {
  const [hooks, setHooks] = useState<HookConfig[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [history, setHistory] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<HookEditing | null>(null);
  const openerRef = useRef<HTMLButtonElement | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const reload = useCallback(async () => {
    try {
      const h = await listHooks();
      if (alive.current) setHooks(h ?? []);
    } catch (e) {
      if (alive.current) setError(message(e));
    }
  }, []);

  useEffect(() => {
    listHooks()
      .then((h) => alive.current && setHooks(h ?? []))
      .catch((e) => alive.current && setError(message(e)));
  }, [configErrors]);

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
    if (alive.current) setDeleting(null);
  };

  const toggleHistory = (name: string) =>
    setHistory((prev) => {
      const next = new Set(prev);
      if (!next.delete(name)) next.add(name);
      return next;
    });

  return (
    <div className="hooks-view">
      <div className="detail-actions">
        <h2 className="section-label">hooks</h2>
        <button
          type="button"
          className="btn"
          disabled={editing !== null}
          onClick={() => setEditing({ name: null, original: null })}
        >
          Add hook
        </button>
      </div>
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
      {(hooks ?? []).map((h) => {
        const fl = flags(h);
        return (
          <div key={h.name} className="hook-item">
            <div className="hook-head">
              <label className="hook-toggle">
                <input
                  type="checkbox"
                  checked={h.enabled}
                  disabled={busy || editing?.name === h.name}
                  aria-label={`Enable ${h.name}`}
                  onChange={() => void toggle(h)}
                />
                <strong>{h.name}</strong>
              </label>
              <div className="detail-actions">
                <button
                  type="button"
                  className="btn btn-ghost"
                  aria-label={`Edit ${h.name}`}
                  disabled={editing !== null}
                  onClick={() => setEditing({ name: h.name, original: h })}
                >
                  Edit
                </button>
                <button
                  type="button"
                  className="btn btn-ghost"
                  aria-label={`Delete ${h.name}`}
                  disabled={busy || deleting !== null || editing?.name === h.name}
                  onClick={(e) => {
                    openerRef.current = e.currentTarget;
                    setDeleting(h.name);
                  }}
                >
                  Delete
                </button>
                <button
                  type="button"
                  className="btn btn-ghost"
                  aria-expanded={history.has(h.name)}
                  aria-label={`Runs ${h.name}`}
                  onClick={() => toggleHistory(h.name)}
                >
                  Runs
                </button>
              </div>
            </div>
            <div className="muted">{`on ${h.on.join(", ")}`}</div>
            <pre className="detail-pre">{hookCommand(h)}</pre>
            {fl.length > 0 && <div className="muted">{fl.join(" | ")}</div>}
            {deleting === h.name && (
              <DeleteConfirm
                name={h.name}
                busy={busy}
                onDelete={() => void remove()}
                onCancel={() => setDeleting(null)}
              />
            )}
            {history.has(h.name) && <History name={h.name} />}
          </div>
        );
      })}
    </div>
  );
}
