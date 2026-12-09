import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";

export function VersionFooter() {
  const [version, setVersion] = useState<string | null>(null);
  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion(null));
  }, []);
  if (!version) return null;
  return (
    <div
      data-testid="version-footer"
      style={{
        padding: "6px 12px",
        fontSize: 11.5,
        borderTop: "1px solid var(--border)",
        color: "var(--muted)",
        textAlign: "left",
      }}
    >
      herald v{version}
    </div>
  );
}
