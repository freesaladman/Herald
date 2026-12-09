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
        padding: "4px 12px",
        fontSize: 11,
        color: "var(--muted)",
        textAlign: "right",
      }}
    >
      Herald v{version}
    </div>
  );
}
