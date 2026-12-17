import { useEffect, useId, useRef, useState } from "react";
import {
  ApiError,
  distinctValues,
  getHookToml,
  listEventTypes,
  pickDirectory,
  previewHookMatches,
  saveHook,
  saveHookToml,
  type HookConfig,
  type HookMatchPreview,
  type MatchValue,
  type RunSpec,
  type ValueCount,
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

// Locked rows show a masked value; prev holds the old value while a replacement is typed.
interface EnvRow {
  key: string;
  value: string;
  locked: boolean;
  prev?: string;
}

interface Form {
  name: string;
  on: string[];
  onDraft: string;
  action: "none" | "open-url";
  run: Record<Os, string[]>;
  match: Array<{ key: string; values: string[]; emptyList?: boolean; kept?: number }>;
  cwd: string;
  env: EnvRow[];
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
    onDraft: "",
    action: h.action === "open-url" ? "open-url" : "none",
    run,
    match: Object.entries(h.match ?? {}).map(([key, v]) => ({
      key,
      values: Array.isArray(v) ? [...v] : [v],
      emptyList: Array.isArray(v) && v.length === 0,
      kept: Array.isArray(v) ? v.length : 1,
    })),
    cwd: h.cwd ?? "",
    env: Object.entries(h.env ?? {}).map(([key, value]) => ({ key, value, locked: true })),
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

// Splits on commas outside {...} so globset alternation like pr.{opened,closed} survives.
function splitTop(text: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let cur = "";
  for (const ch of text) {
    if (ch === "{") depth++;
    else if (ch === "}" && depth > 0) depth--;
    if (ch === "," && depth === 0) {
      parts.push(cur);
      cur = "";
    } else cur += ch;
  }
  parts.push(cur);
  return parts;
}

// Commas separate globs in the add box; blanks and repeats are dropped.
function mergeOn(list: string[], draft: string): string[] {
  const out = clean(list);
  for (const t of clean(splitTop(draft))) if (!out.includes(t)) out.push(t);
  return out;
}

function osOpenFor(h: HookConfig | null): boolean {
  return OSES.some((os) => os !== "default" && (h?.run?.[os]?.length ?? 0) > 0);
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
  for (const e of f.env) if (e.key.trim()) env[e.key.trim()] = e.value === "" && e.prev !== undefined ? e.prev : e.value;
  const num = (s: string, d: number) => (isCount(s) ? Number(s.trim()) : d);
  return {
    name: f.name.trim(),
    enabled: f.enabled,
    on: mergeOn(f.on, f.onDraft),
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
export function hookToToml(h: HookConfig, maskEnv = false): string {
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
  const ev = Object.entries(h.env).map(([k, v]) => `${str(k)} = ${str(maskEnv ? "********" : v)}`);
  if (ev.length > 0) out.push(`env = { ${ev.join(", ")} }`);
  for (const k of ["enabled", "catch_up", "respect_snooze", "include_test", "detached"] as const) {
    if (h[k] !== d[k]) out.push(`${k} = ${h[k]}`);
  }
  for (const k of ["timeout_secs", "debounce_secs"] as const) {
    if (h[k] !== d[k]) out.push(`${k} = ${h[k]}`);
  }
  return out.join("\n") + "\n";
}

const PREVIEW_DEBOUNCE_MS = 400;

// key ties a result to the draft it was computed for; a mismatch means loading.
type Preview =
  | { state: "loading" }
  | { state: "error"; key: string; text: string }
  | { state: "ok"; key: string; data: HookMatchPreview };

function localTime(utc: string): string {
  const d = new Date(utc);
  return Number.isNaN(d.getTime()) ? utc : d.toLocaleString();
}

function PreviewPanel({ hasOn, preview }: { hasOn: boolean; preview: Preview }) {
  let body;
  if (!hasOn) body = <div className="muted">Add an event type to preview matches.</div>;
  else if (preview.state === "error")
    body = (
      <div className="detail-error" role="alert">
        {preview.text}
      </div>
    );
  else if (preview.state === "ok" && !Array.isArray(preview.data?.matches))
    body = (
      <div className="detail-error" role="alert">
        Unexpected preview response.
      </div>
    );
  else if (preview.state !== "ok") body = <div className="muted">checking...</div>;
  else if (preview.data.matches.length === 0)
    body = <div className="muted">nothing in the last 24h</div>;
  else {
    const { matches, truncated, scanned } = preview.data;
    const noun = matches.length === 1 && !truncated ? "event" : "events";
    body = (
      <>
        <div>{`${matches.length}${truncated ? "+" : ""} ${noun}`}</div>
        <ul className="preview-list">
          {matches.map((e) => (
            <li key={e.id}>
              <span className="muted">{localTime(e.occurredUtc)}</span> {e.title}
            </li>
          ))}
        </ul>
        {truncated && <div className="muted">{`+ more (scanned ${scanned})`}</div>}
      </>
    );
  }
  return (
    <section className="editor-section" aria-label="Would have fired today">
      <h3 className="editor-heading">WOULD HAVE FIRED TODAY</h3>
      {body}
    </section>
  );
}

const iconProps = {
  width: 14,
  height: 14,
  viewBox: "0 0 16 16",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.5,
  "aria-hidden": true,
  style: { display: "block", flex: "none" },
} as const;

function FormIcon() {
  return (
    <svg {...iconProps}>
      <path d="M2 4h3M7 4h7M2 8h3M7 8h7M2 12h3M7 12h7" />
    </svg>
  );
}

function CodeIcon() {
  return (
    <svg {...iconProps}>
      <path d="M5.5 4L1.5 8l4 4M10.5 4l4 4-4 4M9 3l-2 10" />
    </svg>
  );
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

function ChipInput({
  values,
  draft,
  onDraft,
  onChange,
}: {
  values: string[];
  draft: string;
  onDraft: (v: string) => void;
  onChange: (v: string[]) => void;
}) {
  const add = () => {
    onChange(mergeOn(values, draft));
    onDraft("");
  };
  return (
    <div className="chip-input">
      {values.map((v, i) => (
        <span key={i} className="chip">
          {v}
          <button
            type="button"
            className="chip-x"
            aria-label={`Remove ${v}`}
            onClick={() => onChange(values.filter((_, j) => j !== i))}
          >
            ×
          </button>
        </span>
      ))}
      <input
        aria-label="Add event type"
        placeholder="pr.*, run.failed"
        value={draft}
        onChange={(e) => onDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            add();
          }
        }}
      />
      <button type="button" className="btn btn-ghost" aria-label="Add event type entry" onClick={add}>
        add
      </button>
    </div>
  );
}

function Check({
  label,
  checked,
  onChange,
  disabled,
}: {
  label: string;
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <label className="editor-check">
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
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
  const [moreOpen, setMoreOpen] = useState(false);
  const [osOpen, setOsOpen] = useState(() => osOpenFor(original));
  const [pending, setPending] = useState<Pending>(null);
  const [preview, setPreview] = useState<Preview>({ state: "loading" });
  const [seen, setSeen] = useState<ValueCount[]>([]);
  const [typesOpen, setTypesOpen] = useState(false);
  const typesFilterRef = useRef<HTMLInputElement>(null);
  const [typesFilter, setTypesFilter] = useState("");
  const [allTypes, setAllTypes] = useState<string[] | null>(null);
  const [typesError, setTypesError] = useState<string | null>(null);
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
  const built = toHook(form);
  const hasCommand = Object.values(built.run ?? {}).some((a) => (a[0] ?? "").trim() !== "");
  const canSave =
    built.name !== "" && built.on.length > 0 && (form.action === "open-url" || hasCommand);
  const osHasEntries = OSES.some((os) => os !== "default" && form.run[os].length > 0);
  const missing = [
    built.name === "" && "name",
    built.on.length === 0 && "event type",
    form.action !== "open-url" && !hasCommand && "command",
  ].filter(Boolean);
  const draftKey = JSON.stringify(built);
  const hasOn = built.on.length > 0;
  const previewOn = view === "form" && hasOn;
  const dirty = view === "form" ? formDirty : tomlDirty;

  useEffect(() => {
    if (!typesOpen || allTypes !== null) return;
    let live = true;
    listEventTypes()
      .then((v) => {
        if (live) setAllTypes(Array.isArray(v) ? v : []);
      })
      .catch((e: unknown) => {
        if (live) setTypesError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      live = false;
    };
  }, [typesOpen, allTypes]);

  useEffect(() => {
    let live = true;
    distinctValues(null, "type", 20)
      .then((v) => {
        if (live && Array.isArray(v)) setSeen(v);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  useEffect(() => {
    if (!previewOn) return;
    let live = true;
    const timer = setTimeout(() => {
      previewHookMatches(JSON.parse(draftKey) as HookConfig, 24, 20)
        .then((data) => {
          if (live) setPreview({ state: "ok", key: draftKey, data });
        })
        .catch((e) => {
          if (live) setPreview({ state: "error", key: draftKey, text: message(e) });
        });
    }, PREVIEW_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [draftKey, previewOn]);

  const requestClose = () => {
    if (dirty) setPending("close");
    else onClose();
  };

  const enterToml = async () => {
    setError(null);
    setView("toml");
    setTypesOpen(false);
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
      setOsOpen(osOpenFor(original));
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
        if (e.key !== "Escape" || pending !== null) return;
        if (typesOpen) setTypesOpen(false);
        else requestClose();
      }}
    >
      <div className="editor-head">
        <strong>{original ? `Edit ${original.name}` : "New hook"}</strong>
        <div className="view-switch" role="radiogroup" aria-label="Editor view">
          <button
            type="button"
            role="radio"
            aria-checked={view === "form"}
            aria-label="form"
            title="Form"
            disabled={loading || saving}
            onClick={() => view !== "form" && switchView()}
          >
            <FormIcon />
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={view === "toml"}
            aria-label="toml"
            title="TOML"
            disabled={loading || saving}
            onClick={() => view !== "toml" && switchView()}
          >
            <CodeIcon />
          </button>
        </div>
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
        <div className="editor-cols">
        <div className="editor-form">
          <div className="editor-row-grid">
            <label htmlFor={id("name")} className="editor-key">
              Name
            </label>
            <input
              id={id("name")}
              placeholder="[[hook]] name"
              value={form.name}
              onChange={(e) => set("name", e.target.value)}
            />
          </div>

          <section className="editor-section" aria-label="When">
            <h3 className="editor-heading">WHEN</h3>
            <div className="editor-row-grid">
              <div className="editor-key">event type</div>
              <ChipInput
                values={form.on}
                draft={form.onDraft}
                onDraft={(v) => set("onDraft", v)}
                onChange={(v) => set("on", v)}
              />
            </div>
            <div className="seen-chips" role="group" aria-label="Common event types">
              <span className="muted">common:</span>
              {seen
                .filter((s) => !built.on.includes(s.value))
                .slice(0, 10)
                .map((s) => (
                  <button
                    key={s.value}
                    type="button"
                    className="chip seen-chip"
                    onClick={() => set("on", mergeOn(form.on, s.value))}
                  >
                    {`${s.value} (${s.count})`}
                  </button>
                ))}
              <button
                type="button"
                className="chip seen-chip"
                aria-expanded={typesOpen}
                onClick={() => {
                  setTypesError(null);
                  setTypesOpen((o) => !o);
                }}
              >
                all types
                <span aria-hidden="true">{typesOpen ? " ▾" : " ▸"}</span>
              </button>
            </div>
            {typesOpen && (
              <div className="type-picker">
                <input
                  ref={typesFilterRef}
                  autoFocus
                  aria-label="Filter event types"
                  placeholder="filter"
                  value={typesFilter}
                  onChange={(e) => setTypesFilter(e.target.value)}
                />
                {typesError ? (
                  <div className="muted" role="alert">
                    {`Could not load event types: ${typesError}`}
                  </div>
                ) : allTypes === null ? (
                  <div className="muted">Loading event types...</div>
                ) : (
                  <div className="type-picker-list">
                    {allTypes
                      .filter((t) => t.toLowerCase().includes(typesFilter.trim().toLowerCase()))
                      .map((t) => (
                        <button
                          key={t}
                          type="button"
                          aria-pressed={built.on.includes(t)}
                          disabled={built.on.includes(t)}
                          onClick={() => {
                            set("on", mergeOn(form.on, t));
                            // The picked entry disables itself; keep focus inside the picker.
                            typesFilterRef.current?.focus();
                          }}
                        >
                          {t}
                        </button>
                      ))}
                  </div>
                )}
              </div>
            )}
          </section>

          <section className="editor-section" aria-label="Only if">
            <h3 className="editor-heading">ONLY IF</h3>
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
          </section>

          <section className="editor-section" aria-label="Do">
            <h3 className="editor-heading">DO</h3>
            <div className="editor-row-grid">
              <label htmlFor={id("action")} className="editor-key">
                Action
              </label>
              <select
                id={id("action")}
                value={form.action}
                onChange={(e) =>
                  set("action", e.target.value === "open-url" ? "open-url" : "none")
                }
              >
                <option value="none">run a command</option>
                <option value="open-url">open link</option>
              </select>
            </div>

            {form.action === "none" && (
              <>
                <div className="editor-row-grid">
                  <div className="editor-key">{`Command (default)`}</div>
                  <ListEditor
                    label="Argument default"
                    values={form.run.default}
                    onChange={(v) => set("run", { ...form.run, default: v })}
                  />
                </div>
                <Check
                  label="Per-OS overrides"
                  checked={osOpen || osHasEntries}
                  disabled={osHasEntries}
                  onChange={(v) => setOsOpen(v)}
                />
                {(osOpen || osHasEntries) &&
                  OSES.filter((os) => os !== "default").map((os) => (
                    <div key={os} className="editor-row-grid">
                      <div className="editor-key">{`Command (${os})`}</div>
                      <ListEditor
                        label={`Argument ${os}`}
                        values={form.run[os]}
                        onChange={(v) => set("run", { ...form.run, [os]: v })}
                      />
                    </div>
                  ))}
              </>
            )}
          </section>

          <details
            className="editor-advanced"
            open={timeoutBad || debounceBad || moreOpen}
            onToggle={(e) => setMoreOpen(e.currentTarget.open)}
          >
            <summary>more</summary>
            <div className="editor-sub">
            <div className="editor-row-grid">
              <label htmlFor={id("cwd")} className="editor-key editor-sub-label">
                Working directory
              </label>
              <div className="editor-cwd-field">
                <input
                  id={id("cwd")}
                  value={form.cwd}
                  onChange={(e) => set("cwd", e.target.value)}
                />
                <button
                  type="button"
                  className="btn btn-ghost"
                  aria-label="Browse for working directory"
                  onClick={() => {
                    pickDirectory(form.cwd)
                      .then((dir) => {
                        if (dir) set("cwd", dir);
                      })
                      .catch(() => {});
                  }}
                >
                  browse
                </button>
              </div>
            </div>
            </div>

            <div className="editor-sub">
            <div className="editor-label editor-sub-label">Environment</div>
            <div className="editor-hint">Passed to the command's environment.</div>
            {form.env.length > 0 && (
              <div className="editor-row editor-env-head" aria-hidden="true">
                <span>name</span>
                <span>value</span>
              </div>
            )}
            {form.env.map((v, i) => {
              const patch = (p: Partial<EnvRow>) =>
                set(
                  "env",
                  form.env.map((x, j) => (j === i ? { ...x, ...p } : x)),
                );
              const commit = () => {
                if (v.value !== "") patch({ locked: true, prev: undefined });
                else if (v.prev !== undefined) patch({ value: v.prev, locked: true, prev: undefined });
              };
              return (
                <div key={i} className="editor-row">
                  <input
                    aria-label={`Env name ${i + 1}`}
                    value={v.key}
                    onChange={(e) => patch({ key: e.target.value })}
                  />
                  {v.locked ? (
                    <>
                      <input aria-label={`Env value ${i + 1}`} value="••••••••" readOnly />
                      <button
                        type="button"
                        className="btn btn-ghost"
                        aria-label={`Edit value ${i + 1}`}
                        onClick={() => patch({ locked: false, prev: v.value, value: "" })}
                      >
                        edit
                      </button>
                    </>
                  ) : (
                    <input
                      aria-label={`Env value ${i + 1}`}
                      value={v.value}
                      autoFocus={v.prev !== undefined}
                      onChange={(e) => patch({ value: e.target.value })}
                      onBlur={commit}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          commit();
                        } else if (e.key === "Escape" && v.prev !== undefined) {
                          e.stopPropagation();
                          patch({ value: v.prev, locked: true, prev: undefined });
                        }
                      }}
                    />
                  )}
                  <button
                    type="button"
                    className="btn btn-ghost"
                    aria-label={`Remove env ${i + 1}`}
                    onClick={() => set("env", form.env.filter((_, j) => j !== i))}
                  >
                    Remove
                  </button>
                </div>
              );
            })}
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => set("env", [...form.env, { key: "", value: "", locked: false }])}
            >
              Add env
            </button>
            </div>

            <div className="editor-sub">
            <div className="editor-label editor-sub-label">Flags</div>
            <div className="editor-flags">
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
            </div>
            </div>

            <div className="editor-sub">
            <div className="editor-label editor-sub-label">Limits</div>
            <div className="editor-row-grid">
              <label htmlFor={id("timeout")} className="editor-key">
                Timeout (seconds)
              </label>
              <input
                id={id("timeout")}
                inputMode="numeric"
                aria-invalid={timeoutBad}
                value={form.timeout_secs}
                onChange={(e) => set("timeout_secs", e.target.value)}
              />
            </div>
            {timeoutBad && (
              <div className="detail-error" role="alert">
                Enter a whole number of seconds, 0 or more.
              </div>
            )}
            <div className="editor-row-grid">
              <label htmlFor={id("debounce")} className="editor-key">
                Debounce (seconds)
              </label>
              <input
                id={id("debounce")}
                inputMode="numeric"
                aria-invalid={debounceBad}
                value={form.debounce_secs}
                onChange={(e) => set("debounce_secs", e.target.value)}
              />
            </div>
            {debounceBad && (
              <div className="detail-error" role="alert">
                Enter a whole number of seconds, 0 or more.
              </div>
            )}
            </div>
          </details>
        </div>
        <aside className="editor-side">
          <PreviewPanel
            hasOn={hasOn}
            preview={preview.state !== "loading" && preview.key === draftKey ? preview : { state: "loading" }}
          />
          <section className="editor-section" aria-label="Writes to config.toml">
            <h3 className="editor-heading">WRITES TO config.toml</h3>
            <pre className="editor-toml-preview">{hookToToml(built, true)}</pre>
          </section>
        </aside>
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
      <div className="editor-foot">
        <button
          type="button"
          className="btn"
          disabled={
            saving || loading || (view === "form" && (timeoutBad || debounceBad || !canSave))
          }
          aria-describedby={view === "form" && !canSave ? id("needs") : undefined}
          onClick={() => void save()}
        >
          save hook
        </button>
        {view === "form" && !canSave && (
          <span id={id("needs")} className="muted">
            {`needs: ${missing.join(", ")}`}
          </span>
        )}
        <button type="button" className="btn-ghost btn-muted editor-cancel" onClick={requestClose}>
          cancel
        </button>
      </div>
    </div>
  );
}
