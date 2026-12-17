import { useEffect, useState } from "react";

const LOADING_DELAY_MS = 200;

// Fast loads never flash the line, which would pop in and shift the rows below it.
export function DelayedLoading({ label = "loading" }: { label?: string }) {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setShown(true), LOADING_DELAY_MS);
    return () => clearTimeout(t);
  }, []);
  return shown ? (
    <div className="muted" role="status">
      {label}
    </div>
  ) : null;
}
