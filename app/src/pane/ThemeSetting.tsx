import { useThemePreference, type ThemePreference } from "../theme";

const options: ThemePreference[] = ["system", "light", "dark"];

export function ThemeSetting() {
  const [pref, setPref] = useThemePreference();
  return (
    <div className="theme-radios" role="radiogroup" aria-label="Theme">
      {options.map((o) => (
        <button
          key={o}
          type="button"
          role="radio"
          aria-checked={pref === o}
          onClick={() => setPref(o)}
        >
          {o}
        </button>
      ))}
    </div>
  );
}
