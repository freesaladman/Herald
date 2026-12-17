import { describe, expect, it } from "vitest";
import type { Event } from "../api";
import { COMMON_COLUMNS, providerDef, valueAt } from "./providers";

const ev = {
  title: "T",
  actor: { displayName: "Ada" },
  repo: { name: "repo-alpha" },
  pr: null,
  data: { components: ["a", "b"], n: 3, nested: { x: 1 } },
} as unknown as Event;

describe("providerDef", () => {
  it("returns common columns and no scope for unknown ids", () => {
    const d = providerDef("nope");
    expect(d.scope).toBeUndefined();
    expect(d.columns).toEqual(COMMON_COLUMNS);
    expect(providerDef("toString").scope).toBeUndefined();
  });

  it("adds the provider scope and columns", () => {
    const d = providerDef("ado");
    expect(d.scope?.path).toBe("repo.name");
    expect(d.columns.length).toBeGreaterThan(COMMON_COLUMNS.length);
  });
});

describe("valueAt", () => {
  it("formats values by dotted path", () => {
    expect(valueAt(ev, "actor.displayName")).toBe("Ada");
    expect(valueAt(ev, "data.components")).toBe("a, b");
    expect(valueAt(ev, "data.n")).toBe("3");
    expect(valueAt(ev, "data.nested")).toBe('{"x":1}');
    expect(valueAt(ev, "pr.id")).toBe("");
    expect(valueAt(ev, "missing.deep")).toBe("");
  });
});
