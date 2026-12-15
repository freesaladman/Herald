//! Commands behind the main window's hook editor and run history.

use herald_core::config::{Config, HookConfig};
use herald_core::event::Event;
use herald_core::hook_edit;
use herald_core::hooks::{self, HookExplain, RunNowError};
use herald_core::store::{HookRun, HookRunQuery, HookRunRecord};
use tauri::{AppHandle, State};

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

    #[test]
    fn run_now_errors_read_as_sentences() {
        assert!(run_now_message(&RunNowError::AlreadyRunning).contains("already running"));
        assert!(run_now_message(&RunNowError::Stopped).contains("stopped"));
    }
}
