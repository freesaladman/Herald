import type { EventSettingValue, EventTypeRow } from "../api";

type Choice = "default" | EventSettingValue;

const CHOICES: Array<{ choice: Choice; label: string }> = [
  { choice: "default", label: "default" },
  { choice: "off", label: "off" },
  { choice: "ignore", label: "store only" },
  { choice: "pane", label: "pane" },
  { choice: "alert", label: "alert" },
];

const LEVEL_NAMES: Record<EventTypeRow["defaultLevel"], string> = {
  ignore: "store only",
  pane: "pane",
  alert: "alert",
};

interface Props {
  rows: EventTypeRow[];
  value: Record<string, EventSettingValue>;
  onChange: (next: Record<string, EventSettingValue>) => void;
}

export function EventTypesEditor({ rows, value, onChange }: Props) {
  const categories: Array<{ name: string; rows: EventTypeRow[] }> = [];
  for (const row of rows) {
    const group = categories.find((c) => c.name === row.category);
    if (group) group.rows.push(row);
    else categories.push({ name: row.category, rows: [row] });
  }
  const showStored = rows.some((r) => r.stored > 0);

  const setOne = (type: string, choice: Choice) => {
    const next = { ...value };
    if (choice === "default") delete next[type];
    else next[type] = choice;
    onChange(next);
  };

  const setGroup = (group: EventTypeRow[], choice: Choice) => {
    const next = { ...value };
    for (const row of group) {
      if (choice === "default") delete next[row.type];
      else next[row.type] = choice;
    }
    onChange(next);
  };

  return (
    <div className="event-types">
      {categories.map((cat) => (
        <section key={cat.name} className="event-types-group" aria-label={cat.name}>
          <div className="event-types-head">
            <h3 className="editor-heading">{cat.name}</h3>
            <div className="event-types-actions">
              <button
                type="button"
                className="btn-ghost"
                aria-label={`all default in ${cat.name}`}
                onClick={() => setGroup(cat.rows, "default")}
              >
                all default
              </button>
              <button
                type="button"
                className="btn-ghost"
                aria-label={`all off in ${cat.name}`}
                onClick={() => setGroup(cat.rows, "off")}
              >
                all off
              </button>
            </div>
          </div>
          {cat.rows.map((row) => {
            const current: Choice = value[row.type] ?? "default";
            return (
              <div key={row.type} className="event-types-row">
                <span className="event-types-name">{row.type}</span>
                {row.ruleCount > 0 && (
                  <span
                    className="muted"
                    title="A level set here overrides rules for this type."
                  >
                    {row.ruleCount} {row.ruleCount === 1 ? "rule" : "rules"}
                  </span>
                )}
                {showStored && (
                  <span className="muted event-types-stored" title="Stored events">
                    {row.stored}
                  </span>
                )}
                <div
                  className="view-switch"
                  role="radiogroup"
                  aria-label={`Level for ${row.type}`}
                >
                  {CHOICES.map(({ choice, label }) => (
                    <button
                      key={choice}
                      type="button"
                      role="radio"
                      aria-checked={current === choice}
                      onClick={() => current !== choice && setOne(row.type, choice)}
                    >
                      {choice === "default"
                        ? `default (${LEVEL_NAMES[row.defaultLevel]})`
                        : label}
                    </button>
                  ))}
                </div>
              </div>
            );
          })}
        </section>
      ))}
    </div>
  );
}
