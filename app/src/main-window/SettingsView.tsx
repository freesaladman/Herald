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
  const connectionsRef = useRef<HTMLElement>(null);
  const deepLinked = Boolean(startWizard || initialEditId);
  useEffect(() => {
    if (deepLinked) connectionsRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [deepLinked]);

  return (
    <div className="settings-view">
      <h1 className="page-head">general</h1>
      <section className="settings-box">
        <h2 className="sub-head">theme</h2>
        <ThemeSetting />
      </section>
      <section ref={connectionsRef} className="settings-box">
        <Connections
          connections={connections}
          secretsNative={secretsNative}
          startWizard={startWizard}
          initialEditId={initialEditId}
        />
      </section>
    </div>
  );
}
