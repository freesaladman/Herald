import type { EventSettingValue, EventTypeRow } from "../api";

const CHOICES: EventSettingValue[] = ["off", "ignore", "pane", "alert"];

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

  const setOne = (row: EventTypeRow, choice: EventSettingValue) => {
    onChange({ ...value, [row.type]: choice });
  };

  const setGroup = (group: EventTypeRow[], choice: EventSettingValue | null) => {
    const next = { ...value };
    for (const row of group) {
      if (choice === null) delete next[row.type];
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
                aria-label={`reset in ${cat.name}`}
                onClick={() => setGroup(cat.rows, null)}
              >
                reset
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
            const current: EventSettingValue = value[row.type] ?? row.defaultLevel;
            return (
              <div key={row.type} className="event-types-row">
                <span className="event-types-name">{row.type}</span>
                {row.ruleCount > 0 && (
                  <span
                    className="muted"
                    title="Rules set this type's level until you pick one here; reset hands it back."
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
                  {CHOICES.map((choice) => (
                    <button
                      key={choice}
                      type="button"
                      role="radio"
                      aria-checked={current === choice}
                      onClick={() => setOne(row, choice)}
                    >
                      {choice}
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
