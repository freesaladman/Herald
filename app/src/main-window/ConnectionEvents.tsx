import { useCallback, useEffect, useState } from "react";
import {
  getEventTypes,
  setConnectionEvents,
  type EventSettingValue,
  type EventTypes,
} from "../api";
import { errorMessage, useEscape } from "../pane/ConnectionWizard";
import { SubHeader } from "../pane/SubHeader";
import { DelayedLoading } from "./DelayedLoading";
import { EventTypesEditor } from "./EventTypesEditor";

type EventMap = Record<string, EventSettingValue>;

interface Props {
  connectionId: string;
  provider: string;
  providerName: string;
  onClose: () => void;
}

function seed(catalogue: EventTypes): EventMap {
  const map: EventMap = {};
  for (const row of catalogue.types) {
    if (row.setting !== null) map[row.type] = row.setting;
  }
  return map;
}

function sameMap(a: EventMap, b: EventMap): boolean {
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length && keys.every((k) => a[k] === b[k])
  );
}

export function ConnectionEvents({
  connectionId,
  provider,
  providerName,
  onClose,
}: Props) {
  const [catalogue, setCatalogue] = useState<EventTypes | null>(null);
  const [saved, setSaved] = useState<EventMap>({});
  const [value, setValue] = useState<EventMap>({});
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const apply = useCallback((next: EventTypes) => {
    const map = seed(next);
    setCatalogue(next);
    setSaved(map);
    setValue(map);
  }, []);

  useEffect(() => {
    let live = true;
    getEventTypes(provider, connectionId)
      .then((next) => {
        if (live) apply(next);
      })
      .catch((e) => {
        if (live) setError(errorMessage(e));
      });
    return () => {
      live = false;
    };
  }, [provider, connectionId, apply]);

  useEscape(onClose);

  const dirty = !sameMap(value, saved);

  const save = async () => {
    setSaving(true);
    try {
      await setConnectionEvents(connectionId, value);
      apply(await getEventTypes(provider, connectionId));
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  };

  const paused = catalogue?.pausedSources ?? [];

  return (
    <div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
      <SubHeader backLabel="Back to connections" onBack={onClose}>
        events · {providerName} · <strong>{connectionId}</strong>
      </SubHeader>
      {catalogue === null && error === null && (
        <DelayedLoading label="loading event types" />
      )}
      {catalogue !== null && (
        <>
          {paused.length > 0 && (
            <div className="sev-text-warn">
              Polling paused: {paused.join(", ")}
            </div>
          )}
          <EventTypesEditor
            rows={catalogue.types}
            value={value}
            onChange={setValue}
          />
          <p className="muted">
            Off: not stored; a source whose types are all off is not polled.
            Turning a type back on applies to new activity.
          </p>
        </>
      )}
      {error && (
        <div className="detail-error editor-error" role="alert">
          {error}
        </div>
      )}
      {catalogue !== null && (
        <div className="editor-foot">
          <button
            type="button"
            className="btn"
            disabled={!dirty || saving}
            onClick={() => void save()}
          >
            save
          </button>
          <button
            type="button"
            className="btn-ghost btn-muted editor-cancel"
            disabled={!dirty || saving}
            onClick={() => setValue(saved)}
          >
            cancel
          </button>
        </div>
      )}
    </div>
  );
}
