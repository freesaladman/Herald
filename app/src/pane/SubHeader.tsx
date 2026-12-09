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
    <div className="row settings-head">
      <button
        type="button"
        className="btn btn-ghost"
        aria-label={backLabel}
        onClick={onBack}
      >
        ←
      </button>
      <h2>{children}</h2>
    </div>
  );
}
