import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type PointerEvent,
} from "react";
import {
  ApiError,
  distinctValues,
  getUiState,
  listProviders,
  onEventsAppended,
  onUnviewedChanged,
  queryEvents,
  querySubjects,
  type ConnectionStatus,
  type EventCursor,
  type Event,
  type EventQuery,
  type ProviderDescriptor,
  type Level,
  type SubjectGroup,
  type ValueCount,
} from "../api";
import { relativeTime } from "../pane/RecordRow";
import { EventDetail } from "./EventDetail";
import { COMMON_COLUMNS, providerDef, valueAt, type Column } from "./providers";
import { hasToken, parseQuery, setToken, toggleToken } from "./query";

const GROUP_PAGE = 50;
const EVENT_PAGE = 50;
const DEBOUNCE_MS = 300;
const LOADING_DELAY_MS = 200;
const RAIL_KEY = "herald.main.railWidth";
const DETAIL_KEY = "herald.main.detailHeight";
const RAIL_MIN = 140;
const RAIL_MAX = 480;
const RAIL_DEFAULT = 180;
const DETAIL_MIN = 120;
const DETAIL_MAX_FRACTION = 0.7;
const DETAIL_DEFAULT = 200;
const KEY_STEP = 16;
const LEVELS: readonly Level[] = ["alert", "pane", "ignore"];
const LEVEL_GLYPH: Record<Level, string> = { alert: "\u25CF", pane: "\u25CB", ignore: "\u00B7" };
const PRESETS = [
  { label: "1d", days: 1 },
  { label: "7d", days: 7 },
  { label: "30d", days: 30 },
] as const;

function message(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : String(e);
}

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

function daysAgo(days: number): string {
  const d = new Date();
  d.setDate(d.getDate() - days);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function tokenValue(text: string, key: string): string {
  const all = [...text.matchAll(new RegExp(`(?:^|\\s)${key}:(\\S+)`, "g"))];
  return all.length ? all[all.length - 1][1] : "";
}

function localTime(utc: string): string {
  const d = new Date(utc);
  return Number.isNaN(d.getTime()) ? utc : d.toLocaleString();
}

function EventCells({
  event,
  when,
  columns,
  last,
}: {
  event: Event;
  when: string;
  columns: Column[];
  last: ReactNode;
}) {
  return (
    <>
      <span className={"ev-glyph ev-glyph-" + event.level} aria-hidden="true">
        {LEVEL_GLYPH[event.level]}
      </span>
      <span className="ev-when" title={localTime(when)}>
        {relativeTime(when)}
      </span>
      <span className="ev-title" title={event.title}>
        {event.title}
      </span>
      {columns.map((c) => (
        <span key={c.path} title={cell(event, c.path)}>
          {cell(event, c.path)}
        </span>
      ))}
      <span title={event.type}>{event.type}</span>
      <span title={event.actor.displayName}>{event.actor.displayName}</span>
      <span className="ev-count">{last}</span>
    </>
  );
}

function cell(event: Event, path: string): string {
  const v = valueAt(event, path);
  return path === "occurredUtc" && v ? localTime(v) : v;
}

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, v));
}

function readSize(key: string, fallback: number): number {
  try {
    const n = Number(localStorage.getItem(key));
    return Number.isFinite(n) && n > 0 ? n : fallback;
  } catch {
    return fallback;
  }
}

function saveSize(key: string, value: number) {
  try {
    localStorage.setItem(key, String(Math.round(value)));
  } catch {
    // storage unavailable; the size just won't persist
  }
}

interface SeparatorProps {
  label: string;
  orientation: "vertical" | "horizontal";
  value: number;
  min: number;
  max: number;
  onResize: (next: number) => void;
  /** True when the handle sits on the leading edge of the pane it resizes. */
  leading?: boolean;
}

// A vertical separator splits left/right (width); a horizontal one splits top/bottom (height).
function Separator({ label, orientation, value, min, max, onResize, leading }: SeparatorProps) {
  const drag = useRef<{ start: number; value: number } | null>(null);
  const vertical = orientation === "vertical";
  const sign = leading ? -1 : 1;
  const axis = (e: PointerEvent) => (vertical ? e.clientX : e.clientY);

  const onKeyDown = (e: KeyboardEvent) => {
    const grow = vertical ? "ArrowRight" : "ArrowUp";
    const shrink = vertical ? "ArrowLeft" : "ArrowDown";
    if (e.key !== grow && e.key !== shrink) return;
    e.preventDefault();
    onResize(clamp(value + (e.key === grow ? KEY_STEP : -KEY_STEP), min, max));
  };

  return (
    <div
      role="separator"
      tabIndex={0}
      className={vertical ? "pane-sep pane-sep-v" : "pane-sep pane-sep-h"}
      aria-label={label}
      aria-orientation={orientation}
      aria-valuenow={Math.round(value)}
      aria-valuemin={min}
      aria-valuemax={Number.isFinite(max) ? Math.round(max) : undefined}
      onKeyDown={onKeyDown}
      onPointerDown={(e) => {
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { start: axis(e), value };
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (d) onResize(clamp(d.value + sign * (axis(e) - d.start), min, max));
      }}
      onPointerUp={() => {
        drag.current = null;
      }}
      onPointerCancel={() => {
        drag.current = null;
      }}
    />
  );
}

// Fast loads never flash the line, which would pop in and shift the rows below it.
function DelayedLoading() {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setShown(true), LOADING_DELAY_MS);
    return () => clearTimeout(t);
  }, []);
  return shown ? <div className="muted">loading</div> : null;
}

interface Expanded {
  events: Event[];
  done: boolean;
  loading: boolean;
  error: string | null;
}

interface Props {
  initialConnection?: string | null;
  onSelectEvent?: (event: Event | null) => void;
}

// No `repeat()`: repeat(0, ...) is invalid CSS and the browser drops the declaration.
export function gridTemplate(providerColumns: number): string {
  const extra = Array.from({ length: providerColumns }, () => "minmax(0, 1fr)");
  return ["16px", "36px", "minmax(0, 2fr)", ...extra, "minmax(0, 1fr)", "minmax(0, 1fr)", "72px"].join(" ");
}

export function EventsView({ initialConnection, onSelectEvent }: Props) {
  const [connections, setConnections] = useState<ConnectionStatus[]>([]);
  // Chip, rail and date state lives in a hidden token string (see query.ts); the filter box is separate plain text.
  const [applied, setApplied] = useState(
    initialConnection ? setToken("", "conn", initialConnection) : "",
  );
  const [filter, setFilter] = useState("");
  const [appliedFilter, setAppliedFilter] = useState("");
  const [railWidth, setRailWidth] = useState(() =>
    clamp(readSize(RAIL_KEY, RAIL_DEFAULT), RAIL_MIN, RAIL_MAX),
  );
  const [detailHeight, setDetailHeight] = useState(() =>
    Math.max(DETAIL_MIN, readSize(DETAIL_KEY, DETAIL_DEFAULT)),
  );
  const [viewHeight, setViewHeight] = useState(0);
  const [groups, setGroups] = useState<SubjectGroup[]>([]);
  const [loading, setLoading] = useState(true);
  const [moreLoading, setMoreLoading] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [scopeValues, setScopeValues] = useState<ValueCount[]>([]);
  const [providers, setProviders] = useState<ProviderDescriptor[]>([]);
  const [rangeOpen, setRangeOpen] = useState(false);
  const [typeValues, setTypeValues] = useState<ValueCount[]>([]);
  const [expanded, setExpanded] = useState<Record<string, Expanded>>({});
  const [selected, setSelected] = useState<Event | null>(null);
  const [pill, setPill] = useState<{ n: number; more: boolean }>({ n: 0, more: false });
  const [pillTick, setPillTick] = useState(0);
  const [reloadTick, setReloadTick] = useState(0);

  const listRef = useRef<HTMLDivElement>(null);
  const mainRef = useRef<HTMLDivElement>(null);
  const reqRef = useRef(0);
  const loadedKeyRef = useRef<string | null>(null);
  const scrolledRef = useRef(false);
  const pagedRef = useRef(false);
  const eventsReqRef = useRef<Record<string, number>>({});
  const baselineRef = useRef(0);
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;

  useEffect(() => {
    let cancelled = false;
    getUiState()
      .then((s) => !cancelled && setConnections(s.connections))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    listProviders()
      .then((p) => !cancelled && setProviders(p ?? []))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (filter === appliedFilter) return;
    const t = setTimeout(() => setAppliedFilter(filter.trim()), DEBOUNCE_MS);
    return () => clearTimeout(t);
  }, [filter, appliedFilter]);

  useEffect(() => {
    const el = mainRef.current;
    if (!el) return;
    const measure = () => setViewHeight(el.getBoundingClientRect().height);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const commit = setApplied;
  const text = applied;

  const base = parseQuery(applied);
  const connectionId = base.query.connection ?? "";
  const provider =
    connections.find((c) => c.id === connectionId)?.provider ?? null;
  const def = providerDef(provider);
  const scopePath = def.scope?.path;
  const columns = def.columns.filter((c) => !COMMON_COLUMNS.some((k) => k.path === c.path));
  const parsed = parseQuery(applied, scopePath);
  const queryKey = JSON.stringify(
    appliedFilter ? { ...parsed.query, text: appliedFilter } : parsed.query,
  );
  const query = useMemo(() => JSON.parse(queryKey) as EventQuery, [queryKey]);

  useEffect(() => {
    let cancelled = false;
    const conn = connectionId || null;
    const load = (path: string, set: (v: ValueCount[]) => void) =>
      distinctValues(conn, path, 200)
        .then((v) => !cancelled && set(v))
        .catch(() => !cancelled && set([]));
    if (conn && scopePath) void load(scopePath, setScopeValues);
    else setScopeValues([]);
    void load("type", setTypeValues);
    return () => {
      cancelled = true;
    };
  }, [connectionId, scopePath]);

  const loadEvents = useCallback(
    async (key: string, reset: boolean) => {
      const token = (eventsReqRef.current[key] ?? 0) + 1;
      eventsReqRef.current[key] = token;
      const prev = expandedRef.current[key];
      const last = reset ? undefined : prev?.events[prev.events.length - 1];
      const before: EventCursor | null =
        last?.seq != null ? { occurredUtc: last.occurredUtc, seq: last.seq } : null;
      setExpanded((m) => ({
        ...m,
        [key]: {
          events: prev?.events ?? [],
          done: prev?.done ?? false,
          loading: true,
          error: null,
        },
      }));
      try {
        const got = await queryEvents(
          { ...query, subjectKey: key },
          before,
          EVENT_PAGE,
        );
        if (eventsReqRef.current[key] !== token) return;
        setExpanded((m) => {
          if (!m[key]) return m;
          return {
            ...m,
            [key]: {
              events: reset ? got : [...m[key].events, ...got],
              done: got.length < EVENT_PAGE,
              loading: false,
              error: null,
            },
          };
        });
      } catch (e) {
        if (eventsReqRef.current[key] !== token) return;
        setExpanded((m) =>
          m[key] ? { ...m, [key]: { ...m[key], loading: false, error: message(e) } } : m,
        );
      }
    },
    [query],
  );

  useEffect(() => {
    const id = ++reqRef.current;
    setLoading(true);
    setError(null);
    querySubjects(query, 0, GROUP_PAGE)
      .then((g) => {
        if (id !== reqRef.current) return;
        setGroups(g);
        setDone(g.length < GROUP_PAGE);
        setLoading(false);
        setPill({ n: 0, more: false });
        setPillTick(0);
        pagedRef.current = false;
        baselineRef.current = Math.max(0, ...g.map((x) => x.maxSeq ?? 0));
        if (loadedKeyRef.current === queryKey) {
          for (const key of Object.keys(expandedRef.current)) void loadEvents(key, true);
        }
        loadedKeyRef.current = queryKey;
      })
      .catch((e) => {
        if (id !== reqRef.current) return;
        setError(message(e));
        setLoading(false);
      });
  }, [query, queryKey, reloadTick, loadEvents]);

  // Filter changes start a fresh list.
  useEffect(() => {
    setExpanded({});
    setSelected(null);
    if (listRef.current) listRef.current.scrollTop = 0;
    scrolledRef.current = false;
  }, [queryKey]);

  useEffect(() => {
    onSelectEvent?.(selected);
  }, [selected, onSelectEvent]);

  // New events and read-state changes both refresh the first page, or only the pill once scrolled or paged.
  useEffect(() => {
    let cancelled = false;
    const unlisten: Array<() => void> = [];
    const refresh = () => {
      if (scrolledRef.current || pagedRef.current) {
        setPillTick((t) => t + 1);
      } else {
        setReloadTick((t) => t + 1);
      }
    };
    for (const subscribe of [onEventsAppended, onUnviewedChanged]) {
      subscribe(refresh)
        .then((u) => {
          if (cancelled) u();
          else unlisten.push(u);
        })
        .catch(() => {});
    }
    return () => {
      cancelled = true;
      for (const u of unlisten) u();
    };
  }, []);

  // The appended payload is store-wide, so count matching events by querying.
  useEffect(() => {
    if (pillTick === 0) return;
    let cancelled = false;
    const t = setTimeout(() => {
      queryEvents(query, null, EVENT_PAGE)
        .then((evs) => {
          if (cancelled) return;
          const n = evs.filter((e) => (e.seq ?? 0) > baselineRef.current).length;
          setPill({ n, more: evs.length >= EVENT_PAGE && n === evs.length });
        })
        .catch(() => {});
    }, DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [pillTick, query]);

  const loadMore = async () => {
    const id = reqRef.current;
    setMoreLoading(true);
    try {
      const g = await querySubjects(query, groups.length, GROUP_PAGE);
      if (id !== reqRef.current) return;
      pagedRef.current = true;
      baselineRef.current = Math.max(
        baselineRef.current,
        ...g.map((x) => x.maxSeq ?? 0),
      );
      setGroups((cur) => {
        const seen = new Set(cur.map((x) => x.subjectKey));
        return [...cur, ...g.filter((x) => !seen.has(x.subjectKey))];
      });
      setDone(g.length < GROUP_PAGE);
    } catch (e) {
      if (id === reqRef.current) setError(message(e));
    } finally {
      setMoreLoading(false);
    }
  };

  const toggleGroup = (key: string) => {
    if (expanded[key]) {
      setExpanded((m) => {
        const rest = { ...m };
        delete rest[key];
        return rest;
      });
    } else {
      setExpanded((m) => ({
        ...m,
        [key]: { events: [], done: false, loading: true, error: null },
      }));
      void loadEvents(key, true);
    }
  };

  const refreshNow = () => {
    if (listRef.current) listRef.current.scrollTop = 0;
    scrolledRef.current = false;
    setReloadTick((t) => t + 1);
  };

  const detailMax = viewHeight > 0 ? viewHeight * DETAIL_MAX_FRACTION : Infinity;
  const detailShown = Math.max(DETAIL_MIN, Math.min(detailHeight, detailMax));
  const resizeRail = (n: number) => {
    setRailWidth(n);
    saveSize(RAIL_KEY, n);
  };
  const resizeDetail = (n: number) => {
    setDetailHeight(n);
    saveSize(DETAIL_KEY, n);
  };

  const gridStyle = {
    gridTemplateColumns: gridTemplate(columns.length),
  };
  const afterValue = tokenValue(applied, "after");
  const hasBefore = hasToken(applied, "before");
  const presetDays = PRESETS.find((p) => afterValue === daysAgo(p.days))?.days;
  const customRange = hasBefore || (afterValue !== "" && presetDays === undefined);
  const showRange = rangeOpen || customRange;
  const noRange = afterValue === "" && !hasBefore;
  const typeValue = tokenValue(applied, "type");
  const railGroups: Array<{ provider: string; label: string; items: ConnectionStatus[] }> = [];
  for (const c of connections) {
    let g = railGroups.find((x) => x.provider === c.provider);
    if (!g) {
      const label = providers.find((p) => p.kind === c.provider)?.displayName ?? c.provider;
      g = { provider: c.provider, label: label.toUpperCase(), items: [] };
      railGroups.push(g);
    }
    g.items.push(c);
  }
  const pickPreset = (days: number | null) => {
    setRangeOpen(false);
    commit(
      setToken(setToken(text, "before", null), "after", days === null ? null : daysAgo(days)),
    );
  };

  return (
    <div className="events-view">
      <nav
        className="events-rail"
        aria-label="Connections"
        style={{ width: railWidth }}
      >
        <div className="rail-heading">SOURCES</div>
        <button
          type="button"
          className={connectionId === "" ? "rail-item rail-active" : "rail-item"}
          aria-pressed={connectionId === ""}
          onClick={() => commit(setToken(setToken(text, "conn", null), "scope", null))}
        >
          all
        </button>
        {railGroups.map((g) => (
          <div key={g.provider} role="group" aria-label={g.label}>
            <div className="rail-group" aria-hidden="true">
              {g.label}
            </div>
            {g.items.map((c) => (
              <button
                key={c.id}
                type="button"
                className={connectionId === c.id ? "rail-item rail-active" : "rail-item"}
                aria-pressed={connectionId === c.id}
                onClick={() =>
                  commit(setToken(setToken(text, "conn", c.id), "scope", null))
                }
              >
                {c.id}
              </button>
            ))}
          </div>
        ))}
      </nav>
      <Separator
        label="Resize connections"
        orientation="vertical"
        value={railWidth}
        min={RAIL_MIN}
        max={RAIL_MAX}
        onResize={resizeRail}
      />
      <div className="events-main" ref={mainRef}>
        <div className="events-bar">
          {def.scope && connectionId && (
            <select
              aria-label={def.scope.label}
              value={base.scope ?? ""}
              onChange={(e) =>
                commit(setToken(text, "scope", e.target.value || null))
              }
            >
              <option value="">{`All ${def.scope.label.toLowerCase()}s`}</option>
              {scopeValues.map((v) => (
                <option key={v.value} value={v.value}>
                  {`${v.value} (${v.count})`}
                </option>
              ))}
            </select>
          )}
          <div className="seg-group" role="group" aria-label="Date range">
            {PRESETS.map((p) => (
              <button
                key={p.label}
                type="button"
                className="seg"
                aria-pressed={presetDays === p.days && !hasBefore && !rangeOpen}
                onClick={() => pickPreset(p.days)}
              >
                {p.label}
              </button>
            ))}
            <button
              type="button"
              className="seg"
              aria-pressed={noRange && !rangeOpen}
              onClick={() => pickPreset(null)}
            >
              all
            </button>
            <button
              type="button"
              className="seg"
              aria-pressed={showRange}
              onClick={() => setRangeOpen(true)}
            >
              range
            </button>
          </div>
          {showRange && (
            <>
              <label className="date-field">
                after
                <input
                  type="date"
                  aria-label="After date"
                  value={afterValue}
                  onChange={(e) => commit(setToken(text, "after", e.target.value || null))}
                />
              </label>
              <label className="date-field">
                before
                <input
                  type="date"
                  aria-label="Before date"
                  value={tokenValue(applied, "before")}
                  onChange={(e) => commit(setToken(text, "before", e.target.value || null))}
                />
              </label>
            </>
          )}
          <div className="tog-group" role="group" aria-label="Level">
            {LEVELS.map((l) => (
              <button
                key={l}
                type="button"
                className="tog"
                aria-pressed={hasToken(applied, "level", l)}
                onClick={() => commit(toggleToken(text, "level", l))}
              >
                <span aria-hidden="true">{LEVEL_GLYPH[l]} </span>
                {l}
              </button>
            ))}
          </div>
          <select
            aria-label="Type"
            value={typeValue}
            onChange={(e) => commit(setToken(text, "type", e.target.value || null))}
          >
            <option value="">type: any</option>
            {typeValue && !typeValues.some((t) => t.value === typeValue) && (
              <option value={typeValue}>{typeValue}</option>
            )}
            {typeValues.map((t) => (
              <option key={t.value} value={t.value}>
                {`${t.value} (${t.count})`}
              </option>
            ))}
          </select>
          <input
            type="text"
            className="events-search"
            aria-label="Filter"
            placeholder="filter titles..."
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
        </div>

        {pill.n > 0 && (
          <button type="button" className="new-pill" onClick={refreshNow}>
            {`${pill.n}${pill.more ? "+" : ""} new`}
          </button>
        )}

        <div
          className="events-list"
          ref={listRef}
          onScroll={(e) => {
            scrolledRef.current = e.currentTarget.scrollTop > 0;
          }}
        >
          {error && (
            <div className="events-error" role="alert">
              {error}
            </div>
          )}
          {loading && groups.length === 0 && <div className="muted">loading</div>}
          {!loading && !error && groups.length === 0 && (
            <div className="muted">no events match</div>
          )}
          {groups.length > 0 && (
            <div className="events-grid events-head" style={gridStyle}>
              <span />
              <span>Updated</span>
              <span>Title</span>
              {columns.map((c) => (
                <span key={c.path}>{c.label}</span>
              ))}
              <span>Type</span>
              <span>Actor</span>
              <span>Events</span>
            </div>
          )}
          {groups.map((g) => {
            const open = expanded[g.subjectKey];
            return (
              <div key={g.subjectKey} className="events-group">
                <button
                  type="button"
                  className={open ? "events-grid events-group-row events-group-open" : "events-grid events-group-row"}
                  style={gridStyle}
                  aria-expanded={!!open}
                  onClick={() => toggleGroup(g.subjectKey)}
                >
                  <EventCells
                    event={g.latest}
                    when={g.lastUtc}
                    columns={columns}
                    last={
                      <>
                        {g.count}
                        {g.unviewed > 0 && <span className="ev-new">new</span>}
                      </>
                    }
                  />
                </button>
                {open && (
                  <div className="events-children">
                    {open.events.map((ev) => (
                      <button
                        key={ev.id}
                        type="button"
                        className={
                          selected?.id === ev.id
                            ? "events-grid events-child events-selected"
                            : "events-grid events-child"
                        }
                        style={gridStyle}
                        aria-pressed={selected?.id === ev.id}
                        onClick={() => setSelected(ev)}
                      >
                        <EventCells event={ev} when={ev.occurredUtc} columns={columns} last={null} />
                      </button>
                    ))}
                    {open.loading && <DelayedLoading />}
                    {open.error && (
                      <div className="events-error" role="alert">
                        {open.error}
                      </div>
                    )}
                    {!open.done && !open.loading && open.events.length > 0 && (
                      <button
                        type="button"
                        className="btn btn-ghost btn-muted"
                        onClick={() => void loadEvents(g.subjectKey, false)}
                      >
                        [load more events]
                      </button>
                    )}
                  </div>
                )}
              </div>
            );
          })}
          {!done && groups.length > 0 && (
            <button
              type="button"
              className="btn btn-ghost btn-muted"
              disabled={moreLoading}
              onClick={() => void loadMore()}
            >
              [load more]
            </button>
          )}
        </div>

        <Separator
          label="Resize detail"
          orientation="horizontal"
          value={detailShown}
          min={DETAIL_MIN}
          max={detailMax}
          leading
          onResize={resizeDetail}
        />
        <div
          className="events-detail"
          data-testid="event-detail-mount"
          style={{ height: detailShown }}
          onKeyDown={(e) => {
            if (e.key === "Escape" && selected) setSelected(null);
          }}
        >
          {selected ? (
            <EventDetail
              event={selected}
              connection={query.connection ?? null}
              group={groups.find((g) => g.subjectKey === selected.subjectKey) ?? null}
              onClose={() => setSelected(null)}
            />
          ) : (
            <div className="muted">select an event</div>
          )}
        </div>
      </div>
    </div>
  );
}
