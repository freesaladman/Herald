import { useEffect, useRef } from "react";
import { Connections } from "../pane/Connections";
import { ThemeSetting } from "../pane/ThemeSetting";
import type { ConnectionStatus } from "../api";

interface Props {
  connections: ConnectionStatus[];
  secretsNative: boolean;
  startWizard?: boolean;
  initialEditId?: string;
}

export function SettingsView({
  connections,
  secretsNative,
  startWizard,
  initialEditId,
}: Props) {
  const connectionsRef = useRef<HTMLDivElement>(null);
  const deepLinked = Boolean(startWizard || initialEditId);
  useEffect(() => {
    if (deepLinked) connectionsRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [deepLinked]);

  return (
    <div className="settings-view">
      <div className="settings-section">
        <div className="section-head">
          <h1 className="page-head">personalization</h1>
        </div>
        <section className="settings-box">
          <ThemeSetting />
        </section>
      </div>
      <div ref={connectionsRef} className="settings-section">
        <Connections
          connections={connections}
          secretsNative={secretsNative}
          startWizard={startWizard}
          initialEditId={initialEditId}
        />
      </div>
    </div>
  );
}
