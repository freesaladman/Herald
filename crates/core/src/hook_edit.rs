//! Format-preserving edits of the `[[hooks]]` entries in config.toml.

use std::path::Path;

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};

use crate::config::{ConfigError, HookConfig};
use crate::config_edit::{
    PreparedEdit, doc_is_empty_text, hand_over_comments, io_errors, parse_document, prepare,
    read_document, unrelated_comments,
};
use crate::provider::ProviderRegistry;

/// Keys of a hook, in the order they are written.
const HOOK_KEYS: [&str; 14] = [
    "name",
    "enabled",
    "on",
    "action",
    "run",
    "match",
    "cwd",
    "env",
    "catch_up",
    "respect_snooze",
    "include_test",
    "detached",
    "timeout_secs",
    "debounce_secs",
];

/// Tables a hook may carry when its text has no `[[hooks]]` header.
const HOOK_SUBTABLES: [&str; 3] = ["match", "run", "env"];

fn hooks_mut(doc: &mut DocumentMut) -> Result<&mut ArrayOfTables, Vec<ConfigError>> {
    if !doc.contains_key("hooks") {
        doc.insert("hooks", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    doc["hooks"].as_array_of_tables_mut().ok_or_else(|| {
        vec![ConfigError::new(
            "hooks",
            "must be an array of tables ([[hooks]])",
        )]
    })
}

fn entry_name(t: &Table) -> Option<&str> {
    t.get("name").and_then(Item::as_str)
}

fn position_of(tables: &ArrayOfTables, name: &str) -> Option<usize> {
    tables.iter().position(|t| entry_name(t) == Some(name))
}

fn no_such_hook(name: &str) -> Vec<ConfigError> {
    vec![ConfigError::new("name", format!("no hook named '{name}'"))]
}

/// Positions come from another document; unset them so the table sorts with its parent.
fn clear_positions(t: &mut Table) {
    t.set_position(None);
    for (_, item) in t.iter_mut() {
        match item {
            Item::Table(sub) => clear_positions(sub),
            Item::ArrayOfTables(arr) => arr.iter_mut().for_each(clear_positions),
            _ => {}
        }
    }
}

/// The comment block directly above an entry: its prefix after the last blank line.
fn attached_comments(prefix: &str) -> &str {
    let mut start = 0;
    let mut offset = 0;
    for line in prefix.split_inclusive('\n') {
        offset += line.len();
        if line.trim().is_empty() {
            start = offset;
        }
    }
    &prefix[start..]
}

/// `old` up to its last blank line, then `comments`.
fn merge_prefix(old: &str, comments: &str) -> String {
    let keep = &old[..old.len() - attached_comments(old).len()];
    let comments = comments.trim_start_matches(['\n', '\r']);
    let mut out = format!("{keep}{comments}");
    if !comments.is_empty() && !comments.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn prefix_of(t: &Table) -> &str {
    t.decor()
        .prefix()
        .and_then(|p| p.as_str())
        .unwrap_or_default()
}

/// The hook's `[[hooks]]` table as written in the file, with the comments directly above it.
pub fn hook_toml(path: &Path, name: &str) -> Result<String, Vec<ConfigError>> {
    let mut doc = parse_document(path, &read_document(path)?)?;
    let tables = hooks_mut(&mut doc)?;
    let index = position_of(tables, name).ok_or_else(|| no_such_hook(name))?;
    let mut table = tables
        .get(index)
        .cloned()
        .ok_or_else(|| no_such_hook(name))?;
    let comments = attached_comments(prefix_of(&table)).to_string();
    table.decor_mut().set_prefix(comments);
    clear_positions(&mut table);
    let mut out = ArrayOfTables::new();
    out.push(table);
    let mut single = DocumentMut::new();
    single.insert("hooks", Item::ArrayOfTables(out));
    Ok(format!("{}\n", single.to_string().trim()))
}

/// Adds a hook (`original_name` None) or replaces the entry with that name in place.
/// Keys of the old entry that `HookConfig` does not describe are kept.
pub fn save_hook(
    path: &Path,
    hook: &HookConfig,
    original_name: Option<&str>,
    registry: &ProviderRegistry,
) -> Result<(), Vec<ConfigError>> {
    let table = hook_table(hook).map_err(|e| vec![e])?;
    splice(path, table, None, true, original_name, registry)?
        .write()
        .map_err(|e| io_errors(path, &e))
}

/// Like `save_hook`, from the text of one hook table with or without its `[[hooks]]`
/// header. The table is spliced in as written, so comments inside it survive.
pub fn save_hook_toml(
    path: &Path,
    text: &str,
    original_name: Option<&str>,
    registry: &ProviderRegistry,
) -> Result<(), Vec<ConfigError>> {
    let (table, comments) = parse_hook_text(text)?;
    splice(path, table, comments, false, original_name, registry)?
        .write()
        .map_err(|e| io_errors(path, &e))
}

/// Removes the hook with `name`. Other entries are left as they are.
pub fn remove_hook(
    path: &Path,
    name: &str,
    registry: &ProviderRegistry,
) -> Result<(), Vec<ConfigError>> {
    let mut doc = parse_document(path, &read_document(path)?)?;
    let tables = hooks_mut(&mut doc)?;
    let index = position_of(tables, name).ok_or_else(|| no_such_hook(name))?;
    let removed_position = tables.get(index).and_then(Table::position);
    let removed = tables.remove(index);
    let kept = unrelated_comments(removed.decor().prefix().and_then(|p| p.as_str()));
    if tables.is_empty() {
        doc.remove("hooks");
    }
    if let Some(kept) = kept {
        hand_over_comments(&mut doc, removed_position, &kept);
    }
    prepare(path, doc.to_string(), registry)?
        .write()
        .map_err(|e| io_errors(path, &e))
}

/// Writes `enabled = false`, or removes the key when enabling.
pub fn set_hook_enabled(
    path: &Path,
    name: &str,
    enabled: bool,
    registry: &ProviderRegistry,
) -> Result<(), Vec<ConfigError>> {
    let mut doc = parse_document(path, &read_document(path)?)?;
    let tables = hooks_mut(&mut doc)?;
    let index = position_of(tables, name).ok_or_else(|| no_such_hook(name))?;
    let table = tables.get_mut(index).ok_or_else(|| no_such_hook(name))?;
    if enabled {
        table.remove("enabled");
    } else if let Some(Item::Value(v)) = table.get_mut("enabled") {
        let decor = v.decor().clone();
        *v = Value::from(false);
        *v.decor_mut() = decor;
    } else {
        table.insert("enabled", toml_edit::value(false));
    }
    prepare(path, doc.to_string(), registry)?
        .write()
        .map_err(|e| io_errors(path, &e))
}

/// Keys at their default value are left out, except the name.
fn hook_table(hook: &HookConfig) -> Result<Table, ConfigError> {
    let to_err = |e: toml::ser::Error| ConfigError::new("hook", e.to_string());
    let values = toml::Table::try_from(hook).map_err(to_err)?;
    let defaults = toml::Table::try_from(HookConfig::default()).map_err(to_err)?;
    let mut t = Table::new();
    for key in HOOK_KEYS {
        let Some(v) = values.get(key) else { continue };
        if key != "name" && defaults.get(key) == Some(v) {
            continue;
        }
        let parsed = v
            .to_string()
            .parse::<Value>()
            .map_err(|e| ConfigError::new(key, e.to_string()))?;
        t.insert(key, Item::Value(parsed));
    }
    Ok(t)
}

/// Exactly one hook table, plus all the comments before its header if it has one. Anything else is an error.
fn parse_hook_text(text: &str) -> Result<(Table, Option<String>), Vec<ConfigError>> {
    let bad = |msg: String| vec![ConfigError::new("hook", msg)];
    let doc = text
        .parse::<DocumentMut>()
        .map_err(|e| bad(e.to_string()))?;
    if !doc
        .trailing()
        .as_str()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err(bad("comments after the last key are not supported".into()));
    }
    let root = doc.as_table();
    if root.contains_key("hooks") {
        if let Some((key, _)) = root.iter().find(|(k, _)| *k != "hooks") {
            return Err(bad(format!("unexpected '{key}' next to the hook table")));
        }
        let tables = root["hooks"]
            .as_array_of_tables()
            .ok_or_else(|| bad("'hooks' must be a [[hooks]] table".into()))?;
        let [table] = tables.iter().collect::<Vec<_>>()[..] else {
            return Err(bad("text must hold exactly one hook table".into()));
        };
        let comments = prefix_of(table).to_string();
        return Ok((table.clone(), Some(comments)));
    }
    let mut table = Table::new();
    for (key, item) in root.iter() {
        let is_table = matches!(item, Item::Table(_) | Item::ArrayOfTables(_));
        if is_table && !HOOK_SUBTABLES.contains(&key) {
            return Err(bad(format!("unexpected table '{key}' in the hook text")));
        }
        if let Some((k, v)) = root.get_key_value(key) {
            table.insert_formatted(k, v.clone());
        }
    }
    Ok((table, None))
}

/// Validated new config text with `table` added or replacing the hook `original_name`.
/// `comments` (None keeps the old entry's) are the lines directly above the entry.
fn splice(
    path: &Path,
    mut table: Table,
    comments: Option<String>,
    carry_unknown: bool,
    original_name: Option<&str>,
    registry: &ProviderRegistry,
) -> Result<PreparedEdit, Vec<ConfigError>> {
    let mut doc = parse_document(path, &read_document(path)?)?;
    let empty = doc_is_empty_text(&doc);
    let tables = hooks_mut(&mut doc)?;

    let target = match original_name {
        Some(orig) => Some(position_of(tables, orig).ok_or_else(|| no_such_hook(orig))?),
        None => None,
    };
    let index = target.unwrap_or(tables.len());
    if let Some(name) = entry_name(&table) {
        let clash = tables
            .iter()
            .enumerate()
            .any(|(i, t)| Some(i) != target && entry_name(t) == Some(name));
        if clash {
            return Err(vec![ConfigError::new(
                format!("hooks[{index}].name"),
                format!("duplicate hook name '{name}'"),
            )]);
        }
    }
    clear_positions(&mut table);

    match target.and_then(|i| tables.get_mut(i)) {
        Some(slot) => {
            if carry_unknown {
                for (key, item) in slot.iter() {
                    if !HOOK_KEYS.contains(&key) && !table.contains_key(key) {
                        table.insert(key, item.clone());
                    }
                }
                clear_positions(&mut table);
            }
            table.set_position(slot.position());
            *table.decor_mut() = slot.decor().clone();
            if let Some(c) = comments {
                let merged = merge_prefix(prefix_of(slot), &c);
                table.decor_mut().set_prefix(merged);
            }
            *slot = table;
        }
        None => {
            let lead = if empty { "" } else { "\n" };
            let merged = merge_prefix(lead, comments.as_deref().unwrap_or_default());
            table.decor_mut().set_prefix(merged);
            tables.push(table);
        }
    }

    prepare(path, doc.to_string(), registry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, HookAction, RunSpec};
    use crate::testing::{FakeProvider, FakeProviderFactory};
    use pretty_assertions::assert_eq;
    use std::sync::Arc;

    fn registry() -> ProviderRegistry {
        ProviderRegistry::new(vec![Arc::new(
            FakeProviderFactory::new(FakeProvider::new()),
        )])
    }

    fn hook(name: &str) -> HookConfig {
        HookConfig {
            name: name.into(),
            on: vec!["record.activated".into()],
            action: Some(HookAction::OpenUrl),
            ..HookConfig::default()
        }
    }

    fn load(path: &Path) -> Config {
        Config::load(path).expect("config parses")
    }

    fn names(path: &Path) -> Vec<String> {
        load(path).hooks.into_iter().map(|h| h.name).collect()
    }

    const FILE: &str = "# top\n\n# first hook\n[[hooks]]\nname = \"a\"\non = [\"x.y\"]\naction = \"open-url\"\nmine = \"keep\" # note\n\n# second hook\n[[hooks]]\nname = \"b\"\non = [\"x.y\"]\naction = \"open-url\"\n";

    fn setup(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    #[test]
    fn add_to_default_template_omits_defaults_and_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut h = hook("n1");
        h.action = None;
        h.run = Some(RunSpec {
            default: Some(vec!["prog".into(), "{url}".into()]),
            ..RunSpec::default()
        });
        h.r#match.insert(
            "pr.title".into(),
            crate::config::MatchValue::One("a*".into()),
        );
        h.env.insert("K".into(), "v".into());
        h.timeout_secs = 30;

        save_hook(&path, &h, None, &registry()).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        let added = &text[text.find("name = \"n1\"").unwrap()..];
        for line in Config::default_toml()
            .lines()
            .filter(|l| l.starts_with('#'))
        {
            assert!(text.contains(line), "lost comment: {line}");
        }
        assert!(text.contains("\n[[hooks]]\nname = \"n1\"\non = [\"record.activated\"]\n"));
        for absent in [
            "enabled",
            "catch_up",
            "include_test",
            "detached",
            "debounce_secs",
        ] {
            assert!(
                !added.lines().any(|l| l.starts_with(&format!("{absent} ="))),
                "{absent} written"
            );
        }
        let cfg = load(&path);
        assert_eq!(cfg.hooks.len(), 2);
        assert_eq!(cfg.hooks[1], h);
    }

    #[test]
    fn replace_keeps_position_comments_and_unknown_keys() {
        let (_d, path) = setup(FILE);
        let mut h = hook("renamed");
        h.catch_up = true;

        save_hook(&path, &h, Some("a"), &registry()).unwrap();

        let out = std::fs::read_to_string(&path).unwrap();
        for c in [
            "# top",
            "# first hook",
            "# second hook",
            "mine = \"keep\" # note",
        ] {
            assert!(out.contains(c), "lost {c}: {out}");
        }
        assert!(out.find("# first hook") < out.find("renamed"));
        assert!(out.find("renamed") < out.find("# second hook"));
        assert_eq!(names(&path), ["renamed", "b"]);
        assert!(load(&path).hooks[0].catch_up);
    }

    #[test]
    fn name_clashes_and_unknown_names_leave_the_file_untouched() {
        let (_d, path) = setup(FILE);
        let before = std::fs::read(&path).unwrap();
        let reg = registry();

        let dup_add = save_hook(&path, &hook("a"), None, &reg).unwrap_err();
        assert_eq!(dup_add[0].path, "hooks[2].name");
        let dup_rename = save_hook(&path, &hook("b"), Some("a"), &reg).unwrap_err();
        assert_eq!(dup_rename[0].path, "hooks[0].name");
        assert!(save_hook(&path, &hook("c"), Some("zzz"), &reg).is_err());
        assert!(remove_hook(&path, "zzz", &reg).is_err());
        assert!(set_hook_enabled(&path, "zzz", false, &reg).is_err());
        assert!(hook_toml(&path, "zzz").is_err());

        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn guard_violation_is_rejected_without_writing() {
        let (_d, path) = setup(FILE);
        let before = std::fs::read(&path).unwrap();
        let mut h = hook("a");
        h.action = None;
        h.run = Some(RunSpec {
            default: Some(vec!["{url}".into()]),
            ..RunSpec::default()
        });

        let errs = save_hook(&path, &h, Some("a"), &registry()).unwrap_err();

        assert!(errs.iter().any(|e| e.path == "hooks[0].run.default"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!path.with_file_name("config.toml.tmp").exists());
    }

    #[test]
    fn hook_toml_round_trips_through_save_hook_toml() {
        let (_d, path) = setup(FILE);
        let reg = registry();

        let text = hook_toml(&path, "a").unwrap();
        assert_eq!(
            text,
            "# first hook\n[[hooks]]\nname = \"a\"\non = [\"x.y\"]\naction = \"open-url\"\nmine = \"keep\" # note\n"
        );
        save_hook_toml(&path, &text, Some("a"), &reg).unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    }

    #[test]
    fn save_hook_toml_splices_text_with_or_without_header() {
        let (_d, path) = setup(FILE);
        let reg = registry();

        let headerless = "name = \"a\" # inline\n# about on\non = [\"p.q\"]\naction = \"open-url\"\n[env]\nK = \"v\"\n";
        save_hook_toml(&path, headerless, Some("a"), &reg).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("# about on\non = [\"p.q\"]"), "{out}");
        assert!(out.contains("# first hook") && out.contains("# second hook"));
        assert_eq!(load(&path).hooks[0].env["K"], "v");

        let with_header = "# fresh\n[[hooks]]\nname = \"c\"\non = [\"x\"]\nrun.default = [\"prog\"]\n[hooks.match]\n\"a.b\" = \"c*\"\n";
        save_hook_toml(&path, with_header, None, &reg).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("\n# fresh\n[[hooks]]\nname = \"c\""), "{out}");
        assert_eq!(names(&path), ["a", "b", "c"]);
        assert_eq!(load(&path).hooks[2].r#match.len(), 1);
    }

    #[test]
    fn save_hook_toml_rejects_anything_but_one_hook_table() {
        let (_d, path) = setup(FILE);
        let before = std::fs::read(&path).unwrap();
        let reg = registry();
        let ok = "name = \"a\"\non = [\"x\"]\naction = \"open-url\"\n";
        let cases = [
            format!("[[hooks]]\n{ok}\n[[hooks]]\nname = \"z\"\n"),
            format!("[[hooks]]\n{ok}\n[polling]\nfast_secs = 60\n"),
            format!("{ok}[polling]\nfast_secs = 60\n"),
            format!("[[hooks]]\n{ok}other = 1\n[other]\nx = 1\n"),
            format!("{ok}# trailing\n"),
            "name = [".to_string(),
        ];
        for text in &cases {
            assert!(
                save_hook_toml(&path, text, Some("a"), &reg).is_err(),
                "accepted: {text}"
            );
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn set_enabled_writes_false_and_removes_the_key_when_true() {
        let (_d, path) = setup(FILE);
        let reg = registry();

        set_hook_enabled(&path, "a", false, &reg).unwrap();
        assert!(!load(&path).hooks[0].enabled);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("enabled = false")
        );

        set_hook_enabled(&path, "a", false, &reg).unwrap();
        set_hook_enabled(&path, "a", true, &reg).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    }

    #[test]
    fn remove_from_default_template_keeps_the_header_comments() {
        let (_d, path) = setup(Config::default_toml());
        remove_hook(&path, "open-link", &registry()).unwrap();

        let out = std::fs::read_to_string(&path).unwrap();
        assert!(!out.contains("name = \"open-link\""));
        for line in Config::default_toml()
            .lines()
            .filter(|l| l.starts_with('#'))
        {
            let attached = line.contains("open-link");
            assert!(attached || out.contains(line), "lost comment: {line}");
        }
    }

    #[test]
    fn save_hook_toml_keeps_comments_above_a_blank_line_before_the_header() {
        let (_d, path) = setup(FILE);
        let text = "# section\n\n# attached\n[[hooks]]\nname = \"c\"\non = [\"x\"]\naction = \"open-url\"\n";
        save_hook_toml(&path, text, None, &registry()).unwrap();

        let out = std::fs::read_to_string(&path).unwrap();
        assert!(
            out.contains("# section\n\n# attached\n[[hooks]]\nname = \"c\""),
            "{out}"
        );
    }

    #[test]
    fn remove_drops_only_that_hook() {
        let (_d, path) = setup(FILE);
        let reg = registry();

        remove_hook(&path, "a", &reg).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert_eq!(names(&path), ["b"]);
        assert!(out.contains("# second hook") && !out.contains("# first hook"));

        remove_hook(&path, "b", &reg).unwrap();
        assert!(load(&path).hooks.is_empty());
    }
}
