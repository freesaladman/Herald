import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type { CSSProperties } from "react";
import {
  onToasts,
  toastClicked,
  toastHover,
  toastResize,
  type ToastCard,
} from "../api";
import { useDitherReveal } from "../useDitherReveal";

const ellipsis: CSSProperties = {
  overflow: "hidden",
  whiteSpace: "nowrap",
  textOverflow: "ellipsis",
};

const stackStyle: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  justifyContent: "flex-end",
  gap: 4,
  width: "100%",
};

const cardStyle: CSSProperties = {
  display: "flex",
  alignItems: "stretch",
  height: 56,
  position: "relative",
  background: "var(--elev)",
  border: "1px solid var(--border)",
  borderRadius: 4,
  overflow: "hidden",
  cursor: "pointer",
  color: "var(--text)",
};

type LocalCard = ToastCard & { leaving?: boolean };

function Card({
  card,
  onGone,
}: {
  card: LocalCard;
  onGone: (cardId: string) => void;
}) {
  const leaving = !!card.leaving;
  const { mask, edge } = useDitherReveal(
    leaving ? "out" : "in",
    leaving ? 340 : 460,
    leaving ? () => onGone(card.cardId) : undefined,
  );
  return (
    <div
      role="button"
      data-testid="toast-card"
      style={{
        ...cardStyle,
        ...mask,
        ...(leaving && { pointerEvents: "none" }),
      }}
      onClick={leaving ? undefined : () => void toastClicked()}
    >
      <div
        style={{
          width: 4,
          flex: "none",
          background: `var(--sev-${card.severity})`,
        }}
      />
      <div
        style={{
          flex: 1,
          minWidth: 0,
          padding: "0 10px",
          display: "flex",
          flexDirection: "column",
          justifyContent: "center",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <span
            style={{
              ...ellipsis,
              flex: 1,
              fontWeight: 700,
              color: "var(--strong)",
            }}
          >
            {card.title}
          </span>
          {card.test && <span className="badge">TEST</span>}
          {card.count > 1 && (
            <span className="badge">
              {"\u00d7"}
              <span>{card.count}</span>
            </span>
          )}
        </div>
        {card.subtitle && (
          <div style={{ ...ellipsis, color: "var(--muted)", fontSize: 11.5 }}>
            {card.subtitle}
          </div>
        )}
      </div>
      {edge && <div aria-hidden="true" style={edge} />}
    </div>
  );
}

// Follows the new order; each removed card stays (leaving) just before the
// nearest later card of the old list that is still shown.
function mergeCards(prev: LocalCard[], next: ToastCard[]): LocalCard[] {
  const merged: LocalCard[] = [...next];
  const ids = new Set(next.map((c) => c.cardId));
  for (let i = prev.length - 1; i >= 0; i--) {
    const old = prev[i];
    if (ids.has(old.cardId)) continue;
    const at = merged.findIndex((m) =>
      prev.slice(i + 1).some((p) => p.cardId === m.cardId),
    );
    merged.splice(at < 0 ? merged.length : at, 0, { ...old, leaving: true });
    ids.add(old.cardId);
  }
  return merged;
}

export function Toast() {
  const [cards, setCards] = useState<LocalCard[]>([]);
  const stackRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const unlisten = onToasts((next) =>
      setCards((prev) => mergeCards(prev, next)),
    );
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  const onGone = useCallback(
    (cardId: string) =>
      setCards((prev) => prev.filter((c) => c.cardId !== cardId)),
    [],
  );

  useLayoutEffect(() => {
    const el = stackRef.current;
    if (!el) return;
    const report = () =>
      void toastResize(cards.length === 0 ? 0 : el.offsetHeight);
    report();
    const observer = new ResizeObserver(report);
    observer.observe(el);
    return () => observer.disconnect();
  }, [cards]);

  return (
    <div
      className="toast-root"
      onMouseEnter={() => void toastHover(true)}
      onMouseLeave={() => void toastHover(false)}
    >
      <div ref={stackRef} style={stackStyle}>
        {cards.map((c) => (
          <Card key={c.cardId} card={c} onGone={onGone} />
        ))}
      </div>
    </div>
  );
}
