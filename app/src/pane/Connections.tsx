import { useEffect, useRef, useState, type CSSProperties } from "react";
import {
  clearSecret,
  listConnections,
  removeConnection,
  setSecret,
  testConnection,
  type AuthState,
  type ConnectionStatus,
} from "../api";
import { ThemeSetting } from "./ThemeSetting";
import { ConnectionWizard, errorMessage, useEscape } from "./ConnectionWizard";
import { SubHeader } from "./SubHeader";

const CONFIRM_MS = 3000;

const stateClass: Record<AuthState, string> = {
  ok: "sev-text-success",
  missing: "sev-text-warn",
  invalid: "sev-text-critical",
  unknown: "muted",
};

const stateDot: Record<AuthState, string> = {
  ok: "var(--sev-success)",
  missing: "var(--sev-warn)",
  invalid: "var(--sev-critical)",
  unknown: "var(--muted)",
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
  secretsNative,
  onEdit,
  onRemove,
}: {
  connection: ConnectionStatus;
  secretsNative: boolean;
  onEdit: () => void;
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
    <section className="card" aria-label={`Connection ${c.id}`}>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <strong>
          <span aria-hidden="true" style={{ color: stateDot[c.authState] }}>
            ●
          </span>{" "}
          {c.id}
        </strong>
        <span className="muted">
          {c.provider}:{c.authMethod}
        </span>
        <span
          data-testid={`auth-state-${c.id}`}
          className={stateClass[c.authState]}
          style={{ fontWeight: 600 }}
        >
          {c.authState}
        </span>
      </div>
      {((showIdentity && c.identity) || isAzcli) && (
        <div className="kv">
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
      <div className="card-actions">
        <button
          type="button"
          className="btn btn-ghost"
          aria-label="Test connection"
          onClick={test}
        >
          [test]
        </button>
        {!isAzcli && !showSecretForm && (
          <button
            type="button"
            className="btn btn-ghost"
            aria-label={`Replace ${c.secretLabel.toLowerCase()}`}
            onClick={() => setReplacing(true)}
          >
            [replace {c.secretLabel.toLowerCase()}]
          </button>
        )}
        {!isAzcli && (
          <button
            type="button"
            className={`btn btn-ghost${confirmClear ? " btn-danger-text" : ""}`}
            aria-label={confirmClear ? "Confirm clear" : "Clear"}
            onClick={clear}
          >
            {confirmClear ? "[confirm clear]" : "[clear]"}
          </button>
        )}
        <span style={{ flex: 1 }} />
        <button
          type="button"
          className="btn btn-ghost btn-muted"
          aria-label="Edit"
          onClick={onEdit}
        >
          edit
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-danger-text"
          aria-label="Remove"
          onClick={onRemove}
        >
          rm
        </button>
      </div>
      {message && (
        <div
          role="status"
          className={
            message.tone === "muted" ? "muted" : `sev-text-${message.tone}`
          }
          style={{ fontSize: 11.5 }}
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
  onBack?: () => void;
  startWizard?: boolean;
  initialEditId?: string;
}

export function Connections({
  connections,
  secretsNative,
  onBack,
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
  const [removing, setRemoving] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Fresher list fetched after a change; dropped once the parent's list updates.
  const [fresh, setFresh] = useState<{
    base: ConnectionStatus[];
    list: ConnectionStatus[];
  } | null>(null);
  const shown = fresh && fresh.base === connections ? fresh.list : connections;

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

  if (wizard) {
    return (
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
  }

  return (
    <div className="settings">
      <div className="settings-scroll">
        {onBack && !removing && (
          <SubHeader backLabel="Back" onBack={onBack}>
            <strong>configuration</strong>
          </SubHeader>
        )}
        <ThemeSetting />
        <div className="row">
          <span className="section-label">
            connections <span className="faint">[{shown.length}]</span>
          </span>
          <span style={{ flex: 1 }} />
          <button
            type="button"
            className="btn-outline"
            aria-label="Add connection"
            onClick={() => setWizard({ editId: null })}
          >
            + add connection
          </button>
        </div>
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
        <div className="card-list">
          {shown.map((c) => (
            <ConnectionCard
              key={c.id}
              connection={c}
              secretsNative={secretsNative}
              onEdit={() => setWizard({ editId: c.id })}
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
}
