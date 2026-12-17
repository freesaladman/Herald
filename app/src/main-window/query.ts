import type { EventQuery, FieldFilter, Level } from "../api";

export interface ParsedQuery {
  query: EventQuery;
  /** Raw `scope:` value, kept even when no scope path is known. */
  scope?: string;
}

interface Token {
  raw: string;
  key: string | null;
  value: string;
  quoted: boolean;
}

const LEVELS: readonly Level[] = ["alert", "pane", "ignore"];
const PATH_RE = /^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*){0,5}$/;
const DATE_RE = /^(\d{4})-(\d{2})-(\d{2})$/;
const ACTOR_PATH = "actor.displayName";

function tokenize(text: string): Token[] {
  const out: Token[] = [];
  let i = 0;
  while (i < text.length) {
    if (/\s/.test(text[i])) {
      i++;
      continue;
    }
    let raw = "";
    let value = "";
    let key: string | null = null;
    let quoted = false;
    let inQuote = false;
    while (i < text.length && (inQuote || !/\s/.test(text[i]))) {
      const c = text[i];
      raw += c;
      if (inQuote && c === "\\" && i + 1 < text.length) {
        i++;
        raw += text[i];
        value += text[i];
      } else if (c === '"') {
        inQuote = !inQuote;
        quoted = true;
      } else if (c === ":" && !inQuote && key === null && !quoted) {
        key = value;
        value = "";
      } else {
        value += c;
      }
      i++;
    }
    if (key === "") key = null;
    out.push({ raw, key, value, quoted });
  }
  return out;
}

function parseDate(v: string): [number, number, number] | null {
  const m = DATE_RE.exec(v);
  if (!m) return null;
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const date = new Date(y, mo - 1, d);
  if (
    date.getFullYear() !== y ||
    date.getMonth() !== mo - 1 ||
    date.getDate() !== d
  ) {
    return null;
  }
  return [y, mo, d];
}

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

function localDate(d: Date): string {
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function push<T>(list: T[], v: T) {
  if (!list.includes(v)) list.push(v);
}

export function parseQuery(text: string, scopePath?: string): ParsedQuery {
  const query: EventQuery = {};
  let scope: string | undefined;
  const types: string[] = [];
  const levels: Level[] = [];
  const fields: FieldFilter[] = [];
  const words: string[] = [];

  for (const t of tokenize(text)) {
    const v = t.value;
    let used = false;
    if (t.key !== null && v !== "") {
      switch (t.key) {
        case "conn":
          query.connection = v;
          used = true;
          break;
        case "scope":
          scope = v;
          if (scopePath) fields.push({ path: scopePath, value: v });
          used = true;
          break;
        case "type":
          push(types, v);
          used = true;
          break;
        case "level":
          if ((LEVELS as readonly string[]).includes(v)) {
            push(levels, v as Level);
            used = true;
          }
          break;
        case "actor":
          fields.push({ path: ACTOR_PATH, value: v });
          used = true;
          break;
        case "after": {
          const d = parseDate(v);
          if (d) {
            query.afterUtc = new Date(d[0], d[1] - 1, d[2]).toISOString();
            used = true;
          }
          break;
        }
        case "before": {
          const d = parseDate(v);
          if (d) {
            query.beforeUtc = new Date(d[0], d[1] - 1, d[2] + 1).toISOString();
            used = true;
          }
          break;
        }
        case "is":
          if (v === "unviewed") {
            query.unviewedOnly = true;
            used = true;
          }
          break;
        default:
          if (PATH_RE.test(t.key)) {
            fields.push({ path: t.key, value: v });
            used = true;
          }
      }
    }
    if (!used) {
      const plain = t.key === null && t.quoted && t.raw.startsWith('"');
      words.push(plain ? v : t.raw);
    }
  }

  if (types.length) query.types = types;
  if (levels.length) query.levels = levels;
  if (fields.length) query.fields = fields;
  if (words.length) query.text = words.join(" ");
  return scope === undefined ? { query } : { query, scope };
}

function quote(v: string): string {
  return v === "" || /[\s"\\]/.test(v)
    ? `"${v.replace(/[\\"]/g, "\\$&")}"`
    : v;
}

function tok(key: string, value: string): string {
  return `${key}:${quote(value)}`;
}

export function formatQuery(p: ParsedQuery, scopePath?: string): string {
  const { query: q, scope } = p;
  const parts: string[] = [];
  if (q.connection) parts.push(tok("conn", q.connection));
  if (scope !== undefined) parts.push(tok("scope", scope));
  for (const t of q.types ?? []) parts.push(tok("type", t));
  for (const l of q.levels ?? []) parts.push(tok("level", l));
  for (const f of q.fields ?? []) {
    if (scope !== undefined && scopePath && f.path === scopePath) continue;
    parts.push(tok(f.path === ACTOR_PATH ? "actor" : f.path, f.value));
  }
  if (q.afterUtc) parts.push(`after:${localDate(new Date(q.afterUtc))}`);
  if (q.beforeUtc) {
    const d = new Date(new Date(q.beforeUtc).getTime() - 1);
    parts.push(`before:${localDate(d)}`);
  }
  if (q.unviewedOnly) parts.push("is:unviewed");
  if (q.text) parts.push(q.text);
  return parts.join(" ");
}

export function hasToken(text: string, key: string, value?: string): boolean {
  return tokenize(text).some(
    (t) => t.key === key && (value === undefined || t.value === value),
  );
}

/** Replaces every `key:` token with a single `key:value`, or removes them when value is null. */
export function setToken(
  text: string,
  key: string,
  value: string | null,
): string {
  const kept = tokenize(text)
    .filter((t) => t.key !== key)
    .map((t) => t.raw);
  if (value !== null) kept.push(tok(key, value));
  return kept.join(" ");
}

/** Adds `key:value` if absent, removes it if present (for repeatable keys). */
export function toggleToken(text: string, key: string, value: string): string {
  const tokens = tokenize(text);
  if (tokens.some((t) => t.key === key && t.value === value)) {
    return tokens
      .filter((t) => !(t.key === key && t.value === value))
      .map((t) => t.raw)
      .join(" ");
  }
  return [...tokens.map((t) => t.raw), tok(key, value)].join(" ");
}
