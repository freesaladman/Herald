import { useEffect, useRef, useState, type CSSProperties } from "react";
import {
  clearSecret,
  listConnections,
  listProviders,
  removeConnection,
  setSecret,
  testConnection,
  type AuthState,
  type ConnectionStatus,
} from "../api";
import { ConnectionEvents } from "../main-window/ConnectionEvents";
import { ConnectionWizard, errorMessage, useEscape } from "./ConnectionWizard";
import { SubHeader } from "./SubHeader";

const CONFIRM_MS = 3000;

const stateTone: Record<AuthState, string> = {
  ok: "conn-ok",
  missing: "conn-bad",
  invalid: "conn-bad",
  unknown: "conn-muted",
};

const section: CSSProperties = {
  padding: "8px 12px",
  borderBottom: "1px solid var(--border)",
  display: "flex",
  flexDirection: "column",
  gap: 6,
};

const note: CSSProperties = { fontSize: 12, color: "var(--muted)" };

function ConfirmRemove({
  id,
  onCancel,
  onConfirm,
}: {
  id: string;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEscape(onCancel);
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => cancelRef.current?.focus(), []);
  return (
    <div className="dialog-backdrop">
      <div className="dialog" role="alertdialog" aria-label="Confirm removal">
        <div>
          Remove connection <strong>{id}</strong>? Its stored secret is deleted
          too.
        </div>
        <div className="wizard-actions">
          <button
            ref={cancelRef}
            type="button"
            className="btn btn-ghost btn-bordered"
            aria-label="Cancel"
            onClick={onCancel}
          >
            cancel
          </button>
          <button
            type="button"
            className="btn btn-danger"
            aria-label="Remove"
            onClick={onConfirm}
          >
            remove
          </button>
        </div>
      </div>
    </div>
  );
}

function ConnectionCard({
  connection: c,
  providerName,
  secretsNative,
  onEdit,
  onEvents,
  onRemove,
}: {
  connection: ConnectionStatus;
  providerName: string;
  secretsNative: boolean;
  onEdit: () => void;
  onEvents: () => void;
  onRemove: () => void;
}) {
  const [secret, setSecretValue] = useState("");
  const [message, setMessage] = useState<{
    text: string;
    tone: "success" | "critical" | "muted";
  } | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [replacing, setReplacing] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(() => () => clearTimeout(timer.current), []);

  const run = async (
    action: () => Promise<string>,
    tone: "success" | "muted" = "success",
  ): Promise<boolean> => {
    try {
      setMessage({ text: await action(), tone });
      return true;
    } catch (e) {
      setMessage({ text: errorMessage(e), tone: "critical" });
      return false;
    }
  };

  const save = (e: React.FormEvent) => {
    e.preventDefault();
    const value = secret;
    if (value === "") return;
    void run(async () => {
      await setSecret(c.id, value);
      return "Saved";
    }).then((ok) => {
      if (!ok) return;
      setSecretValue((cur) => (cur === value ? "" : cur));
      setReplacing(false);
    });
  };

  const test = () =>
    run(async () => {
      const who = await testConnection(c.id);
      return `Signed in as ${who.displayName} (${who.uniqueName})`;
    });

  const clear = () => {
    if (!confirmClear) {
      setConfirmClear(true);
      timer.current = setTimeout(() => setConfirmClear(false), CONFIRM_MS);
      return;
    }
    clearTimeout(timer.current);
    setConfirmClear(false);
    void run(async () => {
      await clearSecret(c.id);
      return "Cleared";
    }, "muted");
  };

  const isAzcli = c.authMethod === "azcli";
  const showIdentity = c.authState !== "missing";
  // A working secret stays behind Replace so the card does not invite re-entry.
  const showSecretForm = !isAzcli && (c.authState !== "ok" || replacing);
  const inputId = `secret-${c.id}`;

  return (
    <section className="conn-row" aria-label={`Connection ${c.id}`}>
      <div className="conn-head">
        <span
          role="img"
          aria-label={`Auth state: ${c.authState}`}
          className={`conn-dot ${stateTone[c.authState]}`}
        >
          ●
        </span>
        <strong>
          {providerName} · {c.id}
        </strong>
        <span className="conn-sub">{c.authMethod}</span>
        <span
          data-testid={`auth-state-${c.id}`}
          className={`conn-status ${stateTone[c.authState]}`}
        >
          {c.authState}
        </span>
      </div>
      {((showIdentity && c.identity) || isAzcli) && (
        <div className="kv conn-kv">
          {showIdentity && c.identity && (
            <>
              <span>user</span>
              <span>{c.identity.displayName}</span>
              <span>email</span>
              <span>{c.identity.uniqueName}</span>
            </>
          )}
          {isAzcli && (
            <>
              <span>auth</span>
              <span>Uses your az login; no PAT needed</span>
            </>
          )}
        </div>
      )}
      {c.disabledSources.length > 0 && (
        <div className="sev-text-warn" style={{ fontSize: 12 }}>
          Disabled sources: {c.disabledSources.join(", ")}
        </div>
      )}
      {showSecretForm && (
        <form onSubmit={save} style={{ display: "flex", gap: 6 }}>
          <label
            htmlFor={inputId}
            className="muted"
            style={{ fontSize: 12, alignSelf: "center" }}
          >
            {c.secretLabel}
          </label>
          <input
            id={inputId}
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={secret}
            onChange={(e) => setSecretValue(e.target.value)}
            style={{ flex: 1, minWidth: 0 }}
          />
          <button
            type="submit"
            className="btn"
            aria-label="Save"
            disabled={!secretsNative}
          >
            save
          </button>
        </form>
      )}
      <div className="conn-actions">
        <button
          type="button"
          className="conn-link"
          aria-label="Test connection"
          onClick={test}
        >
          test
        </button>
        <button
          type="button"
          className="conn-link"
          aria-label="Edit"
          onClick={onEdit}
        >
          edit
        </button>
        <button
          type="button"
          className="conn-link"
          aria-label="Events"
          onClick={onEvents}
        >
          events
        </button>
        {!isAzcli && !showSecretForm && (
          <button
            type="button"
            className="conn-link"
            aria-label={`Replace ${c.secretLabel.toLowerCase()}`}
            onClick={() => setReplacing(true)}
          >
            replace token
          </button>
        )}
        {!isAzcli && (
          <button
            type="button"
            className={`conn-link${confirmClear ? " conn-link-danger" : ""}`}
            aria-label={confirmClear ? "Confirm clear" : "Clear"}
            onClick={clear}
          >
            {confirmClear ? "confirm clear" : "clear"}
          </button>
        )}
        <button
          type="button"
          className="conn-link conn-link-danger"
          aria-label="Remove"
          onClick={onRemove}
        >
          remove
        </button>
      </div>
      {message && (
        <div
          role="status"
          className={`conn-message ${message.tone === "muted" ? "conn-muted" : message.tone === "success" ? "conn-ok" : "conn-bad"}`}
        >
          {message.text}
        </div>
      )}
    </section>
  );
}

interface Props {
  connections: ConnectionStatus[];
  secretsNative: boolean;
  startWizard?: boolean;
  initialEditId?: string;
}

export function Connections({
  connections,
  secretsNative,
  startWizard = false,
  initialEditId,
}: Props) {
  const [wizard, setWizard] = useState<{ editId: string | null } | null>(
    startWizard
      ? { editId: null }
      : initialEditId
        ? { editId: initialEditId }
        : null,
  );
  const [eventsFor, setEventsFor] = useState<ConnectionStatus | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Fresher list fetched after a change; dropped once the parent's list updates.
  const [fresh, setFresh] = useState<{
    base: ConnectionStatus[];
    list: ConnectionStatus[];
  } | null>(null);
  const [names, setNames] = useState<Record<string, string>>({});
  const shown = fresh && fresh.base === connections ? fresh.list : connections;

  useEffect(() => {
    let live = true;
    listProviders()
      .then((ps) => {
        if (!live || !Array.isArray(ps)) return;
        setNames(Object.fromEntries(ps.map((p) => [p.kind, p.displayName])));
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);

  const refresh = () =>
    listConnections()
      .then((list) => setFresh({ base: connections, list }))
      .catch((e) => setError(errorMessage(e)));

  const remove = async (id: string) => {
    setRemoving(null);
    try {
      await removeConnection(id);
      setError(null);
      void refresh();
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const addButton = (
    <button
      type="button"
      className="btn-outline"
      aria-label="Add connection"
      onClick={() => setWizard({ editId: null })}
    >
      + add connection
    </button>
  );
  const heading = (
    <>
      connections <span className="faint">[{shown.length}]</span>
    </>
  );

  if (eventsFor) {
    return (
      <>
        <div className="section-head">
          <h1 className="page-head">{heading}</h1>
        </div>
        <section className="settings-box">
          <ConnectionEvents
            connectionId={eventsFor.id}
            provider={eventsFor.provider}
            providerName={names[eventsFor.provider] ?? eventsFor.provider}
            onClose={() => setEventsFor(null)}
          />
        </section>
      </>
    );
  }

  if (wizard) {
    const editor = (
      <div style={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
        <SubHeader
          backLabel="Back to connections"
          onBack={() => setWizard(null)}
        >
          {wizard.editId === null ? (
            <>
              <strong>new</strong> connection
            </>
          ) : (
            <>
              edit <strong>{wizard.editId}</strong> connection
            </>
          )}
        </SubHeader>
        <ConnectionWizard
          editId={wizard.editId}
          secretStored={
            shown.find((c) => c.id === wizard.editId)?.authState !== "missing"
          }
          onClose={() => setWizard(null)}
          onSaved={() => {
            setWizard(null);
            void refresh();
          }}
        />
      </div>
    );
    return (
      <>
        <div className="section-head">
          <h1 className="page-head">{heading}</h1>
        </div>
        <section className="settings-box">{editor}</section>
      </>
    );
  }

  const list = (
    <div className="settings">
      <div className="settings-scroll">
        {error && (
          <div role="alert" className="sev-text-critical" style={section}>
            {error}
          </div>
        )}
        {!secretsNative && (
          <div
            className="sev-text-warn"
            style={{ ...section, fontSize: 12 }}
            role="alert"
          >
            <span>
              <span aria-hidden="true">! </span>OS keychain unavailable: tokens
              cannot be saved
            </span>
          </div>
        )}
        {shown.length === 0 && (
          <div style={{ ...section, ...note }}>
            No connections yet. Add one to start watching.
          </div>
        )}
        <div className="conn-list">
          {shown.map((c) => (
            <ConnectionCard
              key={c.id}
              connection={c}
              providerName={names[c.provider] ?? c.provider}
              secretsNative={secretsNative}
              onEdit={() => setWizard({ editId: c.id })}
              onEvents={() => setEventsFor(c)}
              onRemove={() => setRemoving(c.id)}
            />
          ))}
        </div>
      </div>
      {removing && (
        <ConfirmRemove
          id={removing}
          onCancel={() => setRemoving(null)}
          onConfirm={() => void remove(removing)}
        />
      )}
    </div>
  );
  return (
    <>
      <div className="section-head">
        <h1 className="page-head">{heading}</h1>
        {addButton}
      </div>
      <section className="settings-box">{list}</section>
    </>
  );
}
