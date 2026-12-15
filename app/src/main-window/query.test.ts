import { describe, expect, it } from "vitest";
import {
  formatQuery,
  hasToken,
  parseQuery,
  setToken,
  toggleToken,
} from "./query";

describe("parseQuery", () => {
  it("parses every token kind", () => {
    const p = parseQuery(
      'conn:work scope:repo-alpha type:pr.* type:run.failed level:alert actor:"Ada L" ' +
        "after:2026-12-01 before:2026-12-10 is:unviewed data.page:contoso hello world",
      "repo.name",
    );
    expect(p.scope).toBe("repo-alpha");
    expect(p.query).toEqual({
      connection: "work",
      types: ["pr.*", "run.failed"],
      levels: ["alert"],
      fields: [
        { path: "repo.name", value: "repo-alpha" },
        { path: "actor.displayName", value: "Ada L" },
        { path: "data.page", value: "contoso" },
      ],
      afterUtc: new Date(2026, 11, 1).toISOString(),
      beforeUtc: new Date(2026, 11, 11).toISOString(),
      unviewedOnly: true,
      text: "hello world",
    });
  });

  it("keeps invalid tokens as text", () => {
    const p = parseQuery("level:loud after:2026-13-40 is:read 1bad:x a:");
    expect(p.query).toEqual({
      text: "level:loud after:2026-13-40 is:read 1bad:x a:",
    });
  });

  it("keeps the raw scope without a scope path", () => {
    const p = parseQuery("scope:x");
    expect(p.scope).toBe("x");
    expect(p.query.fields).toBeUndefined();
  });

  it("round-trips", () => {
    const text =
      'conn:work scope:"repo alpha" type:pr.* level:pane actor:Ada data.page:contoso after:2026-12-01 before:2026-12-10 is:unviewed hello';
    const p = parseQuery(text, "repo.name");
    expect(formatQuery(p, "repo.name")).toBe(text);
    expect(parseQuery(formatQuery(p, "repo.name"), "repo.name")).toEqual(p);
  });
});

describe("token helpers", () => {
  it("sets, replaces and clears a token", () => {
    expect(setToken("foo", "conn", "a")).toBe("foo conn:a");
    expect(setToken("conn:a foo", "conn", "b c")).toBe('foo conn:"b c"');
    expect(setToken("conn:a foo", "conn", null)).toBe("foo");
  });

  it("toggles repeatable tokens", () => {
    const on = toggleToken("foo", "type", "pr.new");
    expect(on).toBe("foo type:pr.new");
    expect(hasToken(on, "type", "pr.new")).toBe(true);
    expect(toggleToken(on, "type", "pr.new")).toBe("foo");
    expect(hasToken("type:a", "type", "b")).toBe(false);
  });
});
