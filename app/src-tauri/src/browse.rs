//! Commands behind the main window's event browser, and the emitter that tells it to refresh.

use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use herald_core::event::Event;
use herald_core::store::{EventCursor, EventQuery, SubjectGroup, ValueCount};
use tauri::{AppHandle, Emitter, EventTarget, Manager, State};
use tokio::sync::watch;

use crate::EngineHandle;
use crate::commands::engine;
use crate::windows::{self, MainNav};

pub const EVENT_EVENTS_APPENDED: &str = "herald://events-appended";
const MAIN: &str = "main";
const APPEND_DEBOUNCE: Duration = Duration::from_millis(250);

/// Async so window creation runs off the main thread (WebView2 deadlocks otherwise).
#[tauri::command]
pub async fn open_main_window(app: AppHandle, nav: Option<MainNav>) -> Result<(), String> {
    windows::show_main(&app, nav).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn query_subjects(
    engine_h: State<'_, EngineHandle>,
    query: EventQuery,
    offset: u32,
    limit: u32,
) -> Result<Vec<SubjectGroup>, String> {
    let store = engine(&engine_h)?.store();
    store
        .query_subjects(&query, offset, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn query_events(
    engine_h: State<'_, EngineHandle>,
    query: EventQuery,
    before: Option<EventCursor>,
    limit: u32,
) -> Result<Vec<Event>, String> {
    let store = engine(&engine_h)?.store();
    store
        .query_events(&query, before.as_ref(), limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn distinct_values(
    engine_h: State<'_, EngineHandle>,
    connection: Option<String>,
    path: String,
    limit: u32,
) -> Result<Vec<ValueCount>, String> {
    let store = engine(&engine_h)?.store();
    store
        .distinct_values(connection.as_deref(), &path, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_event(
    engine_h: State<'_, EngineHandle>,
    id: String,
) -> Result<Option<Event>, String> {
    let store = engine(&engine_h)?.store();
    store.get_event(&id).await.map_err(|e| e.to_string())
}

/// Tells the main window that stored events changed, carrying the store's latest seq.
/// Owns its task so exit can abort it.
pub struct EventsAppendedEmitter(Mutex<Option<tauri::async_runtime::JoinHandle<()>>>);

impl EventsAppendedEmitter {
    /// The engine is reloaded in place and never replaced, so one watch receiver lasts.
    pub fn spawn(app: &AppHandle) -> Self {
        let bus = app.state::<EngineHandle>().get().map(|e| e.bus());
        let handle = bus.map(|bus| {
            let rx = bus.stored_seq();
            let app = app.clone();
            tauri::async_runtime::spawn(debounce_loop(rx, APPEND_DEBOUNCE, move || {
                emit_latest_seq(app.clone())
            }))
        });
        Self(Mutex::new(handle))
    }

    pub fn abort(&self) {
        if let Some(h) = self.0.lock().unwrap_or_else(PoisonError::into_inner).take() {
            h.abort();
        }
    }
}

async fn emit_latest_seq(app: AppHandle) {
    if app.get_webview_window(MAIN).is_none() {
        return;
    }
    // The engine Arc is dropped before the emit; only the store is awaited.
    let Some(store) = app
        .try_state::<EngineHandle>()
        .and_then(|h| h.get())
        .map(|e| e.store())
    else {
        return;
    };
    match store.latest_seq().await {
        Ok(seq) => {
            if let Err(e) = app.emit_to(
                EventTarget::webview_window(MAIN),
                EVENT_EVENTS_APPENDED,
                seq,
            ) {
                tracing::warn!(error = %e, "emit events-appended failed");
            }
        }
        Err(e) => tracing::warn!(error = %e, "latest seq failed"),
    }
}

/// Calls `emit` once per burst of stored inserts, `delay` after the first one. Ends when the
/// bus is dropped.
async fn debounce_loop<F, Fut>(mut rx: watch::Receiver<u64>, delay: Duration, emit: F)
where
    F: Fn() -> Fut,
    Fut: Future<Output = ()>,
{
    while rx.changed().await.is_ok() {
        tokio::time::sleep(delay).await;
        // Marks everything that arrived during the delay as seen: this one emit covers it.
        rx.borrow_and_update();
        emit().await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    async fn run(updates: Vec<u64>) -> u32 {
        let (tx, rx) = watch::channel(0);
        let count = Arc::new(AtomicU32::new(0));
        let c = count.clone();
        let task = tokio::spawn(debounce_loop(rx, Duration::from_millis(30), move || {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
            }
        }));
        for u in updates {
            tx.send_replace(u);
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(tx);
        task.await.unwrap();
        count.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn burst_of_stored_updates_emits_once() {
        assert_eq!(run(vec![1, 2, 3]).await, 1);
    }

    // The bus updates the watch for ignore-level inserts too (no broadcast), so a lone update must emit.
    #[tokio::test]
    async fn lone_update_emits_and_later_one_emits_again() {
        let (tx, rx) = watch::channel(0);
        let count = Arc::new(AtomicU32::new(0));
        let c = count.clone();
        let task = tokio::spawn(debounce_loop(rx, Duration::from_millis(30), move || {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
            }
        }));
        tx.send_replace(1);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        tx.send_replace(2);
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(tx);
        task.await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn no_update_does_not_emit() {
        assert_eq!(run(vec![]).await, 0);
    }
}
