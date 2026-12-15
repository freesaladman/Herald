import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ApiError,
  distinctValues,
  getUiState,
  onEventsAppended,
  onUnviewedChanged,
  queryEvents,
  querySubjects,
  type ConnectionStatus,
  type Event,
  type EventQuery,
  type Level,
  type SubjectGroup,
  type ValueCount,
} from "../api";
import { EventDetail } from "./EventDetail";
import { providerDef, valueAt } from "./providers";
import { hasToken, parseQuery, setToken, toggleToken } from "./query";

const GROUP_PAGE = 50;
const EVENT_PAGE = 50;
const DEBOUNCE_MS = 300;
const LEVELS: readonly Level[] = ["alert", "pane", "ignore"];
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

function cell(event: Event, path: string): string {
  const v = valueAt(event, path);
  return path === "occurredUtc" && v ? localTime(v) : v;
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

export function EventsView({ initialConnection, onSelectEvent }: Props) {
  const [connections, setConnections] = useState<ConnectionStatus[]>([]);
  const [text, setText] = useState(
    initialConnection ? setToken("", "conn", initialConnection) : "",
  );
  const [applied, setApplied] = useState(text);
  const [groups, setGroups] = useState<SubjectGroup[]>([]);
  const [loading, setLoading] = useState(true);
  const [moreLoading, setMoreLoading] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [scopeValues, setScopeValues] = useState<ValueCount[]>([]);
  const [typeValues, setTypeValues] = useState<ValueCount[]>([]);
  const [expanded, setExpanded] = useState<Record<string, Expanded>>({});
  const [selected, setSelected] = useState<Event | null>(null);
  const [pill, setPill] = useState<{ n: number; more: boolean }>({ n: 0, more: false });
  const [pillTick, setPillTick] = useState(0);
  const [reloadTick, setReloadTick] = useState(0);

  const listRef = useRef<HTMLDivElement>(null);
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
    if (text === applied) return;
    const t = setTimeout(() => setApplied(text), DEBOUNCE_MS);
    return () => clearTimeout(t);
  }, [text, applied]);

  const commit = (next: string) => {
    setText(next);
    setApplied(next);
  };

  const base = parseQuery(applied);
  const connectionId = base.query.connection ?? "";
  const provider =
    connections.find((c) => c.id === connectionId)?.provider ?? null;
  const def = providerDef(provider);
  const scopePath = def.scope?.path;
  const columns = def.columns;
  const parsed = parseQuery(applied, scopePath);
  const queryKey = JSON.stringify(parsed.query);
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
      const before = reset ? null : (prev?.events[prev.events.length - 1]?.seq ?? null);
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
        baselineRef.current = Math.max(0, ...g.map((x) => x.latest.seq ?? 0));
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
        ...g.map((x) => x.latest.seq ?? 0),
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

  const gridStyle = {
    gridTemplateColumns: `repeat(${columns.length}, minmax(0, 1fr)) 56px 72px 150px`,
  };
  const afterValue = tokenValue(applied, "after");
  const hasBefore = hasToken(applied, "before");

  return (
    <div className="events-view">
      <nav className="events-rail" aria-label="Connections">
        <button
          type="button"
          className={connectionId === "" ? "rail-item rail-active" : "rail-item"}
          aria-pressed={connectionId === ""}
          onClick={() => commit(setToken(setToken(text, "conn", null), "scope", null))}
        >
          All
        </button>
        {connections.map((c) => (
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
      </nav>
      <div className="events-main">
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
          <div className="chip-group" role="group" aria-label="Date range">
            {PRESETS.map((p) => (
              <button
                key={p.label}
                type="button"
                className="chip"
                aria-pressed={afterValue === daysAgo(p.days) && !hasBefore}
                onClick={() =>
                  commit(setToken(setToken(text, "before", null), "after", daysAgo(p.days)))
                }
              >
                {p.label}
              </button>
            ))}
            <button
              type="button"
              className="chip"
              aria-pressed={afterValue === "" && !hasBefore}
              onClick={() =>
                commit(setToken(setToken(text, "before", null), "after", null))
              }
            >
              all
            </button>
          </div>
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
          <div className="chip-group" role="group" aria-label="Level">
            {LEVELS.map((l) => (
              <button
                key={l}
                type="button"
                className="chip"
                aria-pressed={hasToken(applied, "level", l)}
                onClick={() => commit(toggleToken(text, "level", l))}
              >
                {l}
              </button>
            ))}
          </div>
          <div className="chip-group" role="group" aria-label="Type">
            {typeValues.slice(0, 12).map((t) => (
              <button
                key={t.value}
                type="button"
                className="chip"
                aria-pressed={hasToken(applied, "type", t.value)}
                onClick={() => commit(toggleToken(text, "type", t.value))}
              >
                {t.value}
              </button>
            ))}
          </div>
          <input
            type="text"
            className="events-search"
            aria-label="Search events"
            placeholder="search, key:value tokens"
            value={text}
            onChange={(e) => setText(e.target.value)}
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
              {columns.map((c) => (
                <span key={c.path}>{c.label}</span>
              ))}
              <span>Events</span>
              <span>Unviewed</span>
              <span>Last activity</span>
            </div>
          )}
          {groups.map((g) => {
            const open = expanded[g.subjectKey];
            return (
              <div key={g.subjectKey} className="events-group">
                <button
                  type="button"
                  className="events-grid events-group-row"
                  style={gridStyle}
                  aria-expanded={!!open}
                  onClick={() => toggleGroup(g.subjectKey)}
                >
                  {columns.map((c) => (
                    <span key={c.path} title={cell(g.latest, c.path)}>
                      {cell(g.latest, c.path)}
                    </span>
                  ))}
                  <span>{g.count}</span>
                  <span>{g.unviewed > 0 ? g.unviewed : ""}</span>
                  <span>{localTime(g.lastUtc)}</span>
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
                        {columns.map((c) => (
                          <span key={c.path} title={cell(ev, c.path)}>
                            {cell(ev, c.path)}
                          </span>
                        ))}
                        <span />
                        <span />
                        <span />
                      </button>
                    ))}
                    {open.loading && <div className="muted">loading</div>}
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

        <div className="events-detail" data-testid="event-detail-mount">
          {selected ? (
            <EventDetail event={selected} />
          ) : (
            <div className="muted">select an event</div>
          )}
        </div>
      </div>
    </div>
  );
}
