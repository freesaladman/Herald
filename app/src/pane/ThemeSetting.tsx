import { useThemePreference, type ThemePreference } from "../theme";

const options: ThemePreference[] = ["system", "light", "dark"];

export function ThemeSetting() {
  const [pref, setPref] = useThemePreference();
  return (
    <div className="row">
      <span className="section-label">theme</span>
      <span style={{ flex: 1 }} />
      <div className="seg" role="group" aria-label="Theme">
        {options.map((o) => (
          <button
            key={o}
            type="button"
            aria-pressed={pref === o}
            onClick={() => setPref(o)}
          >
            {o}
          </button>
        ))}
      </div>
    </div>
  );
}
