//! Commands behind the main window's event browser, and the emitter that tells it to refresh.

use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use herald_core::event::Event;
use herald_core::store::{EventQuery, SubjectGroup, ValueCount};
use tauri::{AppHandle, Emitter, EventTarget, Manager, State};
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};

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
    before_seq: Option<u64>,
    limit: u32,
) -> Result<Vec<Event>, String> {
    let store = engine(&engine_h)?.store();
    store
        .query_events(&query, before_seq, limit)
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
    /// The engine is reloaded in place and never replaced, so one bus subscription lasts.
    pub fn spawn(app: &AppHandle) -> Self {
        let bus = app.state::<EngineHandle>().get().map(|e| e.bus());
        let handle = bus.map(|bus| {
            let rx = bus.subscribe();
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

/// Whether a bus receive should schedule an emit: persisted events do, transient ones (no
/// seq) don't, and a lag means events were missed so the window must refresh anyway.
fn triggers(r: &Result<std::sync::Arc<Event>, RecvError>) -> bool {
    match r {
        Ok(e) => e.seq.is_some(),
        Err(_) => true,
    }
}

/// Calls `emit` once per burst of persisted events, `delay` after the first one. Ends when the
/// bus closes.
async fn debounce_loop<F, Fut>(
    mut rx: broadcast::Receiver<std::sync::Arc<Event>>,
    delay: Duration,
    emit: F,
) where
    F: Fn() -> Fut,
    Fut: Future<Output = ()>,
{
    loop {
        let first = rx.recv().await;
        if matches!(first, Err(RecvError::Closed)) {
            return;
        }
        if !triggers(&first) {
            continue;
        }
        tokio::time::sleep(delay).await;
        // Everything that arrived during the delay is covered by this one emit.
        loop {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => {
                    emit().await;
                    return;
                }
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            }
        }
        emit().await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use chrono::Utc;
    use herald_core::event::{ConnectionRef, Event, event_types as t};

    use super::*;

    fn event(seq: Option<u64>) -> Arc<Event> {
        let now = Utc::now();
        let mut e = Event::new(
            ConnectionRef {
                id: "c".into(),
                provider: "fake".into(),
            },
            t::PR_COMPLETED,
            now,
            now,
            "t",
            "c:pr:1:1",
        );
        e.seq = seq;
        Arc::new(e)
    }

    async fn run(sends: Vec<Option<u64>>, capacity: usize) -> u32 {
        let (tx, rx) = broadcast::channel(capacity);
        let count = Arc::new(AtomicU32::new(0));
        let c = count.clone();
        let task = tokio::spawn(debounce_loop(rx, Duration::from_millis(30), move || {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
            }
        }));
        for s in sends {
            tx.send(event(s)).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(tx);
        task.await.unwrap();
        count.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn burst_of_persisted_events_emits_once() {
        assert_eq!(run(vec![Some(1), Some(2), Some(3)], 16).await, 1);
    }

    #[tokio::test]
    async fn transient_events_do_not_emit() {
        assert_eq!(run(vec![None, None], 16).await, 0);
    }

    #[tokio::test]
    async fn lag_still_emits() {
        assert_eq!(run(vec![None, None, None, None, None], 2).await, 1);
    }
}
