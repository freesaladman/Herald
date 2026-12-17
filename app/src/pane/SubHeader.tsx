import type { ReactNode } from "react";

export function SubHeader({
  onBack,
  children,
}: {
  onBack: () => void;
  children: ReactNode;
}) {
  return (
    <>
      <button
        type="button"
        className="row settings-head"
        aria-label="Back to connections"
        onClick={onBack}
      >
        <span aria-hidden="true">←</span>
        <span>connections</span>
      </button>
      <h2 className="editor-heading settings-context">{children}</h2>
    </>
  );
}
