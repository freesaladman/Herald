use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context;
use herald_core::config::{Config, ConfigError, DB_FILE, Paths};
use herald_core::engine::Engine;
use herald_core::provider::ProviderRegistry;
use herald_core::secrets::{KeyringSecretStore, SecretStore};
use herald_core::store::{SqliteStore, Store};
use herald_provider_ado::AdoProviderFactory;
use herald_provider_json::JsonProviderFactory;
use herald_provider_sentry::SentryProviderFactory;
use herald_provider_statuspage::StatusPageProviderFactory;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_autostart::MacosLauncher;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use ui_state::UiStateCache;

mod alerts;
mod browse;
mod commands;
mod hook_commands;
mod sound;
mod theme;
mod tray;
mod ui_state;
#[cfg(desktop)]
mod update;
mod windows;

const CONFIG_FILE: &str = "config.toml";
const CONFIG_DEBOUNCE: Duration = Duration::from_millis(500);
const LOG_FILES_KEPT: usize = 7;
const DEFAULT_LOG_FILTER: &str = "info,herald_core=debug,herald_provider_ado=debug,herald_provider_sentry=debug,herald_provider_statuspage=debug,herald_provider_json=debug,herald_app_lib=debug";
/// Appended last so `RUST_LOG` can't enable TRACE here: the handshake logs the Authorization header.
const LOG_CLAMP: [&str; 2] = ["tungstenite=debug", "tokio_tungstenite=debug"];

/// Config problems and secret-store status shown by the UI. Managed as `Mutex<UiErrors>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiErrors {
    pub config: Vec<ConfigError>,
    pub secrets_native: bool,
}

/// Holds the running engine so exit can shut it down; clone the `Arc` for use.
pub struct EngineHandle(Mutex<Option<Arc<Engine>>>);

impl EngineHandle {
    pub fn get(&self) -> Option<Arc<Engine>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn take(&self) -> Option<Arc<Engine>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Set by `request_quit` so the exit handler lets the app close.
#[derive(Default)]
pub struct QuitFlag(AtomicBool);

/// Keeps the config file watcher alive; dropping it stops the reload thread.
#[allow(dead_code)]
struct ConfigWatcher(Mutex<Option<RecommendedWatcher>>);

/// Keeps the log writer thread flushing; dropped on exit to flush buffered lines.
struct LogGuard(Mutex<Option<tracing_appender::non_blocking::WorkerGuard>>);

/// Quits the app for real, bypassing the keep-running-without-windows guard.
pub fn request_quit(app: &AppHandle) {
    app.state::<QuitFlag>().0.store(true, Ordering::SeqCst);
    app.exit(0);
}

/// Restarts the app through the normal exit path (ExitRequested then Exit), so
/// `prepare_exit` still runs. Doesn't depend on the tray or alerts tasks being alive.
pub(crate) fn request_restart(app: &AppHandle) {
    app.state::<QuitFlag>().0.store(true, Ordering::SeqCst);
    app.request_restart();
}

fn build_registry() -> Arc<ProviderRegistry> {
    Arc::new(ProviderRegistry::new(vec![
        Arc::new(AdoProviderFactory),
        Arc::new(SentryProviderFactory),
        Arc::new(StatusPageProviderFactory),
        Arc::new(JsonProviderFactory),
    ]))
}

/// Parse + provider validation of `text`; all problems come back together.
fn parse_config(text: &str, registry: &ProviderRegistry) -> Result<Config, Vec<ConfigError>> {
    let config = Config::from_toml_str(text)?;
    let errors = config.validate_providers(registry);
    if errors.is_empty() {
        Ok(config)
    } else {
        Err(errors)
    }
}

/// Load + provider validation; all problems come back together.
fn load_config(path: &Path, registry: &ProviderRegistry) -> Result<Config, Vec<ConfigError>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| vec![ConfigError::new(path.display().to_string(), e.to_string())])?;
    parse_config(&text, registry)
}

/// Falls back to the template config (no connections) so the app still runs.
fn config_or_fallback(
    path: &Path,
    registry: &ProviderRegistry,
) -> anyhow::Result<(Config, Vec<ConfigError>)> {
    match load_config(path, registry) {
        Ok(config) => Ok((config, Vec::new())),
        Err(errors) => {
            let fallback = Config::from_toml_str(Config::default_toml())
                .map_err(|e| anyhow::anyhow!("built-in default config is invalid: {e:?}"))?;
            Ok((fallback, errors))
        }
    }
}

/// Blocks for the first item, then until `quiet` passes with no further items.
/// Returns false when the channel is closed.
fn wait_debounced<T>(rx: &Receiver<T>, quiet: Duration) -> bool {
    if rx.recv().is_err() {
        return false;
    }
    loop {
        match rx.recv_timeout(quiet) {
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return true,
        }
    }
}

fn set_config_errors(app: &AppHandle, errors: Vec<ConfigError>) {
    let state = app.state::<Mutex<UiErrors>>();
    state.lock().unwrap_or_else(PoisonError::into_inner).config = errors;
}

/// Text of the config file as of the last reload. Lets the watcher skip the event
/// echo of a write the app already applied itself.
#[derive(Default)]
pub struct AppliedConfig(Mutex<Option<String>>);

/// A readable file reloads only when its text changed; an unreadable one or `force` always does.
fn should_reload(last: Option<&str>, text: &str, force: bool) -> bool {
    force || last != Some(text)
}

/// Reloads when the file text differs from the last applied text, or always when `force`.
fn reload_config(app: &AppHandle, path: &Path, registry: &ProviderRegistry, force: bool) {
    let applied = app.state::<AppliedConfig>();
    let mut last = applied.0.lock().unwrap_or_else(PoisonError::into_inner);
    let result = match std::fs::read_to_string(path) {
        Ok(text) => {
            if !should_reload(last.as_deref(), &text, force) {
                return;
            }
            let result = parse_config(&text, registry);
            *last = Some(text);
            result
        }
        Err(e) => {
            *last = None;
            Err(vec![ConfigError::new(
                path.display().to_string(),
                e.to_string(),
            )])
        }
    };
    match result {
        Ok(config) => {
            if let Some(engine) = app.state::<EngineHandle>().get() {
                engine.reload(config);
            }
            set_config_errors(app, Vec::new());
            tracing::info!("config reloaded");
        }
        Err(errors) => {
            tracing::warn!(count = errors.len(), ?errors, "config reload rejected");
            set_config_errors(app, errors);
        }
    }
}

/// Reloads after the app wrote the config itself. Skips when the watcher already applied
/// that text, so a write is applied exactly once.
pub fn reload_config_if_changed(app: &AppHandle) {
    let Some(engine) = app.try_state::<EngineHandle>().and_then(|h| h.get()) else {
        return;
    };
    let path = engine.paths().home.join(CONFIG_FILE);
    reload_config(app, &path, &build_registry(), false);
    commands::emit_ui_state(app);
}

/// Re-runs the watcher's load, validate and reload path on demand (tray menu).
pub fn reload_config_now(app: &AppHandle) {
    let Some(engine) = app.try_state::<EngineHandle>().and_then(|h| h.get()) else {
        return;
    };
    let path = engine.paths().home.join(CONFIG_FILE);
    reload_config(app, &path, &build_registry(), true);
    commands::emit_ui_state(app);
}

/// Only content changes count: reads emit Access events, which would retrigger a reload forever.
fn is_config_change(event: &notify::Event) -> bool {
    matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) && event
        .paths
        .iter()
        .any(|p| p.file_name().is_some_and(|n| n == CONFIG_FILE))
}

fn watch_config(
    app: AppHandle,
    home: PathBuf,
    registry: Arc<ProviderRegistry>,
) -> anyhow::Result<RecommendedWatcher> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let mut watcher =
        notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(event) if is_config_change(&event) => {
                let _ = tx.send(());
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "config watcher error"),
        })?;
    // Watch the directory: editors replace the file, which kills a file-level watch.
    watcher.watch(&home, RecursiveMode::NonRecursive)?;
    let path = home.join(CONFIG_FILE);
    std::thread::Builder::new()
        .name("config-watcher".into())
        .spawn(move || {
            while wait_debounced(&rx, CONFIG_DEBOUNCE) {
                reload_config(&app, &path, &registry, false);
            }
        })?;
    Ok(watcher)
}

fn build_log_filter(env: Option<&str>) -> EnvFilter {
    let mut filter = env
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT_LOG_FILTER));
    for directive in LOG_CLAMP {
        if let Ok(d) = directive.parse() {
            filter = filter.add_directive(d);
        }
    }
    filter
}

fn init_tracing(home: &Path) -> anyhow::Result<LogGuard> {
    let log_dir = home.join("logs");
    std::fs::create_dir_all(&log_dir).context("create log dir")?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("herald")
        .filename_suffix("log")
        .max_log_files(LOG_FILES_KEPT)
        .build(&log_dir)
        .context("create log appender")?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = build_log_filter(std::env::var("RUST_LOG").ok().as_deref());
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false);
    let stderr_layer = cfg!(debug_assertions)
        .then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stderr));
    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init()
        .context("install tracing subscriber")?;
    Ok(LogGuard(Mutex::new(Some(guard))))
}

fn bootstrap(app: &AppHandle, paths: &Paths) -> anyhow::Result<()> {
    let registry = build_registry();
    let config_path = paths.home.join(CONFIG_FILE);
    if let Err(e) = Config::ensure_file(&config_path) {
        tracing::warn!(error = %e, "could not write default config");
    }
    let (config, config_errors) = config_or_fallback(&config_path, &registry)?;
    if !config_errors.is_empty() {
        tracing::warn!(?config_errors, "config invalid; running with defaults");
    }

    let store: Arc<dyn Store> =
        Arc::new(SqliteStore::open(&paths.home.join(DB_FILE)).context("open store")?);
    let secrets = Arc::new(KeyringSecretStore::new());
    let secrets_native = secrets.is_native();
    if !secrets_native {
        tracing::warn!("native secret store unavailable");
    }
    app.manage(Mutex::new(UiErrors {
        config: config_errors,
        secrets_native,
    }));

    let secrets: Arc<dyn SecretStore> = secrets;
    // The only startup block_on: the cache is loaded here so later reads never touch the store.
    let (engine, cache) = tauri::async_runtime::block_on(async {
        let cache = UiStateCache::load(store.clone()).await;
        let engine = Engine::start(
            config,
            store.clone(),
            registry.clone(),
            secrets,
            paths.clone(),
        )
        .await
        .context("start engine")?;
        anyhow::Ok((engine, cache))
    })?;
    app.manage(EngineHandle(Mutex::new(Some(Arc::new(engine)))));
    app.manage(cache);

    let watcher = watch_config(app.clone(), paths.home.clone(), registry)?;
    app.manage(ConfigWatcher(Mutex::new(Some(watcher))));
    Ok(())
}

fn shutdown_engine(app: &AppHandle) {
    let Some(engine) = app.try_state::<EngineHandle>().and_then(|h| h.take()) else {
        return;
    };
    let cache = app.try_state::<UiStateCache>();
    // In-flight commands hold clones; give them a moment to finish.
    for _ in 0..40 {
        if Arc::strong_count(&engine) == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Queued ui_state writes land before the store goes away, whoever still holds the engine.
    if let Some(cache) = cache {
        tauri::async_runtime::block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(2), cache.flush()).await;
        });
    }
    match Arc::try_unwrap(engine) {
        Ok(engine) => tauri::async_runtime::block_on(engine.shutdown()),
        Err(_) => tracing::warn!("engine still referenced at exit; dropping without drain"),
    }
}

/// Stops the background tasks, drains the engine and flushes the log. Safe to call more
/// than once: every step takes its handle, so later calls find nothing to do.
///
/// Blocks (`shutdown_engine` uses `block_on`), so it must not be called inside a tokio async
/// context (block_on panics there); a plain thread, spawn_blocking or the RunEvent::Exit
/// callback are fine.
pub(crate) fn prepare_exit(app: &AppHandle) {
    tray::abort(app);
    if let Some(a) = app.try_state::<alerts::Alerts>() {
        a.abort();
    }
    #[cfg(desktop)]
    if let Some(u) = app.try_state::<update::UpdateChecker>() {
        u.abort();
    }
    if let Some(w) = app.try_state::<commands::StatusWatcher>() {
        w.abort();
    }
    if let Some(r) = app.try_state::<commands::UnviewedRefresher>() {
        r.abort();
    }
    if let Some(r) = app.try_state::<browse::EventsAppendedEmitter>() {
        r.abort();
    }
    shutdown_engine(app);
    if let Some(guard) = app.try_state::<LogGuard>() {
        guard
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let paths = Paths::from_env();
    #[allow(clippy::expect_used)]
    paths.ensure().expect("create herald directories");
    #[allow(clippy::expect_used)]
    let log_guard = init_tracing(&paths.home).expect("initialise logging");

    let app = tauri::Builder::default();
    #[cfg(desktop)]
    let app = app.plugin(tauri_plugin_updater::Builder::new().build());
    #[allow(clippy::expect_used)]
    let app = app
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            windows::show_pane(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(QuitFlag::default())
        .manage(AppliedConfig::default())
        .manage(log_guard)
        .manage(commands::ToastHover(tokio::sync::watch::channel(false).0))
        .invoke_handler(tauri::generate_handler![
            commands::list_unviewed,
            commands::unviewed_count,
            commands::mark_viewed,
            commands::mark_all_viewed,
            commands::activate_record,
            commands::get_ui_state,
            commands::set_pinned,
            commands::list_connections,
            commands::set_secret,
            commands::clear_secret,
            commands::test_connection,
            commands::toast_clicked,
            commands::toast_hover,
            commands::toast_resize,
            commands::hide_pane,
            commands::list_providers,
            commands::list_event_types,
            commands::get_event_types,
            commands::set_connection_events,
            commands::get_connection_draft,
            commands::test_draft_connection,
            commands::list_draft_scopes,
            commands::save_connection,
            commands::remove_connection,
            commands::get_update_state,
            commands::check_for_updates,
            commands::install_update,
            browse::open_main_window,
            browse::query_subjects,
            browse::query_events,
            browse::distinct_values,
            browse::get_event,
            hook_commands::list_hooks,
            hook_commands::get_hook_toml,
            hook_commands::save_hook,
            hook_commands::save_hook_toml,
            hook_commands::remove_hook,
            hook_commands::set_hook_enabled,
            hook_commands::list_hook_runs,
            hook_commands::explain_hooks,
            hook_commands::preview_run_now,
            hook_commands::run_hook_now,
            hook_commands::list_hook_last_runs,
            hook_commands::preview_hook_matches,
            hook_commands::last_hook_match,
            hook_commands::open_config_file,
        ])
        .setup(move |app| {
            // A tray app: no Dock icon or app menu on macOS.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            bootstrap(app.handle(), &paths)?;
            app.manage(commands::StatusWatcher::spawn(app.handle()));
            windows::register(app.handle());
            tray::setup(app.handle())?;
            // After the tray listens, so the initial count reaches it.
            app.manage(commands::UnviewedRefresher::spawn(app.handle()));
            app.manage(browse::EventsAppendedEmitter::spawn(app.handle()));
            app.manage(sound::SoundPlayer::new());
            app.manage(alerts::Alerts::spawn(app.handle()));
            #[cfg(desktop)]
            app.manage(update::UpdateChecker::spawn(app.handle()));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app, event| match event {
        RunEvent::ExitRequested { api, .. } => {
            if !app.state::<QuitFlag>().0.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => prepare_exit(app),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, DataChange, ModifyKind, RemoveKind};
    use std::sync::mpsc;

    fn event(kind: EventKind, file: &str) -> notify::Event {
        notify::Event::new(kind).add_path(PathBuf::from("/home").join(file))
    }

    #[test]
    fn is_config_change_ignores_access_and_other_files() {
        let modify = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        assert!(is_config_change(&event(modify, CONFIG_FILE)));
        assert!(is_config_change(&event(
            EventKind::Create(CreateKind::File),
            CONFIG_FILE
        )));
        assert!(is_config_change(&event(
            EventKind::Remove(RemoveKind::File),
            CONFIG_FILE
        )));
        assert!(!is_config_change(&event(
            EventKind::Access(AccessKind::Any),
            CONFIG_FILE
        )));
        assert!(!is_config_change(&event(modify, "herald.db")));
    }

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn captured(env: Option<&str>) -> String {
        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::registry()
            .with(build_log_filter(env))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(move || writer.clone())
                    .with_ansi(false),
            );
        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "tungstenite::handshake", "ws-trace");
            tracing::debug!(target: "tungstenite::handshake", "ws-debug");
            tracing::trace!(target: "tokio_tungstenite", "tt-trace");
        });
        let bytes = buf.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn build_log_filter_clamps_tungstenite_to_debug() {
        for env in [None, Some("trace"), Some("tungstenite=trace")] {
            let out = captured(env);
            assert!(!out.contains("ws-trace"), "{env:?}: {out}");
            assert!(!out.contains("tt-trace"), "{env:?}: {out}");
        }
        assert!(captured(Some("trace")).contains("ws-debug"));
    }

    #[test]
    fn config_or_fallback_valid_file_has_no_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        Config::ensure_file(&path).unwrap();
        let (config, errors) = config_or_fallback(&path, &build_registry()).unwrap();
        assert!(errors.is_empty());
        assert!(config.connections.is_empty());
    }

    #[test]
    fn config_or_fallback_invalid_file_returns_defaults_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::fs::write(
            &path,
            "[[connections]]\nid = \"Bad Id\"\nprovider = \"ado\"\n",
        )
        .unwrap();
        let (config, errors) = config_or_fallback(&path, &build_registry()).unwrap();
        assert!(!errors.is_empty());
        assert!(config.connections.is_empty());
    }

    #[test]
    fn load_config_unknown_provider_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::fs::write(
            &path,
            "[[connections]]\nid = \"x\"\nprovider = \"nope\"\nauth = { method = \"pat\" }\n",
        )
        .unwrap();
        let errors = load_config(&path, &build_registry()).unwrap_err();
        assert!(!errors.is_empty());
    }

    #[test]
    fn should_reload_table() {
        // (last applied, current text, force, expected)
        let cases = [
            (None, "a", false, true),
            (Some("a"), "a", false, false),
            (Some("a"), "b", false, true),
            (Some("a"), "a", true, true),
            (Some("a"), "", false, true),
            (None, "", false, true),
        ];
        for (last, text, force, want) in cases {
            assert_eq!(
                should_reload(last, text, force),
                want,
                "{last:?} {text:?} {force}"
            );
        }
    }

    #[test]
    fn parse_config_matches_load_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        let text = "[[connections]]
id = \"x\"
provider = \"nope\"
auth = { method = \"pat\" }
";
        std::fs::write(&path, text).unwrap();
        let reg = build_registry();
        assert_eq!(
            parse_config(text, &reg).unwrap_err(),
            load_config(&path, &reg).unwrap_err()
        );
        assert!(load_config(&dir.path().join("missing.toml"), &reg).is_err());
    }

    #[test]
    fn wait_debounced_collapses_a_burst_into_one_wakeup() {
        let (tx, rx) = mpsc::channel();
        for _ in 0..5 {
            tx.send(()).unwrap();
        }
        assert!(wait_debounced(&rx, Duration::from_millis(30)));
        assert!(rx.try_recv().is_err());
        drop(tx);
        assert!(!wait_debounced(&rx, Duration::from_millis(30)));
    }
}
