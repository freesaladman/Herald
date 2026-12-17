import { useEffect, useState } from "react";
import {
  getUiState,
  onMainNavigate,
  onUiState,
  type MainNav,
  type MainSection,
  type UiState,
} from "../api";
import { EventsView } from "./EventsView";
import { HooksView } from "./HooksView";
import { SettingsView } from "./SettingsView";

const SECTIONS: readonly MainSection[] = ["events", "hooks", "settings"];

function isSection(v: string | null): v is MainSection {
  return SECTIONS.includes(v as MainSection);
}

export function parseMainHash(hash: string): MainNav {
  const q = hash.indexOf("?");
  const params = new URLSearchParams(q < 0 ? "" : hash.slice(q + 1));
  const section = params.get("section");
  return {
    section: isSection(section) ? section : "events",
    connection: params.get("connection") || null,
    wizard: params.get("wizard") === "1",
  };
}

interface Target {
  nav: MainNav;
  // Changes on every navigation so initial-state props apply to an open window.
  key: number;
}

export function MainWindow() {
  const [target, setTarget] = useState<Target>(() => ({
    nav: parseMainHash(location.hash),
    key: 0,
  }));
  const [ui, setUi] = useState<UiState | null>(null);

  useEffect(() => {
    let cancelled = false;
    const unlisteners: Array<() => void> = [];
    const track = (p: Promise<() => void>) =>
      p
        .then((un) => {
          if (cancelled) un();
          else unlisteners.push(un);
        })
        .catch(() => {});
    getUiState()
      .then((s) => !cancelled && setUi(s))
      .catch(() => {});
    track(onUiState(setUi));
    track(
      onMainNavigate((nav) =>
        setTarget((t) => ({ nav, key: t.key + 1 })),
      ),
    );
    return () => {
      cancelled = true;
      unlisteners.forEach((un) => un());
    };
  }, []);

  const { nav, key } = target;
  const select = (section: MainSection) => {
    if (section !== nav.section) setTarget({ nav: { section }, key: key + 1 });
  };

  return (
    <div className="settings main-window" data-testid="main-window">
      <header className="main-nav">
        <div className="main-tabs" role="tablist" aria-label="Sections">
          {SECTIONS.map((s) => (
            <button
              key={s}
              type="button"
              role="tab"
              id={`tab-${s}`}
              aria-controls={`panel-${s}`}
              aria-selected={s === nav.section}
              className="main-tab"
              onClick={() => select(s)}
            >
              {s}
            </button>
          ))}
        </div>
        <div className="health-strip" role="group" aria-label="Connection health">
          {(ui?.connections ?? []).map((c) => (
            <button
              key={c.id}
              type="button"
              className="health-dot"
              data-auth={c.authState}
              aria-label={`${c.id}: ${c.authState}`}
              onClick={() =>
                setTarget({
                  nav: { section: "settings", connection: c.id },
                  key: key + 1,
                })
              }
            >
              <span aria-hidden="true">●</span> {c.id}
            </button>
          ))}
        </div>
      </header>
      {nav.section === "events" && (
        <div key={key} role="tabpanel" id="panel-events" aria-labelledby="tab-events" className="main-panel">
          <EventsView initialConnection={nav.connection} />
        </div>
      )}
      {nav.section === "hooks" && (
        <div key={key} role="tabpanel" id="panel-hooks" aria-labelledby="tab-hooks" className="main-panel">
          <HooksView configErrors={ui?.configErrors} />
        </div>
      )}
      {nav.section === "settings" && (
        <div key={key} role="tabpanel" id="panel-settings" aria-labelledby="tab-settings" className="main-panel">
          {ui ? (
            <SettingsView
              connections={ui.connections}
              secretsNative={ui.secretsNative}
              startWizard={nav.wizard === true}
              initialEditId={nav.wizard ? undefined : (nav.connection ?? undefined)}
            />
          ) : (
            <div className="muted">loading</div>
          )}
        </div>
      )}
    </div>
  );
}
