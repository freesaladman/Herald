//! Commands behind the main window's hook editor and run history.

use chrono::{DateTime, Duration, Utc};
use herald_core::config::{Config, HookConfig};
use herald_core::event::Event;
use herald_core::hook_edit;
use herald_core::hooks::{self, HookExplain, HookGate, RunNowError};
use herald_core::store::{EventCursor, EventQuery, HookRun, HookRunQuery, HookRunRecord, Store};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::{config_path, engine, format_config_errors};
use crate::{EngineHandle, build_registry, reload_config_if_changed};

#[tauri::command]
pub fn list_hooks(engine_h: State<'_, EngineHandle>) -> Result<Vec<HookConfig>, String> {
    Ok(engine(&engine_h)?.config().hooks.clone())
}

#[tauri::command]
pub fn get_hook_toml(engine_h: State<'_, EngineHandle>, name: String) -> Result<String, String> {
    let engine = engine(&engine_h)?;
    hook_edit::hook_toml(&config_path(&engine), &name).map_err(|e| format_config_errors(&e))
}

#[tauri::command]
pub fn save_hook(
    app: AppHandle,
    engine_h: State<'_, EngineHandle>,
    hook: HookConfig,
    original_name: Option<String>,
) -> Result<(), String> {
    let engine = engine(&engine_h)?;
    hook_edit::save_hook(
        &config_path(&engine),
        &hook,
        original_name.as_deref(),
        &build_registry(),
    )
    .map_err(|e| format_config_errors(&e))?;
    reload_config_if_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn save_hook_toml(
    app: AppHandle,
    engine_h: State<'_, EngineHandle>,
    text: String,
    original_name: Option<String>,
) -> Result<(), String> {
    let engine = engine(&engine_h)?;
    hook_edit::save_hook_toml(
        &config_path(&engine),
        &text,
        original_name.as_deref(),
        &build_registry(),
    )
    .map_err(|e| format_config_errors(&e))?;
    reload_config_if_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn remove_hook(
    app: AppHandle,
    engine_h: State<'_, EngineHandle>,
    name: String,
) -> Result<(), String> {
    let engine = engine(&engine_h)?;
    hook_edit::remove_hook(&config_path(&engine), &name, &build_registry())
        .map_err(|e| format_config_errors(&e))?;
    reload_config_if_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn set_hook_enabled(
    app: AppHandle,
    engine_h: State<'_, EngineHandle>,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    let engine = engine(&engine_h)?;
    hook_edit::set_hook_enabled(&config_path(&engine), &name, enabled, &build_registry())
        .map_err(|e| format_config_errors(&e))?;
    reload_config_if_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn list_hook_runs(
    engine_h: State<'_, EngineHandle>,
    query: HookRunQuery,
) -> Result<Vec<HookRunRecord>, String> {
    let store = engine(&engine_h)?.store();
    store.hook_runs(&query).await.map_err(|e| e.to_string())
}

const SCAN_PAGE: u32 = 500;
const SCAN_CAP: u32 = 5000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookMatchPreview {
    pub matches: Vec<Event>,
    pub scanned: u32,
    pub truncated: bool,
}

fn clamp_hours(hours: u32) -> i64 {
    i64::from(hours.clamp(1, 4320))
}

/// Walks stored events newest first, collecting up to `limit` matches of `hook`. Truncated when a
/// cap (`limit`, or `max_scanned` when set) stopped the scan with events possibly left.
async fn scan_matches(
    store: &dyn Store,
    hook: &HookConfig,
    after: DateTime<Utc>,
    limit: u32,
    page_size: u32,
    max_scanned: Option<u32>,
) -> Result<HookMatchPreview, String> {
    let gate = HookGate::new(hook);
    let query = EventQuery {
        after_utc: Some(after),
        ..Default::default()
    };
    let mut out = HookMatchPreview {
        matches: Vec::new(),
        scanned: 0,
        truncated: false,
    };
    let max_scanned = max_scanned.unwrap_or(u32::MAX);
    let mut cursor: Option<EventCursor> = None;
    while out.scanned < max_scanned {
        let want = page_size.min(max_scanned - out.scanned);
        let page = store
            .query_events(&query, cursor.as_ref(), want)
            .await
            .map_err(|e| e.to_string())?;
        let len = page.len();
        let full = len as u32 >= want;
        let mut next = None;
        for (i, event) in page.into_iter().enumerate() {
            out.scanned += 1;
            let Some(seq) = event.seq else {
                return Ok(out);
            };
            next = Some(EventCursor {
                occurred_utc: event.occurred_utc,
                seq,
            });
            let Ok(json) = serde_json::to_value(&event) else {
                continue;
            };
            if gate.matches(&event, &json) {
                out.matches.push(event);
                if out.matches.len() as u32 >= limit {
                    out.truncated = i + 1 < len || full;
                    return Ok(out);
                }
            }
        }
        if !full {
            return Ok(out);
        }
        cursor = next;
    }
    out.truncated = true;
    Ok(out)
}

#[tauri::command]
pub async fn list_hook_last_runs(
    engine_h: State<'_, EngineHandle>,
) -> Result<Vec<HookRunRecord>, String> {
    let store = engine(&engine_h)?.store();
    store.hook_last_runs().await.map_err(|e| e.to_string())
}

/// Matches of a draft hook (unsaved; `enabled` ignored) among recent stored events.
#[tauri::command]
pub async fn preview_hook_matches(
    engine_h: State<'_, EngineHandle>,
    hook: HookConfig,
    since_hours: u32,
    limit: u32,
) -> Result<HookMatchPreview, String> {
    let store = engine(&engine_h)?.store();
    let after = Utc::now() - Duration::hours(clamp_hours(since_hours));
    scan_matches(
        &*store,
        &hook,
        after,
        limit.clamp(1, 100),
        SCAN_PAGE,
        Some(SCAN_CAP),
    )
    .await
}

#[tauri::command]
pub async fn last_hook_match(
    engine_h: State<'_, EngineHandle>,
    name: String,
    since_hours: u32,
) -> Result<Option<Event>, String> {
    let (hook, store) = {
        let engine = engine(&engine_h)?;
        let hook = engine
            .config()
            .hooks
            .iter()
            .find(|h| h.name == name)
            .cloned()
            .ok_or_else(|| run_now_message(&RunNowError::UnknownHook))?;
        (hook, engine.store())
    };
    let after = Utc::now() - Duration::hours(clamp_hours(since_hours));
    let found = scan_matches(&*store, &hook, after, 1, SCAN_PAGE, None).await?;
    Ok(found.matches.into_iter().next())
}

/// Opens the existing config file; never creates it.
#[tauri::command]
pub fn open_config_file(app: AppHandle, engine_h: State<'_, EngineHandle>) -> Result<(), String> {
    let path = config_path(&*engine(&engine_h)?);
    if !path.is_file() {
        return Err("The config file does not exist yet.".into());
    }
    let text = path.to_string_lossy().into_owned();
    if let Err(e) = app.opener().open_path(text, None::<&str>) {
        tracing::warn!("opener failed for the config file: {e}");
        spawn_fallback_editor(&path).map_err(|e| {
            tracing::warn!("fallback editor failed: {e}");
            "Could not open the config file.".to_string()
        })?;
    }
    Ok(())
}

fn spawn_fallback_editor(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut cmd = std::process::Command::new("notepad.exe");
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg("-t");
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    let mut child = cmd.arg(path).spawn()?;
    // Reap off-thread so the child never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

async fn stored_event(engine: &herald_core::engine::Engine, id: &str) -> Result<Event, String> {
    engine
        .store()
        .get_event(id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| RunNowError::UnknownEvent.to_string())
}

#[tauri::command]
pub async fn explain_hooks(
    engine_h: State<'_, EngineHandle>,
    event_id: String,
) -> Result<Vec<HookExplain>, String> {
    let engine = engine(&engine_h)?;
    let event = stored_event(&engine, &event_id).await?;
    Ok(hooks::explain(&engine.config(), &event))
}

#[tauri::command]
pub async fn preview_run_now(
    engine_h: State<'_, EngineHandle>,
    name: String,
    event_id: String,
) -> Result<HookExplain, String> {
    let engine = engine(&engine_h)?;
    let event = test_copy(stored_event(&engine, &event_id).await?);
    preview_for(&engine.config(), &name, &event)
}

/// Async: it waits for the run to finish.
#[tauri::command]
pub async fn run_hook_now(
    engine_h: State<'_, EngineHandle>,
    name: String,
    event_id: String,
) -> Result<HookRun, String> {
    let engine = engine(&engine_h)?;
    let rx = engine
        .run_hook_now(&name, &event_id)
        .await
        .map_err(|e| run_now_message(&e))?;
    // The receiver only resolves while the runner lives, and shutdown waits on this Arc.
    drop(engine);
    match rx.await {
        Ok(result) => result.map_err(|e| run_now_message(&e)),
        Err(_) => Err(run_now_message(&RunNowError::Stopped)),
    }
}

/// The copy a forced run uses.
fn test_copy(mut event: Event) -> Event {
    event.test = true;
    event
}

fn preview_for(config: &Config, name: &str, event: &Event) -> Result<HookExplain, String> {
    let hook = config
        .hooks
        .iter()
        .find(|h| h.name == name)
        .ok_or_else(|| run_now_message(&RunNowError::UnknownHook))?;
    Ok(hooks::preview(hook, event))
}

fn run_now_message(e: &RunNowError) -> String {
    match e {
        RunNowError::UnknownHook => "That hook no longer exists.".into(),
        RunNowError::UnknownEvent => "That event is no longer stored.".into(),
        RunNowError::AlreadyRunning => "This hook is already running for this subject.".into(),
        RunNowError::Stopped => "The hook runner stopped before the run finished.".into(),
        RunNowError::Store(e) => format!("Could not read the store: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use herald_core::event::{ConnectionRef, event_types};

    use super::*;

    fn hook(name: &str) -> HookConfig {
        HookConfig {
            name: name.into(),
            enabled: false,
            ..Default::default()
        }
    }

    fn event() -> Event {
        let now = Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
        Event::new(
            ConnectionRef {
                id: "c".into(),
                provider: "ado".into(),
            },
            event_types::PR_CREATED,
            now,
            now,
            "PR 1",
            "c:pr:1",
        )
        .with_id("e1")
    }

    #[test]
    fn test_copy_marks_test_without_touching_the_original() {
        let original = event();
        assert!(!original.test);
        assert!(test_copy(original.clone()).test);
        assert!(!original.test);
    }

    #[test]
    fn preview_finds_disabled_hooks_and_rejects_unknown_ones() {
        let mut config = Config::default();
        config.hooks.push(hook("off"));
        let out = preview_for(&config, "off", &test_copy(event())).unwrap();
        assert_eq!(out.hook, "off");
        assert!(out.matched);
        assert_eq!(
            preview_for(&config, "nope", &event()).unwrap_err(),
            "That hook no longer exists."
        );
    }

    mod scan {
        use herald_core::config::HookAction;
        use herald_core::store::SqliteStore;

        use super::*;

        async fn seeded(n: u32) -> SqliteStore {
            let store = SqliteStore::open_in_memory().unwrap();
            let base = Utc::now() - Duration::hours(1);
            for i in 0..n {
                let t = base + Duration::seconds(i64::from(i));
                let e = Event::new(
                    ConnectionRef {
                        id: "c".into(),
                        provider: "ado".into(),
                    },
                    event_types::PR_CREATED,
                    t,
                    t,
                    format!("PR {i}"),
                    format!("c:pr:{i}"),
                )
                .with_id(format!("e{i}"));
                store.insert_event_if_new(&e).await.unwrap();
            }
            store
        }

        fn all(name: &str) -> HookConfig {
            HookConfig {
                on: vec!["*".into()],
                ..hook(name)
            }
        }

        fn after() -> DateTime<Utc> {
            Utc::now() - Duration::hours(24)
        }

        #[tokio::test]
        async fn stops_at_limit_and_reports_truncated() {
            let store = seeded(10).await;
            let r = scan_matches(&store, &all("h"), after(), 3, 500, Some(5000))
                .await
                .unwrap();
            assert_eq!(r.matches.len(), 3);
            assert!(r.truncated);
            assert_eq!(r.matches[0].title, "PR 9");
        }

        #[tokio::test]
        async fn limit_on_last_event_of_a_partial_page_is_not_truncated() {
            let store = seeded(3).await;
            let r = scan_matches(&store, &all("h"), after(), 3, 500, Some(5000))
                .await
                .unwrap();
            assert_eq!((r.matches.len(), r.truncated), (3, false));
        }

        #[tokio::test]
        async fn exhausting_the_store_is_not_truncated() {
            let store = seeded(4).await;
            let r = scan_matches(&store, &all("h"), after(), 10, 500, Some(5000))
                .await
                .unwrap();
            assert_eq!((r.matches.len(), r.scanned, r.truncated), (4, 4, false));
        }

        #[tokio::test]
        async fn scanned_cap_truncates() {
            let store = seeded(10).await;
            let mut h = hook("h");
            h.on = vec!["no.such.type".into()];
            let r = scan_matches(&store, &h, after(), 5, 4, Some(6))
                .await
                .unwrap();
            assert_eq!((r.matches.len(), r.scanned, r.truncated), (0, 6, true));
        }

        #[tokio::test]
        async fn uncapped_scan_finds_a_match_beyond_the_cap() {
            let store = seeded(10).await;
            let mut h = all("h");
            h.r#match.insert(
                "title".into(),
                herald_core::config::MatchValue::One("PR 0".into()),
            );
            let capped = scan_matches(&store, &h, after(), 1, 3, Some(6))
                .await
                .unwrap();
            assert!(capped.matches.is_empty() && capped.truncated);
            let r = scan_matches(&store, &h, after(), 1, 3, None).await.unwrap();
            assert_eq!(r.matches.len(), 1);
            assert_eq!(r.matches[0].title, "PR 0");
        }

        #[tokio::test]
        async fn pages_across_the_cursor_without_gaps() {
            let store = seeded(7).await;
            let r = scan_matches(&store, &all("h"), after(), 100, 3, Some(5000))
                .await
                .unwrap();
            let titles: Vec<_> = r.matches.iter().map(|e| e.title.clone()).collect();
            assert_eq!(
                titles,
                ["PR 6", "PR 5", "PR 4", "PR 3", "PR 2", "PR 1", "PR 0"]
            );
            assert_eq!(r.scanned, 7);
            assert!(!r.truncated);
        }

        #[tokio::test]
        async fn open_url_hook_skips_events_without_a_url() {
            let store = seeded(3).await;
            let mut h = all("h");
            h.action = Some(HookAction::OpenUrl);
            let r = scan_matches(&store, &h, after(), 5, 500, Some(5000))
                .await
                .unwrap();
            assert!(r.matches.is_empty());
            assert_eq!(r.scanned, 3);
        }

        #[test]
        fn since_hours_is_clamped() {
            assert_eq!(clamp_hours(0), 1);
            assert_eq!(clamp_hours(100), 100);
            assert_eq!(clamp_hours(u32::MAX), 4320);
        }
    }

    #[test]
    fn run_now_errors_read_as_sentences() {
        assert!(run_now_message(&RunNowError::AlreadyRunning).contains("already running"));
        assert!(run_now_message(&RunNowError::Stopped).contains("stopped"));
    }
}
