import type { Event } from "../api";

export interface Column {
  label: string;
  path: string;
}

export interface ProviderDef {
  scope?: { label: string; path: string };
  columns: Column[];
}

export const COMMON_COLUMNS: Column[] = [
  { label: "Time", path: "occurredUtc" },
  { label: "Type", path: "type" },
  { label: "Actor", path: "actor.displayName" },
  { label: "Title", path: "title" },
  { label: "Level", path: "level" },
];

// Keys are provider kinds (the factories' `kind()`).
export const PROVIDERS: Record<string, ProviderDef> = {
  ado: {
    scope: { label: "Repo", path: "repo.name" },
    columns: [
      { label: "PR", path: "pr.id" },
      { label: "Branch", path: "branch.shortName" },
      { label: "Run", path: "run.definition" },
      { label: "Result", path: "run.result" },
      { label: "Env", path: "deployment.environment" },
    ],
  },
  sentry: {
    scope: { label: "Project", path: "issue.project" },
    columns: [
      { label: "Issue", path: "issue.shortId" },
      { label: "Issue level", path: "issue.level" },
      { label: "Priority", path: "issue.priority" },
      { label: "Count", path: "issue.count" },
    ],
  },
  statuspage: {
    scope: { label: "Page", path: "data.page" },
    columns: [
      { label: "Name", path: "data.name" },
      { label: "Status", path: "data.status" },
      { label: "Impact", path: "data.impact" },
      { label: "To", path: "data.to" },
    ],
  },
  json: {
    scope: { label: "Watch", path: "data.label" },
    columns: [
      { label: "From", path: "data.from" },
      { label: "To", path: "data.to" },
      { label: "Op", path: "data.op" },
      { label: "Value", path: "data.value" },
    ],
  },
};

export function providerDef(id: string | null | undefined): ProviderDef {
  const def = id && Object.prototype.hasOwnProperty.call(PROVIDERS, id) ? PROVIDERS[id] : undefined;
  return {
    ...(def?.scope ? { scope: def.scope } : {}),
    columns: [...COMMON_COLUMNS, ...(def?.columns ?? [])],
  };
}

/** Display string for a dotted path into an event; empty when absent. */
export function valueAt(event: Event, path: string): string {
  let cur: unknown = event;
  for (const seg of path.split(".")) {
    if (cur === null || typeof cur !== "object") return "";
    cur = (cur as Record<string, unknown>)[seg];
  }
  if (cur === null || cur === undefined) return "";
  if (Array.isArray(cur)) return cur.map((v) => String(v)).join(", ");
  if (typeof cur === "object") return JSON.stringify(cur);
  return String(cur);
}
