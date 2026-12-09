import type { ReactNode } from "react";

export function SubHeader({
  backLabel,
  onBack,
  children,
}: {
  backLabel: string;
  onBack: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className="row settings-head"
      aria-label={backLabel}
      onClick={onBack}
    >
      <span aria-hidden="true">←</span>
      <span className="settings-title">{children}</span>
    </button>
  );
}
