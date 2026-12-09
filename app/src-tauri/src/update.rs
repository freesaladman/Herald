//! Daily update check, the once-a-day toast and the tray "Update to vX" item.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDate, Utc};
use herald_core::config::ToastConfig;
use herald_core::event::Severity;
use serde::Serialize;
use tauri::menu::MenuItem;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};

use crate::EngineHandle;
use crate::alerts::{Alerts, info_card};
use crate::ui_state::{LAST_VERSION_KEY, UPDATE_ALERTED_KEY, UiStateCache};

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
const ALERT_RETRY: Duration = Duration::from_secs(60 * 60);
const CHECK_EVERY: chrono::Duration = chrono::Duration::hours(24);
pub const EVENT_UPDATE_STATE: &str = "herald://update-state";
const MENU_ID: &str = "update";
const DATE_FORMAT: &str = "%Y-%m-%d";

/// What the pane footer shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    pub version: Option<String>,
    pub installing: bool,
    pub checking: bool,
    pub failed: bool,
}

pub fn state(app: &AppHandle) -> UpdateState {
    let Some(c) = app.try_state::<UpdateChecker>() else {
        return UpdateState::default();
    };
    UpdateState {
        version: c.pending_version(),
        installing: c.installing.load(Ordering::SeqCst),
        checking: c.checking.load(Ordering::SeqCst),
        failed: c.failed.load(Ordering::SeqCst),
    }
}

fn emit_state(app: &AppHandle) {
    if let Err(e) = app.emit(EVENT_UPDATE_STATE, state(app)) {
        tracing::warn!(error = %e, "emit update-state failed");
    }
}

struct Pending {
    version: String,
    update: Update,
}

/// Owns the check task, the pending update and its tray item. Managed state.
pub struct UpdateChecker {
    task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    pending: Mutex<Option<Pending>>,
    item: Mutex<Option<MenuItem<tauri::Wry>>>,
    installing: AtomicBool,
    /// A manual check is running; extra clicks are ignored.
    checking: AtomicBool,
    /// The last check or install failed.
    failed: AtomicBool,
    /// Set by the updater's exit hook: the app is already shut down, so a failure must restart.
    torn_down: Arc<AtomicBool>,
}

impl UpdateChecker {
    pub fn spawn(app: &AppHandle) -> Self {
        Self {
            task: Mutex::new(Some(tauri::async_runtime::spawn(run(app.clone())))),
            pending: Mutex::new(None),
            item: Mutex::new(None),
            installing: AtomicBool::new(false),
            checking: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            torn_down: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn abort(&self) {
        if let Some(h) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            h.abort();
        }
    }

    fn pending_version(&self) -> Option<String> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.as_ref().map(|p| p.version.clone())
    }
}

fn should_alert(last: Option<&str>, today: NaiveDate) -> bool {
    last.and_then(|s| NaiveDate::parse_from_str(s, DATE_FORMAT).ok()) != Some(today)
}

/// The previous version when this launch is the first one after an upgrade. A first-ever
/// launch has nothing stored, so it stays quiet.
fn updated_from<'a>(last: Option<&'a str>, current: &str) -> Option<&'a str> {
    last.filter(|l| !l.is_empty() && *l != current)
}

fn announce_update(app: &AppHandle) {
    let (Some(cache), Some(alerts)) = (app.try_state::<UiStateCache>(), app.try_state::<Alerts>())
    else {
        return;
    };
    let current = env!("CARGO_PKG_VERSION");
    let last = cache.get(LAST_VERSION_KEY);
    if let Some(from) = updated_from(last.as_deref(), current) {
        tracing::info!(%from, to = current, "updated");
        // An open pane already shows the version in its footer.
        if !crate::windows::pane_visible(app) {
            alerts.show(info_card(
                format!("app-update-{}", Utc::now().timestamp_millis()),
                format!("Herald updated to v{current}"),
                format!("Was v{from}"),
                &toast_config(app),
            ));
        }
    }
    if last.as_deref() != Some(current) {
        cache.set(LAST_VERSION_KEY, current);
    }
}

fn check_due(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last.is_none_or(|t| now - t >= CHECK_EVERY)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Available(String),
    UpToDate,
    /// Errors, including ReleaseNotFound, are retried next tick.
    Failed,
}

impl Outcome {
    /// Only a real answer counts.
    fn answered(&self) -> bool {
        !matches!(self, Self::Failed)
    }
}

/// Toast title, body and whether it is a warning for a manual check result.
fn outcome_message(outcome: &Outcome, current: &str) -> (String, String, bool) {
    match outcome {
        Outcome::Available(v) => (
            format!("Herald v{v} is available"),
            "Update from the tray menu".to_string(),
            false,
        ),
        Outcome::UpToDate => (
            "Herald is up to date".to_string(),
            format!("Running v{current}"),
            false,
        ),
        Outcome::Failed => (
            "Update check failed".to_string(),
            "See the Herald log".to_string(),
            true,
        ),
    }
}

fn should_withdraw(has_pending: bool, installing: bool) -> bool {
    has_pending && !installing
}

fn menu_label(version: &str, installing: bool) -> String {
    if installing {
        format!("Updating to v{version}...")
    } else {
        format!("Update to v{version}")
    }
}

async fn run(app: AppHandle) {
    tokio::time::sleep(FIRST_CHECK_DELAY).await;
    announce_update(&app);
    let mut last_check: Option<DateTime<Utc>> = None;
    loop {
        let now = Utc::now();
        // Wall-clock, not a 24 h sleep: monotonic timers stall while the OS sleeps.
        if check_due(last_check, now) && check(&app).await.answered() {
            last_check = Some(now);
        }
        alert_if_due(&app);
        tokio::time::sleep(ALERT_RETRY).await;
    }
}

async fn check(app: &AppHandle) -> Outcome {
    let outcome = check_inner(app).await;
    if let Some(c) = app.try_state::<UpdateChecker>() {
        c.failed.store(outcome == Outcome::Failed, Ordering::SeqCst);
    }
    emit_state(app);
    outcome
}

async fn check_inner(app: &AppHandle) -> Outcome {
    let Some(checker) = app.try_state::<UpdateChecker>() else {
        return Outcome::Failed;
    };
    let handle = app.clone();
    let torn_down = checker.torn_down.clone();
    // The Update returned carries this hook, and it is the one that gets installed.
    let updater = app
        .updater_builder()
        .on_before_exit(move || {
            torn_down.store(true, Ordering::SeqCst);
            crate::prepare_exit(&handle);
            handle.cleanup_before_exit();
        })
        .build();
    let result = match updater {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    match result {
        Ok(Some(update)) => {
            let found = update.version.clone();
            // Held across the item update so an install starting now sees one state or the other.
            let mut pending = checker
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if checker.installing.load(Ordering::SeqCst) {
                tracing::debug!("update found while installing; keeping the current one");
            } else if pending.as_ref().map(|p| p.version.as_str()) != Some(update.version.as_str())
            {
                let version = update.version.clone();
                tracing::info!(%version, "update available");
                *pending = Some(Pending {
                    version: version.clone(),
                    update,
                });
                show_item(app, &checker, &version);
            }
            Outcome::Available(found)
        }
        Ok(None) => {
            tracing::debug!("no update available");
            withdraw(app, &checker);
            Outcome::UpToDate
        }
        // The plugin returns this for any non-2xx response, so it may be an outage or rate limit.
        Err(UpdaterError::ReleaseNotFound) => {
            tracing::info!("update manifest not found or not served");
            Outcome::Failed
        }
        Err(e) => {
            tracing::warn!(error = %e, "update check failed");
            Outcome::Failed
        }
    }
}

/// Drops a pending update the server no longer offers. Same lock order as `check` and
/// `install`, and a running install keeps its update.
fn withdraw(app: &AppHandle, checker: &UpdateChecker) {
    let mut pending = checker
        .pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !should_withdraw(pending.is_some(), checker.installing.load(Ordering::SeqCst)) {
        return;
    }
    tracing::info!("update withdrawn");
    *pending = None;
    let item = checker
        .item
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let (Some(item), Some(menu)) = (item, crate::tray::menu(app))
        && let Err(e) = menu.remove(&item)
    {
        tracing::warn!(error = %e, "removing update tray item failed");
    }
}

fn show_item(app: &AppHandle, checker: &UpdateChecker, version: &str) {
    let label = menu_label(version, false);
    let mut slot = checker.item.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(item) = slot.as_ref() {
        let _ = item.set_text(label);
        return;
    }
    let Some(menu) = crate::tray::menu(app) else {
        tracing::warn!("tray menu unavailable; update item not added");
        return;
    };
    match MenuItem::with_id(app, MENU_ID, label, true, None::<&str>) {
        Ok(item) => match menu.insert(&item, 0) {
            Ok(()) => *slot = Some(item),
            Err(e) => tracing::warn!(error = %e, "adding update tray item failed"),
        },
        Err(e) => tracing::warn!(error = %e, "creating update tray item failed"),
    }
}

fn toast_config(app: &AppHandle) -> ToastConfig {
    app.try_state::<EngineHandle>()
        .and_then(|h| h.get())
        .map(|e| e.config().toast.clone())
        .unwrap_or_default()
}

fn alert_if_due(app: &AppHandle) {
    let (Some(checker), Some(cache), Some(alerts)) = (
        app.try_state::<UpdateChecker>(),
        app.try_state::<UiStateCache>(),
        app.try_state::<Alerts>(),
    ) else {
        return;
    };
    let Some(version) = checker.pending_version() else {
        return;
    };
    if checker.installing.load(Ordering::SeqCst) {
        return;
    }
    // The once-a-day toast follows the user's local day on purpose.
    let today = Local::now().date_naive();
    if !should_alert(cache.get(UPDATE_ALERTED_KEY).as_deref(), today)
        || Alerts::suppressed(app)
        || crate::windows::pane_visible(app)
    {
        return;
    }
    alerts.show(info_card(
        format!("app-update-{}", Utc::now().timestamp_millis()),
        format!("Herald v{version} is available"),
        "Update from the tray menu".to_string(),
        &toast_config(app),
    ));
    cache.set(UPDATE_ALERTED_KEY, &today.format(DATE_FORMAT).to_string());
}

/// Tray click. Runs on the main thread, so the work is spawned.
pub fn on_menu(app: &AppHandle) {
    tauri::async_runtime::spawn(install(app.clone()));
}

/// Tray "Check for updates". Runs on the main thread, so the work is spawned.
pub fn on_check_menu(app: &AppHandle) {
    tauri::async_runtime::spawn(check_manually(app.clone()));
}

pub async fn check_manually(app: AppHandle) {
    let Some(checker) = app.try_state::<UpdateChecker>() else {
        return;
    };
    if checker.installing.load(Ordering::SeqCst) || checker.checking.swap(true, Ordering::SeqCst) {
        return;
    }
    checker.failed.store(false, Ordering::SeqCst);
    emit_state(&app);
    let outcome = check(&app).await;
    checker.checking.store(false, Ordering::SeqCst);
    emit_state(&app);
    // An open pane shows the result in its footer.
    if crate::windows::pane_visible(&app) {
        return;
    }
    let Some(alerts) = app.try_state::<Alerts>() else {
        return;
    };
    let (title, body, warn) = outcome_message(&outcome, env!("CARGO_PKG_VERSION"));
    let mut card = info_card(
        format!("app-update-{}", Utc::now().timestamp_millis()),
        title,
        body,
        &toast_config(&app),
    );
    if warn {
        card.severity = Severity::Warn;
    }
    alerts.show(card);
}

fn set_installing(app: &AppHandle, checker: &UpdateChecker, version: &str, installing: bool) {
    checker.installing.store(installing, Ordering::SeqCst);
    let slot = checker.item.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(item) = slot.as_ref() {
        let _ = item.set_text(menu_label(version, installing));
        let _ = item.set_enabled(!installing);
    }
    drop(slot);
    emit_state(app);
}

async fn install(app: AppHandle) {
    let Some(checker) = app.try_state::<UpdateChecker>() else {
        return;
    };
    let (version, update) = {
        let pending = checker
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(p) = pending.as_ref() else {
            return;
        };
        if checker.installing.swap(true, Ordering::SeqCst) {
            return;
        }
        (p.version.clone(), p.update.clone())
    };
    set_installing(&app, &checker, &version, true);

    tracing::info!(%version, "downloading update");
    let outcome = match update.download(|_, _| {}, || {}).await {
        Ok(bytes) => {
            tracing::info!(%version, "update downloaded");
            // install() blocks and, on Windows, never returns on success.
            tauri::async_runtime::spawn_blocking(move || {
                tracing::info!("launching installer");
                update.install(bytes)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
        }
        Err(e) => Err(e.to_string()),
    };
    match outcome {
        Ok(()) => crate::request_restart(&app),
        Err(error) => {
            tracing::warn!(%error, "update failed");
            if checker.torn_down.load(Ordering::SeqCst) {
                crate::request_restart(&app);
            } else {
                checker.failed.store(true, Ordering::SeqCst);
                set_installing(&app, &checker, &version, false);
                show_failure(&app);
            }
        }
    }
}

fn show_failure(app: &AppHandle) {
    if crate::windows::pane_visible(app) {
        return;
    }
    let Some(alerts) = app.try_state::<Alerts>() else {
        return;
    };
    let mut card = info_card(
        format!("app-update-{}", Utc::now().timestamp_millis()),
        "Update failed",
        "See the Herald log".to_string(),
        &toast_config(app),
    );
    card.severity = Severity::Warn;
    alerts.show(card);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, DATE_FORMAT).unwrap()
    }

    #[test]
    fn should_alert_when_unset_unparsable_or_another_day() {
        let today = day("2026-12-08");
        assert!(should_alert(None, today));
        assert!(should_alert(Some(""), today));
        assert!(should_alert(Some("garbage"), today));
        assert!(should_alert(Some("2026-12-07"), today));
        assert!(!should_alert(Some("2026-12-08"), today));
    }

    #[test]
    fn updated_from_only_when_a_different_version_was_stored() {
        assert_eq!(updated_from(None, "1.2.3"), None);
        assert_eq!(updated_from(Some(""), "1.2.3"), None);
        assert_eq!(updated_from(Some("1.2.3"), "1.2.3"), None);
        assert_eq!(updated_from(Some("1.2.2"), "1.2.3"), Some("1.2.2"));
    }

    #[test]
    fn check_due_after_a_day_or_when_never_checked() {
        let now = Utc::now();
        assert!(check_due(None, now));
        assert!(!check_due(Some(now - chrono::Duration::hours(23)), now));
        assert!(check_due(Some(now - chrono::Duration::hours(24)), now));
    }

    #[test]
    fn only_failed_is_unanswered() {
        assert!(Outcome::UpToDate.answered());
        assert!(Outcome::Available("1.2.3".into()).answered());
        assert!(!Outcome::Failed.answered());
    }

    #[test]
    fn outcome_message_covers_each_result() {
        let (t, b, w) = outcome_message(&Outcome::Available("1.2.3".into()), "1.0.0");
        assert_eq!(
            (t.as_str(), b.as_str(), w),
            (
                "Herald v1.2.3 is available",
                "Update from the tray menu",
                false
            )
        );
        let (t, b, w) = outcome_message(&Outcome::UpToDate, "1.0.0");
        assert_eq!(
            (t.as_str(), b.as_str(), w),
            ("Herald is up to date", "Running v1.0.0", false)
        );
        let (t, _, w) = outcome_message(&Outcome::Failed, "1.0.0");
        assert_eq!((t.as_str(), w), ("Update check failed", true));
    }

    #[test]
    fn should_withdraw_only_a_pending_update_with_no_install_running() {
        assert!(should_withdraw(true, false));
        assert!(!should_withdraw(false, false));
        assert!(!should_withdraw(true, true));
    }

    #[test]
    fn menu_label_reflects_installing() {
        assert_eq!(menu_label("1.2.3", false), "Update to v1.2.3");
        assert_eq!(menu_label("1.2.3", true), "Updating to v1.2.3...");
    }
}
