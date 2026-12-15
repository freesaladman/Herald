import { useEffect, type MouseEvent } from "react";
import { Connections } from "../pane/Connections";
import { ThemeSetting } from "../pane/ThemeSetting";
import type { ConnectionStatus } from "../api";

interface Props {
  connections: ConnectionStatus[];
  secretsNative: boolean;
  startWizard?: boolean;
  initialEditId?: string;
}

const LINKS = ["general", "connections"] as const;

function scrollToSection(name: string) {
  document.getElementById(`settings-${name}`)?.scrollIntoView({ behavior: "smooth" });
}

export function SettingsView({
  connections,
  secretsNative,
  startWizard,
  initialEditId,
}: Props) {
  const deepLinked = Boolean(startWizard || initialEditId);
  useEffect(() => {
    if (deepLinked) scrollToSection("connections");
  }, [deepLinked]);

  const go = (name: string) => (e: MouseEvent) => {
    e.preventDefault();
    scrollToSection(name);
  };

  return (
    <div className="settings-view">
      <nav className="settings-nav" aria-label="Settings sections">
        {LINKS.map((l) => (
          <a key={l} href={`#settings-${l}`} onClick={go(l)}>
            {l}
          </a>
        ))}
      </nav>
      <div className="settings-main">
        <section id="settings-general" className="settings-section">
          <h2 className="section-label"># general</h2>
          <ThemeSetting />
        </section>
        <section id="settings-connections" className="settings-section">
          <h2 className="section-label"># connections</h2>
          <Connections
            connections={connections}
            secretsNative={secretsNative}
            startWizard={startWizard}
            initialEditId={initialEditId}
          />
        </section>
      </div>
    </div>
  );
}
