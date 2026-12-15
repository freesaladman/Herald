import { useEffect, useId, useRef, useState } from "react";
import {
  ApiError,
  getHookToml,
  saveHook,
  saveHookToml,
  type HookConfig,
  type MatchValue,
  type RunSpec,
} from "../api";

const OSES = ["default", "windows", "macos", "linux"] as const;
type Os = (typeof OSES)[number];

// Mirrors `impl Default for HookConfig` in crates/core/src/config.rs.
export const NEW_HOOK: HookConfig = {
  name: "",
  enabled: true,
  on: [],
  action: null,
  run: null,
  match: {},
  cwd: null,
  env: {},
  catch_up: false,
  respect_snooze: false,
  include_test: true,
  detached: false,
  timeout_secs: 60,
  debounce_secs: 0,
};

interface Form {
  name: string;
  on: string[];
  action: "none" | "open-url";
  run: Record<Os, string[]>;
  match: Array<{ key: string; values: string[]; emptyList?: boolean; kept?: number }>;
  cwd: string;
  env: Array<{ key: string; value: string }>;
  catch_up: boolean;
  respect_snooze: boolean;
  include_test: boolean;
  detached: boolean;
  timeout_secs: string;
  debounce_secs: string;
  enabled: boolean;
}

function toForm(h: HookConfig): Form {
  const run = { default: [], windows: [], macos: [], linux: [] } as Record<Os, string[]>;
  for (const os of OSES) run[os] = [...(h.run?.[os] ?? [])];
  return {
    name: h.name,
    on: [...h.on],
    action: h.action === "open-url" ? "open-url" : "none",
    run,
    match: Object.entries(h.match ?? {}).map(([key, v]) => ({
      key,
      values: Array.isArray(v) ? [...v] : [v],
      emptyList: Array.isArray(v) && v.length === 0,
      kept: Array.isArray(v) ? v.length : 1,
    })),
    cwd: h.cwd ?? "",
    env: Object.entries(h.env ?? {}).map(([key, value]) => ({ key, value })),
    catch_up: h.catch_up,
    respect_snooze: h.respect_snooze,
    include_test: h.include_test,
    detached: h.detached,
    timeout_secs: String(h.timeout_secs),
    debounce_secs: String(h.debounce_secs),
    enabled: h.enabled,
  };
}

function clean(list: string[]): string[] {
  return list.map((s) => s.trim()).filter((s) => s !== "");
}

function isCount(s: string): boolean {
  return /^\d{1,9}$/.test(s.trim());
}

function toHook(f: Form): HookConfig {
  let run: RunSpec | null = null;
  if (f.action === "none") {
    const spec: RunSpec = {};
    for (const os of OSES) {
      // Interior empty args are real (e.g. $0 of sh -c); only trailing blank rows are dropped.
      const argv = [...f.run[os]];
      while (argv.length > 0 && argv[argv.length - 1] === "") argv.pop();
      if (argv.length > 0) spec[os] = argv;
    }
    if (Object.keys(spec).length > 0) run = spec;
  }
  const match: Record<string, MatchValue> = {};
  for (const m of f.match) {
    const key = m.key.trim();
    // Configured values stay exact; values added in the editor are trimmed and blanks dropped.
    const kept = m.kept ?? 0;
    const values = [...m.values.slice(0, kept), ...clean(m.values.slice(kept))];
    if (!key) continue;
    if (values.length > 0) match[key] = values.length === 1 ? values[0] : values;
    else if (m.emptyList) match[key] = [];
  }
  const env: Record<string, string> = {};
  for (const e of f.env) if (e.key.trim()) env[e.key.trim()] = e.value;
  const num = (s: string, d: number) => (isCount(s) ? Number(s.trim()) : d);
  return {
    name: f.name.trim(),
    enabled: f.enabled,
    on: clean(f.on),
    action: f.action === "open-url" ? "open-url" : null,
    run,
    match,
    cwd: f.cwd.trim() === "" ? null : f.cwd.trim(),
    env,
    catch_up: f.catch_up,
    respect_snooze: f.respect_snooze,
    include_test: f.include_test,
    detached: f.detached,
    timeout_secs: num(f.timeout_secs, NEW_HOOK.timeout_secs),
    debounce_secs: num(f.debounce_secs, NEW_HOOK.debounce_secs),
  };
}

// JSON escapes cover TOML basic strings except DEL; lone surrogates are not valid scalars.
const str = (s: string) =>
  JSON.stringify(
    s.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]|[\uD800-\uDFFF]/g, (m) => (m.length === 2 ? m : "\uFFFD"),),
  ).replace(/\x7f/g, "\\u007F");
const arr = (l: string[]) => `[${l.map(str).join(", ")}]`;

// Minimal snippet: keys at their default are left out, like the backend writes them.
export function hookToToml(h: HookConfig): string {
  const d = NEW_HOOK;
  const out = ["[[hooks]]", `name = ${str(h.name)}`, `on = ${arr(h.on)}`];
  if (h.action) out.push(`action = ${str(h.action)}`);
  if (h.run) {
    const parts = OSES.filter((os) => h.run?.[os]).map(
      (os) => `${os} = ${arr(h.run?.[os] ?? [])}`,
    );
    out.push(`run = { ${parts.join(", ")} }`);
  }
  const mt = Object.entries(h.match).map(
    ([k, v]) => `${str(k)} = ${Array.isArray(v) ? arr(v) : str(v)}`,
  );
  if (mt.length > 0) out.push(`match = { ${mt.join(", ")} }`);
  if (h.cwd) out.push(`cwd = ${str(h.cwd)}`);
  const ev = Object.entries(h.env).map(([k, v]) => `${str(k)} = ${str(v)}`);
  if (ev.length > 0) out.push(`env = { ${ev.join(", ")} }`);
  for (const k of ["enabled", "catch_up", "respect_snooze", "include_test", "detached"] as const) {
    if (h[k] !== d[k]) out.push(`${k} = ${h[k]}`);
  }
  for (const k of ["timeout_secs", "debounce_secs"] as const) {
    if (h[k] !== d[k]) out.push(`${k} = ${h[k]}`);
  }
  return out.join("\n") + "\n";
}

function message(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : String(e);
}

function ListEditor({
  label,
  values,
  onChange,
}: {
  label: string;
  values: string[];
  onChange: (v: string[]) => void;
}) {
  return (
    <div className="editor-list" role="group" aria-label={label}>
      {values.map((v, i) => (
        <div key={i} className="editor-row">
          <input
            aria-label={`${label} ${i + 1}`}
            value={v}
            onChange={(e) =>
              onChange(values.map((x, j) => (j === i ? e.target.value : x)))
            }
          />
          <button
            type="button"
            className="btn btn-ghost"
            aria-label={`Remove ${label} ${i + 1}`}
            onClick={() => onChange(values.filter((_, j) => j !== i))}
          >
            Remove
          </button>
        </div>
      ))}
      <button
        type="button"
        className="btn btn-ghost"
        aria-label={`Add ${label}`}
        onClick={() => onChange([...values, ""])}
      >
        Add
      </button>
    </div>
  );
}

function Check({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <label className="editor-check">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
      />
      {label}
    </label>
  );
}

function Discard({
  id,
  text,
  onKeep,
  onDiscard,
}: {
  id: string;
  text: string;
  onKeep: () => void;
  onDiscard: () => void;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    ref.current?.focus();
  }, []);
  return (
    <div
      className="detail-confirm"
      role="dialog"
      aria-labelledby={id}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onKeep();
        }
      }}
    >
      <div id={id}>{text}</div>
      <div className="detail-actions">
        <button type="button" className="btn" onClick={onDiscard}>
          Discard
        </button>
        <button type="button" className="btn btn-ghost" ref={ref} onClick={onKeep}>
          Keep editing
        </button>
      </div>
    </div>
  );
}

type Pending = "close" | "switch" | null;

// `original` is the hook being edited, or null for a new one.
export function HookEditor({
  original,
  onSaved,
  onClose,
}: {
  original: HookConfig | null;
  onSaved: () => void;
  onClose: () => void;
}) {
  const uid = useId();
  const originalName = original?.name ?? null;
  const [initial] = useState(() => JSON.stringify(toHook(toForm(original ?? NEW_HOOK))));
  const [form, setForm] = useState<Form>(() => toForm(original ?? NEW_HOOK));
  const [view, setView] = useState<"form" | "toml">("form");
  const [toml, setToml] = useState("");
  const [tomlLoaded, setTomlLoaded] = useState("");
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [advOpen, setAdvOpen] = useState(false);
  const [pending, setPending] = useState<Pending>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const set = <K extends keyof Form>(k: K, v: Form[K]) =>
    setForm((f) => ({ ...f, [k]: v }));

  const timeoutBad = !isCount(form.timeout_secs);
  const debounceBad = !isCount(form.debounce_secs);
  const formDirty = JSON.stringify(toHook(form)) !== initial;
  const tomlDirty = toml !== tomlLoaded;
  const dirty = view === "form" ? formDirty : tomlDirty;

  const requestClose = () => {
    if (dirty) setPending("close");
    else onClose();
  };

  const enterToml = async () => {
    setError(null);
    setView("toml");
    if (originalName === null) {
      const t = hookToToml(toHook(form));
      setToml(t);
      setTomlLoaded(t);
      return;
    }
    setLoading(true);
    try {
      const t = await getHookToml(originalName);
      if (!alive.current) return;
      setToml(t);
      setTomlLoaded(t);
    } catch (e) {
      if (alive.current) {
        setView("form");
        setError(message(e));
      }
    } finally {
      if (alive.current) setLoading(false);
    }
  };

  const switchView = () => {
    if (view === "form") {
      if (formDirty && originalName !== null) setPending("switch");
      else void enterToml();
    } else if (tomlDirty) setPending("switch");
    else leaveToml();
  };

  const leaveToml = () => {
    setError(null);
    setView("form");
  };

  const discardSwitch = () => {
    setPending(null);
    if (view === "form") {
      setForm(toForm(original ?? NEW_HOOK));
      void enterToml();
    } else {
      setToml(tomlLoaded);
      leaveToml();
    }
  };

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      if (view === "form") await saveHook(toHook(form), originalName);
      else await saveHookToml(toml, originalName);
      if (alive.current) onSaved();
    } catch (e) {
      if (alive.current) setError(message(e));
    } finally {
      if (alive.current) setSaving(false);
    }
  };

  const id = (s: string) => `${uid}-${s}`;
  const discardText =
    pending === "close"
      ? "Discard unsaved edits and close the editor?"
      : view === "form"
        ? "Switching to TOML loads the saved file; your unsaved form edits are discarded."
        : "Switching to the form discards your unsaved TOML edits.";

  return (
    <div
      className="hook-editor"
      role="group"
      aria-label={original ? `Edit hook ${original.name}` : "New hook"}
      onKeyDown={(e) => {
        if (e.key === "Escape" && pending === null) requestClose();
      }}
    >
      <div className="detail-actions">
        <strong>{original ? `Edit ${original.name}` : "New hook"}</strong>
        <button
          type="button"
          className="btn btn-ghost"
          aria-pressed={view === "toml"}
          disabled={loading || saving}
          onClick={switchView}
        >
          View as TOML
        </button>
      </div>

      {view === "toml" ? (
        <textarea
          className="editor-toml"
          aria-label="Hook TOML"
          spellCheck={false}
          rows={14}
          value={toml}
          disabled={loading}
          onChange={(e) => setToml(e.target.value)}
        />
      ) : (
        <div className="editor-form">
          <label htmlFor={id("name")}>Name</label>
          <input
            id={id("name")}
            value={form.name}
            onChange={(e) => set("name", e.target.value)}
          />

          <div className="editor-label">On (event type globs)</div>
          <ListEditor label="On glob" values={form.on} onChange={(v) => set("on", v)} />

          <label htmlFor={id("action")}>Action</label>
          <select
            id={id("action")}
            value={form.action}
            onChange={(e) =>
              set("action", e.target.value === "open-url" ? "open-url" : "none")
            }
          >
            <option value="none">none (run a command)</option>
            <option value="open-url">open-url</option>
          </select>

          {form.action === "none" &&
            OSES.map((os) => (
              <div key={os}>
                <div className="editor-label">{`Command (${os})`}</div>
                <ListEditor
                  label={`Argument ${os}`}
                  values={form.run[os]}
                  onChange={(v) => set("run", { ...form.run, [os]: v })}
                />
              </div>
            ))}

          <div className="editor-label">Match (key to value or values)</div>
          {form.match.map((m, i) => (
            <div key={i} className="editor-match">
              <div className="editor-row">
                <input
                  aria-label={`Match key ${i + 1}`}
                  value={m.key}
                  onChange={(e) =>
                    set(
                      "match",
                      form.match.map((x, j) => (j === i ? { ...x, key: e.target.value } : x)),
                    )
                  }
                />
                <button
                  type="button"
                  className="btn btn-ghost"
                  aria-label={`Remove match ${i + 1}`}
                  onClick={() => set("match", form.match.filter((_, j) => j !== i))}
                >
                  Remove
                </button>
              </div>
              <ListEditor
                label={`Match value ${i + 1}`}
                values={m.values}
                onChange={(v) =>
                  set(
                    "match",
                    form.match.map((x, j) => (j === i ? { ...x, values: v } : x)),
                  )
                }
              />
            </div>
          ))}
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => set("match", [...form.match, { key: "", values: [""] }])}
          >
            Add match
          </button>

          <label htmlFor={id("cwd")}>Working directory</label>
          <input
            id={id("cwd")}
            value={form.cwd}
            onChange={(e) => set("cwd", e.target.value)}
          />

          <div className="editor-label">Environment</div>
          {form.env.map((v, i) => (
            <div key={i} className="editor-row">
              <input
                aria-label={`Env name ${i + 1}`}
                value={v.key}
                onChange={(e) =>
                  set(
                    "env",
                    form.env.map((x, j) => (j === i ? { ...x, key: e.target.value } : x)),
                  )
                }
              />
              <input
                aria-label={`Env value ${i + 1}`}
                value={v.value}
                onChange={(e) =>
                  set(
                    "env",
                    form.env.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)),
                  )
                }
              />
              <button
                type="button"
                className="btn btn-ghost"
                aria-label={`Remove env ${i + 1}`}
                onClick={() => set("env", form.env.filter((_, j) => j !== i))}
              >
                Remove
              </button>
            </div>
          ))}
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => set("env", [...form.env, { key: "", value: "" }])}
          >
            Add env
          </button>

          <details className="editor-advanced" open={timeoutBad || debounceBad || advOpen} onToggle={(e) => setAdvOpen(e.currentTarget.open)}>
            <summary>Advanced</summary>
            <Check label="Enabled" checked={form.enabled} onChange={(v) => set("enabled", v)} />
            <Check label="Catch up" checked={form.catch_up} onChange={(v) => set("catch_up", v)} />
            <Check
              label="Respect snooze"
              checked={form.respect_snooze}
              onChange={(v) => set("respect_snooze", v)}
            />
            <Check
              label="Include test events"
              checked={form.include_test}
              onChange={(v) => set("include_test", v)}
            />
            <Check label="Detached" checked={form.detached} onChange={(v) => set("detached", v)} />
            <label htmlFor={id("timeout")}>Timeout (seconds)</label>
            <input
              id={id("timeout")}
              inputMode="numeric"
              aria-invalid={timeoutBad}
              value={form.timeout_secs}
              onChange={(e) => set("timeout_secs", e.target.value)}
            />
            {timeoutBad && (
              <div className="detail-error" role="alert">
                Enter a whole number of seconds, 0 or more.
              </div>
            )}
            <label htmlFor={id("debounce")}>Debounce (seconds)</label>
            <input
              id={id("debounce")}
              inputMode="numeric"
              aria-invalid={debounceBad}
              value={form.debounce_secs}
              onChange={(e) => set("debounce_secs", e.target.value)}
            />
            {debounceBad && (
              <div className="detail-error" role="alert">
                Enter a whole number of seconds, 0 or more.
              </div>
            )}
          </details>
        </div>
      )}

      {error && (
        <div className="detail-error editor-error" role="alert">
          {error}
        </div>
      )}
      {pending && (
        <Discard
          id={id("discard")}
          text={discardText}
          onKeep={() => setPending(null)}
          onDiscard={() => {
            if (pending === "close") onClose();
            else discardSwitch();
          }}
        />
      )}
      <div className="detail-actions">
        <button
          type="button"
          className="btn"
          disabled={saving || loading || (view === "form" && (timeoutBad || debounceBad))}
          onClick={() => void save()}
        >
          Save
        </button>
        <button type="button" className="btn btn-ghost" onClick={requestClose}>
          Cancel
        </button>
      </div>
    </div>
  );
}
