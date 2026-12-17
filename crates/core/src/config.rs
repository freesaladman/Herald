//! Config file types, loading and provider-neutral validation, plus the home/runtime dirs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobBuilder};
use serde::{Deserialize, Serialize};

use crate::event::{Category, Level, event_types};
use crate::hooks::placeholder_paths;

const DEFAULT_TOML: &str = include_str!("../assets/config.default.toml");

/// SQLite store file name under `Paths::home`.
pub const DB_FILE: &str = "herald.db";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub home: PathBuf,
    pub runtime: PathBuf,
}

impl Paths {
    pub fn from_env() -> Paths {
        Paths {
            home: home_dir(),
            runtime: runtime_dir(),
        }
    }

    /// Creates both directories.
    pub fn ensure(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.home)?;
        std::fs::create_dir_all(&self.runtime)
    }
}

pub fn home_dir() -> PathBuf {
    home_dir_from(|k| std::env::var(k).ok(), dirs::home_dir())
}

pub fn runtime_dir() -> PathBuf {
    runtime_dir_from(
        |k| std::env::var(k).ok(),
        dirs::home_dir(),
        dirs::data_local_dir(),
    )
}

pub fn home_dir_from(env: impl Fn(&str) -> Option<String>, user_home: Option<PathBuf>) -> PathBuf {
    match env("HERALD_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => user_home
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("herald"),
    }
}

pub fn runtime_dir_from(
    env: impl Fn(&str) -> Option<String>,
    user_home: Option<PathBuf>,
    data_local: Option<PathBuf>,
) -> PathBuf {
    if cfg!(windows)
        && let Some(d) = data_local
    {
        return d.join("herald");
    }
    home_dir_from(env, user_home)
}

/// Glob flags shared by every matcher: identical on all OSes, case-insensitive.
pub fn build_glob(pattern: &str) -> Result<Glob, globset::Error> {
    GlobBuilder::new(pattern)
        .backslash_escape(false)
        .case_insensitive(true)
        .build()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigError {
    pub path: String,
    pub message: String,
}

impl ConfigError {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub polling: PollingConfig,
    pub notify: NotifyConfig,
    pub sound: SoundConfig,
    pub toast: ToastConfig,
    pub local: LocalConfig,
    pub stream: StreamConfig,
    pub connections: Vec<ConnectionConfig>,
    pub hooks: Vec<HookConfig>,
    pub timers: Vec<TimerConfig>,
}

/// Shortest allowed polling interval, in seconds.
pub const MIN_POLL_SECS: u64 = 15;
/// Longest allowed polling interval, in seconds.
pub const MAX_POLL_SECS: u64 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollingConfig {
    pub fast_secs: u64,
    pub pr_secs: u64,
    pub slow_secs: u64,
    pub max_lookback_days: i64,
    /// Per-source interval in seconds, keyed by source name; unlisted sources use their tier.
    pub sources: BTreeMap<String, u64>,
}

impl Default for PollingConfig {
    fn default() -> Self {
        Self {
            fast_secs: 60,
            pr_secs: 120,
            slow_secs: 600,
            max_lookback_days: 14,
            sources: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundConfig {
    pub file: String,
    pub volume: f32,
}

impl Default for SoundConfig {
    fn default() -> Self {
        Self {
            file: String::new(),
            volume: 0.8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToastConfig {
    pub duration_secs: u64,
    pub critical_duration_secs: u64,
    pub max_visible: usize,
}

impl Default for ToastConfig {
    fn default() -> Self {
        Self {
            duration_secs: 6,
            critical_duration_secs: 12,
            max_visible: 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    pub scan_roots: Vec<String>,
    pub scan_depth: usize,
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            scan_roots: Vec::new(),
            scan_depth: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamConfig {
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    pub method: String,
}

/// Notification levels by category key, plus ordered level rules; validated by `Config::validate`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    /// Ordered level rules; global `[notify]` only.
    pub rules: Vec<NotifyRule>,
    /// Levels for events that reached me through a group, by category key.
    pub group: BTreeMap<String, String>,
    /// Levels by category key.
    #[serde(flatten)]
    pub levels: BTreeMap<String, String>,
}

/// Sets the level of events matching `on` and `match`; checked in order before the category levels.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotifyRule {
    /// Event type globs.
    pub on: Vec<String>,
    /// Dotted event JSON paths to glob values, as in hooks.
    pub r#match: MatchTable,
    /// alert, pane or ignore; validated by `Config::validate`.
    pub level: String,
}

impl NotifyConfig {
    /// Configured level for a category (group map when `group`); None when unset or invalid.
    pub fn level(&self, category: Category, group: bool) -> Option<Level> {
        let map = if group { &self.group } else { &self.levels };
        map.get(category.key()).and_then(|v| Level::parse(v))
    }
}

/// Lookup order: connection.group, connection, global.group, global, then Alert.
/// The group steps apply only when `via_group`.
pub fn resolve_level(
    global: &NotifyConfig,
    connection: Option<&NotifyConfig>,
    category: Category,
    via_group: bool,
) -> Level {
    [connection, Some(global)]
        .into_iter()
        .flatten()
        .find_map(|n| {
            via_group
                .then(|| n.level(category, true))
                .flatten()
                .or_else(|| n.level(category, false))
        })
        .unwrap_or_default()
}

/// Per-connection setting for one event type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventSetting {
    Off,
    Level(Level),
}

impl EventSetting {
    /// "off", "ignore", "pane", "alert"; anything else None.
    pub fn parse(s: &str) -> Option<EventSetting> {
        match s {
            "off" => Some(EventSetting::Off),
            _ => Level::parse(s).map(EventSetting::Level),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            EventSetting::Off => "off",
            EventSetting::Level(l) => l.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: String,
    pub provider: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub bots: Vec<String>,
    /// Levels for this connection; overrides the global `[notify]`.
    #[serde(default)]
    pub notify: NotifyConfig,
    /// Per event type: off, ignore, pane or alert; validated by `Config::validate` and `Config::validate_providers`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub events: BTreeMap<String, String>,
    /// Provider-specific keys.
    #[serde(flatten)]
    pub settings: toml::Table,
}

impl ConnectionConfig {
    /// The parsed setting for an event type; None when unset or unparseable.
    pub fn event_setting(&self, event_type: &str) -> Option<EventSetting> {
        self.events
            .get(event_type)
            .and_then(|v| EventSetting::parse(v))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookAction {
    #[serde(rename = "open-url")]
    OpenUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunSpec {
    pub default: Option<Vec<String>>,
    pub windows: Option<Vec<String>>,
    pub macos: Option<Vec<String>>,
    pub linux: Option<Vec<String>>,
}

impl RunSpec {
    /// The per-OS argv if set, else the default.
    pub fn for_current_os(&self) -> Option<&Vec<String>> {
        let os = if cfg!(windows) {
            &self.windows
        } else if cfg!(target_os = "macos") {
            &self.macos
        } else {
            &self.linux
        };
        os.as_ref().or(self.default.as_ref())
    }

    fn all(&self) -> impl Iterator<Item = (&'static str, &Vec<String>)> {
        [
            ("default", &self.default),
            ("windows", &self.windows),
            ("macos", &self.macos),
            ("linux", &self.linux),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| (k, v)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MatchValue {
    One(String),
    Any(Vec<String>),
}

impl MatchValue {
    pub fn patterns(&self) -> &[String] {
        match self {
            MatchValue::One(s) => std::slice::from_ref(s),
            MatchValue::Any(v) => v,
        }
    }
}

/// Fires a transient `timer.fired` event every `every`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimerConfig {
    /// Unique, [a-z0-9-]+.
    pub name: String,
    /// Interval such as "90s", "5m" or "1h30m"; see `parse_every`.
    pub every: String,
    pub enabled: bool,
    /// Fire one late tick after a missed slot (sleep, app off) instead of skipping it.
    pub fire_on_wake: bool,
}

impl Default for TimerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            every: String::new(),
            enabled: true,
            fire_on_wake: false,
        }
    }
}

impl TimerConfig {
    pub fn interval(&self) -> Option<std::time::Duration> {
        parse_every(&self.every)
    }
}

/// Parses `(d+h)?(d+m)?(d+s)?` (at least one part, lowercase, no spaces). Bounds are not checked.
pub fn parse_every(s: &str) -> Option<std::time::Duration> {
    let mut rest = s;
    let mut total: u64 = 0;
    let mut last_rank = 0;
    if s.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (num, tail) = rest.split_at(digits);
        let mut chars = tail.chars();
        let (rank, mult) = match chars.next()? {
            'h' => (1, 3600),
            'm' => (2, 60),
            's' => (3, 1),
            _ => return None,
        };
        if digits == 0 || rank <= last_rank {
            return None;
        }
        last_rank = rank;
        total = total.checked_add(num.parse::<u64>().ok()?.checked_mul(mult)?)?;
        rest = chars.as_str();
    }
    Some(std::time::Duration::from_secs(total))
}

pub type MatchTable = BTreeMap<String, MatchValue>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookConfig {
    pub name: String,
    pub enabled: bool,
    pub on: Vec<String>,
    pub action: Option<HookAction>,
    pub run: Option<RunSpec>,
    pub r#match: MatchTable,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub catch_up: bool,
    pub respect_snooze: bool,
    pub include_test: bool,
    pub detached: bool,
    pub timeout_secs: u64,
    pub debounce_secs: u64,
}

impl Default for HookConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            on: Vec::new(),
            action: None,
            run: None,
            r#match: MatchTable::new(),
            cwd: None,
            env: BTreeMap::new(),
            catch_up: false,
            respect_snooze: false,
            include_test: true,
            detached: false,
            timeout_secs: 60,
            debounce_secs: 0,
        }
    }
}

fn default_true() -> bool {
    true
}

impl Config {
    pub fn default_toml() -> &'static str {
        DEFAULT_TOML
    }

    /// Writes the template if the file does not exist. Returns whether it wrote.
    pub fn ensure_file(path: &Path) -> std::io::Result<bool> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
            Err(e) => return Err(e),
        };
        std::io::Write::write_all(&mut file, DEFAULT_TOML.as_bytes())?;
        Ok(true)
    }

    pub fn load(path: &Path) -> Result<Config, Vec<ConfigError>> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| vec![ConfigError::new(path.display().to_string(), e.to_string())])?;
        Self::from_toml_str(&text)
    }

    pub fn from_toml_str(text: &str) -> Result<Config, Vec<ConfigError>> {
        let cfg: Config = toml::from_str(text).map_err(|e| vec![parse_error(text, &e)])?;
        if let Ok(table) = text.parse::<toml::Table>() {
            for key in deprecated_keys(&table) {
                tracing::warn!(
                    key,
                    "config key is no longer supported and is ignored; use [notify]"
                );
            }
        }
        let errors = cfg.validate();
        if errors.is_empty() {
            Ok(cfg)
        } else {
            Err(errors)
        }
    }

    fn validate(&self) -> Vec<ConfigError> {
        let mut errs = Vec::new();

        if !(0.0..=1.0).contains(&self.sound.volume) {
            errs.push(ConfigError::new("sound.volume", "must be between 0 and 1"));
        }
        let tiers = [
            ("polling.fast_secs".to_string(), self.polling.fast_secs),
            ("polling.pr_secs".to_string(), self.polling.pr_secs),
            ("polling.slow_secs".to_string(), self.polling.slow_secs),
        ];
        let sources = self
            .polling
            .sources
            .iter()
            .map(|(name, secs)| (format!("polling.sources.{name}"), *secs));
        for (path, secs) in tiers.into_iter().chain(sources) {
            if !(MIN_POLL_SECS..=MAX_POLL_SECS).contains(&secs) {
                errs.push(ConfigError::new(
                    path,
                    format!("must be between {MIN_POLL_SECS} and {MAX_POLL_SECS} seconds"),
                ));
            }
        }
        check_notify(&mut errs, "notify", &self.notify);
        check_rules(&mut errs, &self.notify.rules);

        let mut seen_ids: Vec<&str> = Vec::new();
        for (i, c) in self.connections.iter().enumerate() {
            let at = format!("connections[{i}]");
            let id_ok = !c.id.is_empty()
                && c.id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !id_ok {
                errs.push(ConfigError::new(
                    format!("{at}.id"),
                    format!("'{}' must match [a-z0-9-]+", c.id),
                ));
            }
            if seen_ids.contains(&c.id.as_str()) {
                errs.push(ConfigError::new(
                    format!("{at}.id"),
                    format!("duplicate connection id '{}'", c.id),
                ));
            }
            seen_ids.push(&c.id);
            if c.provider.trim().is_empty() {
                errs.push(ConfigError::new(
                    format!("{at}.provider"),
                    "provider is required",
                ));
            }
            check_globs(&mut errs, &format!("{at}.bots"), &c.bots);
            check_notify(&mut errs, &format!("{at}.notify"), &c.notify);
            for (ty, value) in &c.events {
                let path = format!("{at}.events.{ty}");
                if event_types::CORE.contains(&ty.as_str()) {
                    errs.push(ConfigError::new(
                        path,
                        "system event types cannot be set per connection",
                    ));
                } else if EventSetting::parse(value).is_none() {
                    errs.push(ConfigError::new(path, "must be off, ignore, pane or alert"));
                }
            }
            if !c.notify.rules.is_empty() {
                errs.push(ConfigError::new(
                    format!("{at}.notify.rules"),
                    format!(
                        "rules are global; use [[notify.rules]] with match = {{ \"connection.id\" = \"{}\" }}",
                        c.id
                    ),
                ));
            }
        }

        let mut seen_names: Vec<&str> = Vec::new();
        for (i, h) in self.hooks.iter().enumerate() {
            let at = format!("hooks[{i}]");
            if h.name.trim().is_empty() {
                errs.push(ConfigError::new(format!("{at}.name"), "name is required"));
            } else if seen_names.contains(&h.name.as_str()) {
                errs.push(ConfigError::new(
                    format!("{at}.name"),
                    format!("duplicate hook name '{}'", h.name),
                ));
            }
            seen_names.push(&h.name);
            check_globs(&mut errs, &format!("{at}.on"), &h.on);
            match (&h.action, &h.run) {
                (Some(_), Some(_)) => {
                    errs.push(ConfigError::new(&at, "set either action or run, not both"))
                }
                (None, None) => {
                    errs.push(ConfigError::new(&at, "one of action or run is required"))
                }
                (None, Some(run)) => {
                    if run.all().next().is_none() {
                        errs.push(ConfigError::new(
                            format!("{at}.run"),
                            "needs at least one argv list (default, windows, macos or linux)",
                        ));
                    }
                    for (k, argv) in run.all() {
                        if argv.first().is_none_or(|a| a.is_empty()) {
                            errs.push(ConfigError::new(
                                format!("{at}.run.{k}"),
                                "argv must start with a program",
                            ));
                        } else if argv
                            .first()
                            .is_some_and(|a| !placeholder_paths(a).is_empty())
                        {
                            errs.push(ConfigError::new(
                                format!("{at}.run.{k}"),
                                "the program (first argv element) must be a literal, not a placeholder",
                            ));
                        }
                    }
                }
                (Some(_), None) => {}
            }
            for (name, value) in &h.env {
                if shell_executed_env(name) && !placeholder_paths(value).is_empty() {
                    errs.push(ConfigError::new(
                        format!("{at}.env.{name}"),
                        "a placeholder is not allowed in a variable that shells execute",
                    ));
                }
            }
            for (key, value) in &h.r#match {
                check_globs(&mut errs, &format!("{at}.match.{key}"), value.patterns());
            }
        }
        let mut seen_timers: Vec<&str> = Vec::new();
        for (i, t) in self.timers.iter().enumerate() {
            let name_ok = !t.name.is_empty()
                && t.name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !name_ok {
                errs.push(ConfigError::new(
                    format!("timers[{i}].name"),
                    format!("'{}' must match [a-z0-9-]+", t.name),
                ));
            } else if seen_timers.contains(&t.name.as_str()) {
                errs.push(ConfigError::new(
                    format!("timers[{i}].name"),
                    format!("duplicate timer name '{}'", t.name),
                ));
            } else {
                seen_timers.push(&t.name);
            }
            let at = format!("timers[{i}].every");
            match t.interval() {
                None => errs.push(ConfigError::new(
                    at,
                    format!("'{}' is not an interval like 90s, 5m or 1h30m", t.every),
                )),
                Some(d) if !(MIN_POLL_SECS..=MAX_POLL_SECS).contains(&d.as_secs()) => {
                    errs.push(ConfigError::new(
                        at,
                        "must be between 15 seconds and 24 hours",
                    ));
                }
                Some(_) => {}
            }
        }
        errs
    }
}

/// Env names whose value a shell runs as code or startup commands.
fn shell_executed_env(name: &str) -> bool {
    let upper = name.to_uppercase();
    upper.starts_with("BASH_FUNC_")
        || [
            "BASH_ENV",
            "ENV",
            "PS4",
            "PROMPT_COMMAND",
            "SHELLOPTS",
            "BASHOPTS",
        ]
        .contains(&upper.as_str())
}

fn category_list() -> String {
    let keys: Vec<&str> = Category::ALL.iter().map(|c| c.key()).collect();
    match keys.split_last() {
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn check_notify(errs: &mut Vec<ConfigError>, path: &str, notify: &NotifyConfig) {
    let maps = [
        (path.to_string(), &notify.levels),
        (format!("{path}.group"), &notify.group),
    ];
    for (base, map) in maps {
        for (key, value) in map {
            let at = format!("{base}.{key}");
            if Category::from_key(key).is_none() {
                errs.push(ConfigError::new(
                    at,
                    format!("unknown category '{key}' (expected {})", category_list()),
                ));
            } else if Level::parse(value).is_none() {
                errs.push(ConfigError::new(
                    at,
                    format!("'{value}' must be alert, pane or ignore"),
                ));
            }
        }
    }
}

fn check_rules(errs: &mut Vec<ConfigError>, rules: &[NotifyRule]) {
    for (i, r) in rules.iter().enumerate() {
        let at = format!("notify.rules[{i}]");
        if r.on.is_empty() {
            errs.push(ConfigError::new(
                format!("{at}.on"),
                "at least one event type glob is required",
            ));
        }
        check_globs(errs, &format!("{at}.on"), &r.on);
        for (key, value) in &r.r#match {
            check_globs(errs, &format!("{at}.match.{key}"), value.patterns());
        }
        if r.level.is_empty() {
            errs.push(ConfigError::new(
                format!("{at}.level"),
                "level is required (alert, pane or ignore)",
            ));
        } else if Level::parse(&r.level).is_none() {
            errs.push(ConfigError::new(
                format!("{at}.level"),
                format!("'{}' must be alert, pane or ignore", r.level),
            ));
        }
    }
}

fn check_globs(errs: &mut Vec<ConfigError>, path: &str, patterns: &[String]) {
    for p in patterns {
        if let Err(e) = build_glob(p) {
            errs.push(ConfigError::new(path, format!("invalid glob '{p}': {e}")));
        }
    }
}

/// Removed keys still present in a config file.
fn deprecated_keys(table: &toml::Table) -> Vec<&'static str> {
    let has = |path: &[&str]| {
        let mut cur = table;
        for (i, k) in path.iter().enumerate() {
            match cur.get(*k) {
                Some(toml::Value::Table(t)) if i + 1 < path.len() => cur = t,
                Some(_) => return i + 1 == path.len(),
                None => return false,
            }
        }
        false
    };
    let mut out = Vec::new();
    if has(&["alerts", "mute_types"]) {
        out.push("alerts.mute_types");
    }
    if has(&["roles", "group_reviewer", "alert_types"]) {
        out.push("roles.group_reviewer.alert_types");
    }
    out
}

fn parse_error(text: &str, e: &toml::de::Error) -> ConfigError {
    let path = match e.span() {
        Some(span) => {
            let upto = &text[..span.start.min(text.len())];
            let line = upto.matches('\n').count() + 1;
            let col = upto.len() - upto.rfind('\n').map_or(0, |i| i + 1) + 1;
            format!("line {line}, column {col}")
        }
        None => "file".to_string(),
    };
    ConfigError::new(path, e.message())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn err_paths(toml: &str) -> Vec<String> {
        Config::from_toml_str(toml)
            .expect_err("should be rejected")
            .into_iter()
            .map(|e| e.path)
            .collect()
    }

    #[test]
    fn polling_sources_accept_the_bounds_and_empty() {
        let cfg = Config::from_toml_str(
            "[polling.sources]
pipelines = 15
branches = 86400
",
        )
        .expect("bounds are inclusive");
        assert_eq!(cfg.polling.sources.get("pipelines"), Some(&15));
        assert_eq!(cfg.polling.sources.get("branches"), Some(&86_400));
        assert!(
            Config::from_toml_str(
                "[polling.sources]
"
            )
            .unwrap()
            .polling
            .sources
            .is_empty()
        );
    }

    #[test]
    fn polling_intervals_outside_the_bounds_are_rejected_at_their_path() {
        assert_eq!(
            err_paths(
                "[polling]
fast_secs = 14
pr_secs = 86401
[polling.sources]
pipelines = 5
branches = 90000
releases = 15
"
            ),
            [
                "polling.fast_secs",
                "polling.pr_secs",
                "polling.sources.branches",
                "polling.sources.pipelines"
            ]
        );
    }

    #[test]
    fn default_template_parses_with_no_connections() {
        let cfg = Config::from_toml_str(Config::default_toml()).expect("template valid");
        assert!(cfg.connections.is_empty());
        assert_eq!(cfg.hooks.len(), 1);
        assert_eq!(cfg.hooks[0].action, Some(HookAction::OpenUrl));
        assert_eq!(cfg.polling, PollingConfig::default());
        assert!(deprecated_keys(&Config::default_toml().parse().unwrap()).is_empty());
        assert_eq!(cfg.notify, NotifyConfig::default());
        assert_eq!(cfg.toast, ToastConfig::default());
    }

    #[test]
    fn template_examples_are_valid_when_uncommented() {
        let mut out = Vec::new();
        let mut in_block = false;
        for line in Config::default_toml().lines() {
            if line.starts_with("# [[") || line.starts_with("# [notify") {
                in_block = true;
            } else if line.is_empty() {
                in_block = false;
            }
            match line.strip_prefix("# ") {
                Some(rest) if in_block => out.push(rest),
                _ if in_block => {}
                _ => out.push(line),
            }
        }
        let cfg = Config::from_toml_str(&out.join("\n")).expect("examples valid");
        assert_eq!(cfg.connections.len(), 2);
        assert!(cfg.connections[1].settings.contains_key("organization"));
        assert_eq!(cfg.hooks.len(), 3);
        assert_eq!(cfg.timers.len(), 1);
        assert_eq!(cfg.timers[0].name, "nightly-sync");
        assert_eq!(cfg.notify.levels["pr"], "pane");
        assert_eq!(cfg.notify.group["approval"], "ignore");
        assert_eq!(cfg.notify.rules.len(), 1);
        let rule = &cfg.notify.rules[0];
        assert_eq!(rule.on, ["pr.reviewer.added"]);
        assert_eq!(rule.level, "alert");
        assert_eq!(rule.r#match["data.isMe"], MatchValue::One("true".into()));
        assert_eq!(rule.r#match["viaGroup"], MatchValue::One("false".into()));
        let conn = &cfg.connections[0].notify;
        assert_eq!(conn.levels["pr"], "pane");
        assert_eq!(conn.group["approval"], "ignore");
        assert!(!cfg.connections[0].settings.contains_key("notify"));
        assert_eq!(cfg.connections[0].events["branch.pushed"], "off");
        assert_eq!(cfg.connections[0].events["pr.vote.changed"], "pane");
    }

    #[test]
    fn resolve_level_follows_lookup_order() {
        let cfg = Config::from_toml_str(
            r#"
[notify]
approval = "pane"
[notify.group]
pr = "pane"
[[connections]]
id = "a"
provider = "fake"
notify = { pr = "ignore" }
"#,
        )
        .unwrap();
        let conn = Some(&cfg.connections[0].notify);
        let g = &cfg.notify;
        assert_eq!(resolve_level(g, conn, Category::Pr, true), Level::Ignore);
        assert_eq!(resolve_level(g, conn, Category::Pr, false), Level::Ignore);
        assert_eq!(resolve_level(g, None, Category::Pr, true), Level::Pane);
        assert_eq!(resolve_level(g, None, Category::Pr, false), Level::Alert);
        assert_eq!(
            resolve_level(g, conn, Category::Approval, false),
            Level::Pane
        );
        assert_eq!(resolve_level(g, conn, Category::Run, true), Level::Alert);
        let grouped = Config::from_toml_str(
            "[[connections]]
id = \"a\"
provider = \"fake\"
notify = { pr = \"ignore\", group = { pr = \"pane\" } }
",
        )
        .unwrap();
        let gconn = Some(&grouped.connections[0].notify);
        let none = NotifyConfig::default();
        assert_eq!(resolve_level(&none, gconn, Category::Pr, true), Level::Pane);
        assert_eq!(
            resolve_level(&none, gconn, Category::Pr, false),
            Level::Ignore
        );
        let empty = NotifyConfig::default();
        assert_eq!(
            resolve_level(&empty, None, Category::Approval, true),
            Level::Alert
        );
    }

    #[test]
    fn notify_is_not_a_provider_setting() {
        let cfg = Config::from_toml_str(
            "[[connections]]\nid = \"a\"\nprovider = \"fake\"\nhost = \"x\"\nnotify = { pr = \"pane\" }\n",
        )
        .unwrap();
        let c = &cfg.connections[0];
        assert!(!c.settings.contains_key("notify"));
        assert!(c.settings.contains_key("host"));
        assert_eq!(c.notify.level(Category::Pr, false), Some(Level::Pane));
    }

    #[test]
    fn notify_validation_reports_each_path() {
        let toml = r#"
[notify]
bogus = "alert"
pr = "loud"
[notify.group]
bogus = "alert"
run = "loud"
[[connections]]
id = "a"
provider = "fake"
notify = { bogus = "alert", pr = "loud", group = { bogus = "pane", deploy = "loud" } }
"#;
        let errs = Config::from_toml_str(toml).expect_err("rejected");
        let got: Vec<(&str, &str)> = errs
            .iter()
            .map(|e| (e.path.as_str(), e.message.as_str()))
            .collect();
        let unknown = |k: &str| {
            format!(
                "unknown category '{k}' (expected pr, branch, run, release, deploy, approval, issue, status or watch)"
            )
        };
        let bad = |v: &str| format!("'{v}' must be alert, pane or ignore");
        let expected = [
            ("notify.bogus", unknown("bogus")),
            ("notify.pr", bad("loud")),
            ("notify.group.bogus", unknown("bogus")),
            ("notify.group.run", bad("loud")),
            ("connections[0].notify.bogus", unknown("bogus")),
            ("connections[0].notify.pr", bad("loud")),
            ("connections[0].notify.group.bogus", unknown("bogus")),
            ("connections[0].notify.group.deploy", bad("loud")),
        ];
        for (path, msg) in &expected {
            assert!(
                got.contains(&(*path, msg.as_str())),
                "missing {path}: {got:?}"
            );
        }
        assert_eq!(got.len(), expected.len());
    }

    #[test]
    fn events_parse_and_stay_out_of_settings() {
        let none =
            Config::from_toml_str("[[connections]]\nid = \"a\"\nprovider = \"fake\"\n").unwrap();
        assert!(none.connections[0].events.is_empty());
        let cfg = Config::from_toml_str(
            "[[connections]]\nid = \"a\"\nprovider = \"fake\"\nevents = { \"pr.created\" = \"off\", \"pr.updated\" = \"pane\" }\n",
        )
        .unwrap();
        let c = &cfg.connections[0];
        assert!(!c.settings.contains_key("events"));
        assert_eq!(c.event_setting("pr.created"), Some(EventSetting::Off));
        assert_eq!(
            c.event_setting("pr.updated"),
            Some(EventSetting::Level(Level::Pane))
        );
        assert_eq!(c.event_setting("pr.merged"), None);
        for s in ["off", "ignore", "pane", "alert"] {
            assert_eq!(EventSetting::parse(s).map(EventSetting::as_str), Some(s));
        }
    }

    #[test]
    fn events_validation_rejects_bad_values_and_system_types() {
        let toml = "[[connections]]\nid = \"a\"\nprovider = \"fake\"\nevents = { \"pr.created\" = \"loud\", \"auth.failed\" = \"off\" }\n";
        let errs = Config::from_toml_str(toml).expect_err("rejected");
        let got: Vec<(&str, &str)> = errs
            .iter()
            .map(|e| (e.path.as_str(), e.message.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "connections[0].events.auth.failed",
                    "system event types cannot be set per connection"
                ),
                (
                    "connections[0].events.pr.created",
                    "must be off, ignore, pane or alert"
                ),
            ]
        );
    }

    #[test]
    fn valid_notify_passes() {
        Config::from_toml_str("[notify]\npr = \"pane\"\n[notify.group]\napproval = \"ignore\"\n")
            .unwrap();
    }

    #[test]
    fn notify_rules_validate_each_path() {
        let toml = r#"
[[notify.rules]]
level = "alert"
[[notify.rules]]
on = ["pr.[bad"]
match = { "actor.kind" = ["human", "[x"], "pr.id" = "*" }
level = "loud"
[[notify.rules]]
on = ["pr.*"]
[[connections]]
id = "work"
provider = "fake"
notify = { rules = [{ on = ["pr.*"], level = "pane" }] }
"#;
        let errs = Config::from_toml_str(toml).expect_err("rejected");
        let got: Vec<(&str, &str)> = errs
            .iter()
            .map(|e| (e.path.as_str(), e.message.as_str()))
            .collect();
        let has = |path: &str, msg: &str| got.iter().any(|(p, m)| *p == path && m.contains(msg));
        assert!(has(
            "notify.rules[0].on",
            "at least one event type glob is required"
        ));
        assert!(has("notify.rules[1].on", "invalid glob 'pr.[bad'"));
        assert!(has("notify.rules[1].match.actor.kind", "invalid glob '[x'"));
        assert!(has(
            "notify.rules[1].level",
            "'loud' must be alert, pane or ignore"
        ));
        assert!(has(
            "notify.rules[2].level",
            "level is required (alert, pane or ignore)"
        ));
        assert!(has(
            "connections[0].notify.rules",
            "rules are global; use [[notify.rules]] with match = { \"connection.id\" = \"work\" }"
        ));
        assert_eq!(got.len(), 6, "{got:?}");
    }

    #[test]
    fn notify_rules_keep_order_and_stay_out_of_levels() {
        let cfg = Config::from_toml_str(
            r#"
[notify]
pr = "pane"
[[notify.rules]]
on = ["run.*"]
match = { "run.result" = ["failed", "canceled"] }
level = "alert"
[[notify.rules]]
on = ["*"]
level = "ignore"
"#,
        )
        .unwrap();
        assert_eq!(cfg.notify.rules.len(), 2);
        assert_eq!(cfg.notify.rules[0].on, ["run.*"]);
        assert_eq!(
            cfg.notify.rules[0].r#match["run.result"],
            MatchValue::Any(vec!["failed".into(), "canceled".into()])
        );
        assert_eq!(cfg.notify.rules[1].level, "ignore");
        assert_eq!(cfg.notify.levels.keys().collect::<Vec<_>>(), ["pr"]);
    }

    #[test]
    fn notify_rule_unknown_key_is_a_parse_error() {
        let toml = "[[notify.rules]]
on = [\"pr.*\"]
mach = { a = \"b\" }
level = \"alert\"
";
        let paths = err_paths(toml);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].starts_with("line "), "{paths:?}");
    }

    #[test]
    fn minimal_file_gets_defaults_and_hook_defaults() {
        let cfg = Config::from_toml_str(
            "[[hooks]]\nname = \"x\"\non = [\"pr.*\"]\nrun = { default = [\"echo\"] }\n",
        )
        .unwrap();
        let h = &cfg.hooks[0];
        assert!(h.enabled && h.include_test && !h.catch_up && !h.detached);
        assert_eq!((h.timeout_secs, h.debounce_secs), (60, 0));
        assert_eq!(cfg.sound.volume, 0.8);
    }

    #[test]
    fn hook_enabled_false_parses() {
        let cfg = Config::from_toml_str(
            "[[hooks]]\nname = \"x\"\nenabled = false\non = [\"pr.*\"]\nrun = { default = [\"echo\"] }\n",
        )
        .unwrap();
        assert!(!cfg.hooks[0].enabled);
    }

    #[test]
    fn provider_settings_are_flattened() {
        let cfg = Config::from_toml_str(
            r#"
[[connections]]
id = "conn-a"
provider = "fake"
auth = { method = "pat" }
bots = ["Build\\*"]
organization = "contoso"
projects = ["a", "b"]
"#,
        )
        .unwrap();
        let c = &cfg.connections[0];
        assert!(c.enabled);
        assert_eq!(c.auth.method, "pat");
        assert_eq!(c.bots, vec!["Build\\*"]);
        assert_eq!(c.settings["organization"].as_str(), Some("contoso"));
        assert_eq!(c.settings["projects"].as_array().map(|a| a.len()), Some(2));
        assert!(!c.settings.contains_key("id"));
    }

    #[test]
    fn build_bot_glob_matches_backslash_name() {
        let g = build_glob("Build\\*").unwrap().compile_matcher();
        assert!(g.is_match("Build\\Service"));
        assert!(g.is_match("build\\service"));
    }

    #[test]
    fn rejects_bad_connections() {
        let p = err_paths(
            r#"
[[connections]]
id = "Bad_Id"
provider = ""
bots = ["[oops"]
[[connections]]
id = "conn-dup"
provider = "fake"
[[connections]]
id = "conn-dup"
provider = "fake"
"#,
        );
        assert_eq!(
            p,
            vec![
                "connections[0].id",
                "connections[0].provider",
                "connections[0].bots",
                "connections[2].id"
            ]
        );
    }

    #[test]
    fn parse_every_accepts_the_grammar() {
        for (s, secs) in [
            ("15s", 15),
            ("90s", 90),
            ("5m", 300),
            ("1h30m", 5400),
            ("2h", 7200),
            ("1m30s", 90),
            ("1h0m5s", 3605),
        ] {
            assert_eq!(
                parse_every(s),
                Some(std::time::Duration::from_secs(secs)),
                "{s}"
            );
        }
    }

    #[test]
    fn parse_every_rejects_everything_else() {
        for s in [
            "",
            "5",
            "m",
            "5M",
            "5 m",
            "1m1h",
            "1h1h",
            "-5m",
            "1.5h",
            "99999999999999999999s",
            "18446744073709551615h",
        ] {
            assert_eq!(parse_every(s), None, "{s:?}");
        }
    }

    #[test]
    fn timer_defaults_and_unknown_keys() {
        let cfg = Config::from_toml_str(
            "[[timers]]
name = \"a\"
every = \"5m\"
",
        )
        .unwrap();
        let t = &cfg.timers[0];
        assert!(t.enabled && !t.fire_on_wake);
        assert_eq!(t.interval(), Some(std::time::Duration::from_secs(300)));
        assert!(
            Config::from_toml_str(
                "[[timers]]
name = \"a\"
every = \"5m\"
fire_on_wak = true
"
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_bad_timers_including_disabled_ones() {
        let errs = Config::from_toml_str(
            r#"
[[timers]]
name = "Bad Name"
every = "5m"
[[timers]]
name = "a"
every = "5m"
[[timers]]
name = "a"
every = "soon"
enabled = false
[[timers]]
name = "b"
every = "14s"
[[timers]]
name = "c"
every = "25h"
"#,
        )
        .expect_err("should be rejected");
        let got: Vec<(&str, &str)> = errs
            .iter()
            .map(|e| (e.path.as_str(), e.message.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("timers[0].name", "'Bad Name' must match [a-z0-9-]+"),
                ("timers[2].name", "duplicate timer name 'a'"),
                (
                    "timers[2].every",
                    "'soon' is not an interval like 90s, 5m or 1h30m"
                ),
                ("timers[3].every", "must be between 15 seconds and 24 hours"),
                ("timers[4].every", "must be between 15 seconds and 24 hours"),
            ]
        );
    }

    #[test]
    fn rejects_bad_hooks() {
        let p = err_paths(
            r#"
[[hooks]]
name = "a"
on = ["[x"]
action = "open-url"
run = { default = ["echo"] }
[[hooks]]
name = "a"
on = []
[[hooks]]
name = "b"
on = []
run = {}
[[hooks]]
name = "c"
on = []
action = "open-url"
match = { "pr.title" = ["ok", "[bad"] }
"#,
        );
        assert_eq!(
            p,
            vec![
                "hooks[0].on",
                "hooks[0]",
                "hooks[1].name",
                "hooks[1]",
                "hooks[2].run",
                "hooks[3].match.pr.title"
            ]
        );
    }

    #[test]
    fn rejects_placeholders_in_the_program_and_in_shell_executed_env() {
        let p = err_paths(
            r#"
[[hooks]]
name = "a"
on = []
run = { default = ["{pr.id}", "x"], windows = ["{{lit}}", "x"], linux = ["{ a }"] }
[[hooks]]
name = "b"
on = []
run = { default = ["echo"] }
env = { bash_env = "{pr.title}", PS4 = "{x}", BASH_FUNC_f = "{x}", ENV = "ok", SAFE = "{x}", PROMPT_COMMAND = "{{x}}" }
"#,
        );
        assert_eq!(
            p,
            vec![
                "hooks[0].run.default",
                "hooks[0].run.linux",
                "hooks[1].env.BASH_FUNC_f",
                "hooks[1].env.PS4",
                "hooks[1].env.bash_env",
            ]
        );
    }

    #[test]
    fn rejects_bad_volume() {
        assert_eq!(err_paths("[sound]\nvolume = 1.5\n"), vec!["sound.volume"]);
    }

    #[test]
    fn removed_keys_still_load_and_are_reported() {
        let text = "[alerts]\nmute_types = [\"pr.*\"]\n[roles.group_reviewer]\nalert_types = [\"pr.created\"]\n";
        assert!(Config::from_toml_str(text).is_ok());
        assert_eq!(
            deprecated_keys(&text.parse().unwrap()),
            ["alerts.mute_types", "roles.group_reviewer.alert_types"]
        );
        let commented = "# [alerts]\n# mute_types = [\"pr.*\"]\n[roles]\n";
        assert!(deprecated_keys(&commented.parse().unwrap()).is_empty());
    }

    #[test]
    fn parse_error_reports_location() {
        let errs = Config::from_toml_str("[polling]\nfast_secs = \"x\"\n").unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].path.starts_with("line 2"), "{}", errs[0].path);
    }

    #[test]
    fn ensure_file_writes_template_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.toml");
        assert!(Config::ensure_file(&path).unwrap());
        assert!(!Config::ensure_file(&path).unwrap());
        assert!(Config::load(&path).is_ok());
    }

    #[test]
    fn ensure_file_keeps_existing_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path, "# mine
",
        )
        .unwrap();
        assert!(!Config::ensure_file(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# mine
"
        );
    }

    #[test]
    fn home_dir_honours_herald_home_without_touching_env() {
        let user = Some(PathBuf::from("/u"));
        let set = |k: &str| (k == "HERALD_HOME").then(|| "/custom".to_string());
        assert_eq!(home_dir_from(set, user.clone()), PathBuf::from("/custom"));
        let empty = |_: &str| Some(String::new());
        assert_eq!(
            home_dir_from(empty, user.clone()),
            PathBuf::from("/u").join(".config").join("herald")
        );
        assert_eq!(
            home_dir_from(|_| None, user),
            PathBuf::from("/u").join(".config").join("herald")
        );
    }

    #[test]
    fn runtime_dir_follows_os_rule() {
        let got = runtime_dir_from(
            |_| None,
            Some(PathBuf::from("/u")),
            Some(PathBuf::from("/local")),
        );
        if cfg!(windows) {
            assert_eq!(got, PathBuf::from("/local").join("herald"));
        } else {
            assert_eq!(got, PathBuf::from("/u").join(".config").join("herald"));
        }
    }
}
