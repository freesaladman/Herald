import { useCallback, useEffect, useState, type CSSProperties } from "react";
import {
  ApiError,
  getUiState,
  hidePane,
  listUnviewed,
  markAllViewed,
  onUiState,
  openMainWindow,
  onUnviewedChanged,
  setPinned,
  unviewedCount,
  type Event,
  type MainNav,
  type UiState,
} from "../api";
import { EyeIdle } from "./EyeIdle";
import { RecordRow } from "./RecordRow";
import { VersionFooter } from "./VersionFooter";

const glyph: CSSProperties = { marginRight: 6 };

const linkBanner: CSSProperties = {
  display: "block",
  width: "100%",
  color: "inherit",
  font: "inherit",
  fontSize: "11.5px",
  textAlign: "left",
  border: 0,
  borderBottom: "1px solid var(--border)",
  cursor: "pointer",
};

function Glyph({ children }: { children: string }) {
  return (
    <span aria-hidden="true" style={glyph}>
      {children}
    </span>
  );
}

function lowerFirst(label: string): string {
  return label.charAt(0).toLowerCase() + label.slice(1);
}

function capitalize(label: string): string {
  label = label.trim() || "credential";
  return label.charAt(0).toUpperCase() + label.slice(1);
}

function withArticle(label: string): string {
  const l = lowerFirst(label.trim() || "credential");
  return `${/^[aeiou]/.test(l) ? "an" : "a"} ${l}`;
}

function errorMessage(e: unknown): string {
  return e instanceof ApiError ? e.message : String(e);
}

function newestFirst(events: Event[]): Event[] {
  return [...events].sort(
    (a, b) => Date.parse(b.occurredUtc) - Date.parse(a.occurredUtc),
  );
}

function Banners({
  ui,
  now,
  onNav,
}: {
  ui: UiState;
  now: number;
  onNav: (nav: MainNav) => void;
}) {
  const snoozed =
    ui.snoozedUntilUtc && Date.parse(ui.snoozedUntilUtc) > now
      ? new Date(ui.snoozedUntilUtc)
      : null;
  const [firstError] = ui.configErrors;

  return (
    <>
      {snoozed && (
        <div className="banner">
          <Glyph>!</Glyph>Snoozed until {snoozed.toLocaleTimeString()}
        </div>
      )}
      {ui.connections.length === 0 && (
        <div
          className="banner"
          style={{ display: "flex", alignItems: "center", gap: 8 }}
        >
          <span>
            <Glyph>!</Glyph>No connections yet.
          </span>
          <button type="button" className="btn" onClick={() => onNav({ section: "connections", wizard: true })}>
            Add connection
          </button>
        </div>
      )}
      {ui.connections.map((c) => (
        <div key={c.id}>
          {c.authState === "missing" && (
            <button
              type="button"
              className="banner"
              style={linkBanner}
              onClick={() => onNav({ section: "connections", connection: c.id })}
            >
              <Glyph>›</Glyph>
              {c.authMethod === "azcli"
                ? `Sign in to the Azure CLI (az login) for ${c.id}, then choose Poll now`
                : `Add ${withArticle(c.secretLabel)} for ${c.id}`}
            </button>
          )}
          {c.authState === "invalid" && (
            <button
              type="button"
              className="banner sev-text-critical"
              style={linkBanner}
              onClick={() => onNav({ section: "connections", connection: c.id })}
            >
              <Glyph>!</Glyph>
              {c.authMethod === "azcli"
                ? `Sign-in for ${c.id} was rejected`
                : `${capitalize(c.secretLabel)} for ${c.id} was rejected`}
            </button>
          )}
          {c.disabledSources.length > 0 && (
            <div className="banner sev-text-warn">
              <Glyph>!</Glyph>
              {c.id}: disabled sources: {c.disabledSources.join(", ")}
            </div>
          )}
        </div>
      ))}
      {firstError && (
        <div className="banner sev-text-critical">
          <Glyph>!</Glyph>
          {ui.configErrors.length} config error
          {ui.configErrors.length === 1 ? "" : "s"}: {firstError.path}{" "}
          {firstError.message}
        </div>
      )}
      {!ui.secretsNative && (
        <div className="banner sev-text-warn">
          <Glyph>!</Glyph>OS keychain unavailable
        </div>
      )}
    </>
  );
}

export function Pane() {
  const [events, setEvents] = useState<Event[]>([]);
  const [count, setCount] = useState(0);
  const [ui, setUi] = useState<UiState | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [error, setError] = useState<string | null>(null);

  const applyUi = useCallback((state: UiState) => {
    setUi(state);
    setNow(Date.now());
  }, []);
  const fail = useCallback((e: unknown) => setError(errorMessage(e)), []);
  const openMain = useCallback(
    (nav?: MainNav) => openMainWindow(nav).catch(fail),
    [fail],
  );
  const refresh = useCallback(
    () =>
      listUnviewed()
        .then((list) => setEvents(newestFirst(list)))
        .catch(fail),
    [fail],
  );

  useEffect(() => {
    void refresh();
    let gotEvent = false;
    unviewedCount()
      .then((n) => {
        if (!gotEvent) setCount(n);
      })
      .catch(fail);
    getUiState().then(applyUi).catch(fail);

    let cancelled = false;
    const unlisteners: Array<() => void> = [];
    const track = (p: Promise<() => void>) =>
      p
        .then((un) => {
          if (cancelled) un();
          else unlisteners.push(un);
        })
        .catch(fail);
    track(
      onUnviewedChanged((n) => {
        gotEvent = true;
        setCount(n);
        void refresh();
      }),
    );
    track(onUiState(applyUi));
    return () => {
      cancelled = true;
      unlisteners.forEach((un) => un());
    };
  }, [refresh, applyUi, fail]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") hidePane().catch(fail);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fail]);

  return (
    <div className="pane-root">
      <header
        className="row"
        style={{ flexShrink: 0, position: "relative", minHeight: 44 }}
      >
        <h1 className="brand">herald</h1>
        <span className="count" aria-label="Unviewed count">
          ({count})
        </span>
        <span style={{ flex: 1 }} />
        <button
          type="button"
          className="btn btn-ghost btn-muted"
          aria-label="Mark all viewed"
          onClick={() => markAllViewed().catch(fail)}
        >
          mark all viewed
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-muted"
          aria-label={ui?.pinned ? "Unpin" : "Pin"}
          aria-pressed={ui?.pinned ?? false}
          style={ui?.pinned ? { color: "var(--accent)" } : undefined}
          onClick={() => setPinned(!ui?.pinned).catch(fail)}
        >
          {ui?.pinned ? "unpin" : "pin"}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-muted"
          aria-label="Open Herald"
          title="Open Herald"
          onClick={() => void openMain()}
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            aria-hidden="true"
          >
            <path d="M7 3H3v10h10V9" />
            <path d="M9 2h5v5M14 2L7.5 8.5" />
          </svg>
        </button>
      </header>
      {ui && (
        <Banners
          ui={ui}
          now={now}
          onNav={(nav) => void openMain(nav)}
        />
      )}
      {error && (
        <div
          role="alert"
          className="banner sev-text-critical"
          style={{ display: "flex" }}
        >
          <span style={{ flex: 1 }}>{error}</span>
          <button
            type="button"
            aria-label="Dismiss error"
            onClick={() => setError(null)}
            style={{ background: "none", border: 0, color: "inherit" }}
          >
            ×
          </button>
        </div>
      )}
      <div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
        {events.length === 0 ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 10,
              padding: "48px 24px 24px",
              color: "var(--muted)",
            }}
          >
            <EyeIdle />
            <span>All caught up</span>
          </div>
        ) : (
          events.map((e) => <RecordRow key={e.id} event={e} onError={fail} />)
        )}
      </div>
      <VersionFooter />
    </div>
  );
}
