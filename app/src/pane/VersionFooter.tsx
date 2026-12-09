import { useCallback, useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import {
  checkForUpdates,
  getUpdateState,
  installUpdate,
  onUpdateState,
  type UpdateState,
} from "../api";

export function VersionFooter() {
  const [version, setVersion] = useState<string | null>(null);
  const [update, setUpdate] = useState<UpdateState | null>(null);

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion(null));
  }, []);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    getUpdateState()
      .then((s) => !cancelled && setUpdate((cur) => cur ?? s))
      .catch(() => undefined);
    onUpdateState(setUpdate)
      .then((un) => (cancelled ? un() : (unlisten = un)))
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const check = useCallback(() => {
    checkForUpdates().catch(() => undefined);
  }, []);
  const install = useCallback(() => {
    installUpdate().catch(() => undefined);
  }, []);

  if (!version) return null;
  const busy = update?.checking || update?.installing;
  return (
    <div className="row footer" data-testid="version-footer">
      <span style={{ color: "var(--muted)" }}>herald v{version}</span>
      <span style={{ flex: 1 }} />
      {update?.failed && (
        <span role="status" className="sev-text-critical">
          update failed
        </span>
      )}
      {update?.version && (
        <button
          type="button"
          className="btn"
          aria-label={`Update to v${update.version}`}
          disabled={update.installing}
          onClick={install}
        >
          {update.installing ? "updating..." : `update to v${update.version}`}
        </button>
      )}
      <button
        type="button"
        className="btn btn-ghost btn-muted"
        aria-label="Check for updates"
        disabled={busy}
        onClick={check}
      >
        {update?.checking ? "checking..." : "refresh"}
      </button>
    </div>
  );
}
