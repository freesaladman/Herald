import { useThemePreference, type ThemePreference } from "../theme";

const options: Array<{ value: ThemePreference; label: string }> = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

export function ThemeSetting() {
  const [pref, setPref] = useThemePreference();
  return (
    <div className="row">
      <label htmlFor="theme-select">
        <strong>Theme</strong>
      </label>
      <span style={{ flex: 1 }} />
      <select
        id="theme-select"
        className="select"
        value={pref}
        onChange={(e) => setPref(e.target.value as ThemePreference)}
      >
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
    </div>
  );
}
