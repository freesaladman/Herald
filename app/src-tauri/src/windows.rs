//! Toast, pane and main windows: anchoring, pane sizing, blur-hide and geometry persistence.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, EventTarget, LogicalSize, Manager, Monitor, PhysicalPosition, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use crate::ui_state::{MAIN_WINDOW_GEOMETRY_KEY, PANE_SIZE_KEY, UiStateCache};

const PANE: &str = "pane";
const TOAST: &str = "toast";
const MAIN: &str = "main";
const MAIN_NAVIGATE_EVENT: &str = "herald://main-navigate";
const DEFAULT_MAIN: (f64, f64) = (1200.0, 760.0);
const MIN_MAIN: (f64, f64) = (900.0, 560.0);
// A saved window must overlap a monitor by at least this much (logical) to count as visible.
const MIN_VISIBLE: (f64, f64) = (100.0, 50.0);
// Rough title bar plus frame height (logical): the saved size is inner, the position outer.
const CHROME_H: f64 = 40.0;
const TOAST_WIDTH: f64 = 320.0;
const MARGIN: f64 = 12.0;
const MIN_PANE: (f64, f64) = (360.0, 480.0);
const PANE_WIDTH_FRACTION: f64 = 0.182;
const PANE_HEIGHT_FRACTION: f64 = 0.417;
const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(300);
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Corner {
    TopRight,
    BottomRight,
}

fn anchor_corner() -> Corner {
    if cfg!(windows) {
        Corner::BottomRight
    } else {
        Corner::TopRight
    }
}

/// Top-left physical position of a `size` window tucked into `corner` of `work`.
fn anchor_position(work: Rect, size: (f64, f64), margin: f64, corner: Corner) -> (f64, f64) {
    let x = work.x + work.w - size.0 - margin;
    let y = match corner {
        Corner::TopRight => work.y + margin,
        Corner::BottomRight => work.y + work.h - size.1 - margin,
    };
    (x, y)
}

/// Parses logical "WxH"; rejects non-positive or non-finite values.
fn parse_size(s: &str) -> Option<(f64, f64)> {
    let (w, h) = s.split_once('x')?;
    let (w, h) = (w.trim().parse::<f64>().ok()?, h.trim().parse::<f64>().ok()?);
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MainSection {
    Events,
    Hooks,
    Settings,
}

impl MainSection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Events => "events",
            Self::Hooks => "hooks",
            Self::Settings => "settings",
        }
    }
}

/// Where the main window should land: a section, optionally one connection (settings opens its edit view), optionally the
/// add-connection wizard (settings only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MainNav {
    pub section: MainSection,
    #[serde(default)]
    pub connection: Option<String>,
    #[serde(default)]
    pub wizard: bool,
}

/// Window url for a fresh main window; the nav rides in the hash query so the page needs no event.
fn main_url(nav: Option<&MainNav>) -> String {
    let base = "index.html#/main";
    let Some(nav) = nav else {
        return base.to_owned();
    };
    let enc = |v: &str| utf8_percent_encode(v, NON_ALPHANUMERIC).to_string();
    let mut url = format!("{base}?section={}", nav.section.as_str());
    if let Some(c) = &nav.connection {
        url.push_str("&connection=");
        url.push_str(&enc(c));
    }
    if nav.wizard {
        url.push_str("&wizard=1");
    }
    url
}

/// Saved main window: outer position in physical pixels (so it reopens on the monitor it was
/// on, whatever that monitor's scale), inner size in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MainGeometry {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A monitor's work area in physical pixels, and its scale factor.
#[derive(Debug, Clone, Copy)]
struct Work {
    rect: Rect,
    scale: f64,
}

/// Parses "x,y,WxH"; anything else (including an older four-number value) is ignored.
fn parse_geometry(s: &str) -> Option<MainGeometry> {
    let (x, rest) = s.split_once(',')?;
    let (y, size) = rest.split_once(',')?;
    let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
    let (w, h) = parse_size(size)?;
    (x.is_finite() && y.is_finite()).then_some(MainGeometry { x, y, w, h })
}

fn format_geometry(g: MainGeometry) -> String {
    format!(
        "{},{},{}",
        g.x.round(),
        g.y.round(),
        format_size((g.w, g.h))
    )
}

fn overlap(a: Rect, b: Rect) -> (f64, f64) {
    (
        (a.x + a.w).min(b.x + b.w) - a.x.max(b.x),
        (a.y + a.h).min(b.y + b.h) - a.y.max(b.y),
    )
}

/// Fits a saved window into the work area it overlaps most, judged at that monitor's scale.
/// None when it is not visibly on any monitor, so the caller falls back to the default.
fn clamp_geometry(saved: MainGeometry, works: &[Work]) -> Option<MainGeometry> {
    let outer_on = |wk: &Work| Rect {
        x: saved.x,
        y: saved.y,
        w: saved.w * wk.scale,
        h: (saved.h + CHROME_H) * wk.scale,
    };
    let area = |wk: &Work| {
        let (ow, oh) = overlap(outer_on(wk), wk.rect);
        ow.max(0.0) * oh.max(0.0)
    };
    let work = works
        .iter()
        .filter(|wk| {
            let (ow, oh) = overlap(outer_on(wk), wk.rect);
            ow >= MIN_VISIBLE.0 * wk.scale && oh >= MIN_VISIBLE.1 * wk.scale
        })
        .max_by(|a, b| area(a).total_cmp(&area(b)))?;
    let (s, r) = (work.scale, work.rect);
    let w = (saved.w.max(MIN_MAIN.0) * s).min(r.w);
    let h = ((saved.h.max(MIN_MAIN.1) + CHROME_H) * s).min(r.h);
    Some(MainGeometry {
        x: saved.x.clamp(r.x, r.x + r.w - w),
        y: saved.y.clamp(r.y, r.y + r.h - h),
        w: w / s,
        h: h / s - CHROME_H,
    })
}

fn format_size((w, h): (f64, f64)) -> String {
    format!("{}x{}", w.round(), h.round())
}

/// Logical pane size: the saved one, else a fraction of the monitor; always within the work area.
fn pane_size(
    saved: Option<(f64, f64)>,
    monitor_physical: (f64, f64),
    scale: f64,
    work_logical: (f64, f64),
) -> (f64, f64) {
    let (w, h) = saved.unwrap_or((
        PANE_WIDTH_FRACTION * monitor_physical.0 / scale,
        PANE_HEIGHT_FRACTION * monitor_physical.1 / scale,
    ));
    let (w, h) = (w.max(MIN_PANE.0), h.max(MIN_PANE.1));
    (
        w.min(work_logical.0 - 2.0 * MARGIN),
        h.min(work_logical.1 - 2.0 * MARGIN),
    )
}

/// Non-finite counts as 0 (hide); otherwise within the work area minus both margins.
fn clamp_toast_height(height: f64, work_logical_height: f64) -> f64 {
    if !height.is_finite() {
        return 0.0;
    }
    height.clamp(0.0, (work_logical_height - 2.0 * MARGIN).max(0.0))
}

/// A toggle right after a blur-hide is the same click that caused the blur.
fn toggle_should_show(last_blur_hide: Option<Instant>, now: Instant) -> bool {
    last_blur_hide.is_none_or(|t| now.saturating_duration_since(t) >= TOGGLE_DEBOUNCE)
}

#[derive(Default)]
struct PaneState {
    last_blur_hide: Mutex<Option<Instant>>,
    last_applied: Mutex<Option<(f64, f64)>>,
    resize_gen: AtomicU64,
    main_gen: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn work_rect(m: &Monitor) -> Rect {
    let wa = m.work_area();
    Rect {
        x: f64::from(wa.position.x),
        y: f64::from(wa.position.y),
        w: f64::from(wa.size.width),
        h: f64::from(wa.size.height),
    }
}

fn primary_monitor(app: &AppHandle) -> Option<Monitor> {
    match app.primary_monitor() {
        Ok(Some(m)) => Some(m),
        Ok(None) => {
            tracing::warn!("no primary monitor");
            None
        }
        Err(e) => {
            tracing::warn!(error = %e, "primary monitor lookup failed");
            None
        }
    }
}

/// Sizes (logical) and anchors the window on the monitor's work area.
fn place(win: &WebviewWindow, monitor: &Monitor, size: (f64, f64)) {
    let scale = monitor.scale_factor();
    let phys = (size.0 * scale, size.1 * scale);
    let (x, y) = anchor_position(work_rect(monitor), phys, MARGIN * scale, anchor_corner());
    let sized = win.set_size(LogicalSize::new(size.0, size.1));
    let moved = win.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
    if let Err(e) = sized.and(moved) {
        tracing::warn!(error = %e, "positioning window failed");
    }
}

fn saved_pane_size(app: &AppHandle) -> Option<(f64, f64)> {
    parse_size(&app.try_state::<UiStateCache>()?.get(PANE_SIZE_KEY)?)
}

pub fn show_pane(app: &AppHandle) {
    let Some(pane) = app.get_webview_window(PANE) else {
        return;
    };
    if let Some(monitor) = primary_monitor(app) {
        let scale = monitor.scale_factor();
        let work = work_rect(&monitor);
        let size = pane_size(
            saved_pane_size(app),
            (
                f64::from(monitor.size().width),
                f64::from(monitor.size().height),
            ),
            scale,
            (work.w / scale, work.h / scale),
        );
        *lock(&app.state::<PaneState>().last_applied) = Some(size);
        place(&pane, &monitor, size);
    }
    let _ = pane.show();
    let _ = pane.set_focus();
}

pub fn pane_visible(app: &AppHandle) -> bool {
    app.get_webview_window(PANE)
        .is_some_and(|p| p.is_visible().unwrap_or(false))
}

pub fn hide_pane(app: &AppHandle) {
    if let Some(pane) = app.get_webview_window(PANE) {
        let _ = pane.hide();
    }
}

pub fn toggle_pane(app: &AppHandle) {
    let Some(pane) = app.get_webview_window(PANE) else {
        return;
    };
    if pane.is_visible().unwrap_or(false) {
        hide_pane(app);
        return;
    }
    let last = *lock(&app.state::<PaneState>().last_blur_hide);
    if toggle_should_show(last, Instant::now()) {
        show_pane(app);
    }
}

fn work_areas(app: &AppHandle) -> Vec<Work> {
    match app.available_monitors() {
        Ok(ms) => ms
            .iter()
            .map(|m| Work {
                rect: work_rect(m),
                scale: m.scale_factor(),
            })
            .collect(),
        Err(e) => {
            tracing::warn!(error = %e, "monitor lookup failed");
            Vec::new()
        }
    }
}

fn saved_main_geometry(app: &AppHandle) -> Option<MainGeometry> {
    let saved = parse_geometry(
        &app.try_state::<UiStateCache>()?
            .get(MAIN_WINDOW_GEOMETRY_KEY)?,
    )?;
    clamp_geometry(saved, &work_areas(app))
}

/// Opens the main window, or shows and focuses it and sends it `nav`. Creating a window must
/// not run on a synchronous command or the menu-event thread (WebView2 deadlocks).
pub fn show_main(app: &AppHandle, nav: Option<MainNav>) -> tauri::Result<()> {
    if let Some(win) = app.get_webview_window(MAIN) {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        if let Some(nav) = nav {
            app.emit_to(EventTarget::webview_window(MAIN), MAIN_NAVIGATE_EVENT, nav)?;
        }
        return Ok(());
    }
    let mut builder =
        WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App(main_url(nav.as_ref()).into()))
            .title("Herald")
            .decorations(true)
            .skip_taskbar(false)
            .always_on_top(false)
            .resizable(true)
            .min_inner_size(MIN_MAIN.0, MIN_MAIN.1)
            .visible(false);
    let saved = saved_main_geometry(app);
    builder = match saved {
        Some(g) => builder.inner_size(g.w, g.h),
        None => builder.inner_size(DEFAULT_MAIN.0, DEFAULT_MAIN.1).center(),
    };
    let win = builder.build()?;
    if let Some(g) = saved {
        // Position first so the logical size is applied at the target monitor's scale.
        let placed = win.set_position(PhysicalPosition::new(
            g.x.round() as i32,
            g.y.round() as i32,
        ));
        let sized = win.set_size(LogicalSize::new(g.w, g.h));
        if let Err(e) = placed.and(sized) {
            tracing::warn!(error = %e, "restoring main window geometry failed");
        }
    }
    let _ = win.show();
    let handle = app.clone();
    win.on_window_event(move |event| on_main_event(&handle, event));
    let _ = win.set_focus();
    Ok(())
}

fn on_main_event(app: &AppHandle, event: &WindowEvent) {
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            schedule_persist(app, |s| &s.main_gen, persist_main_geometry);
        }
        WindowEvent::CloseRequested { .. } => persist_main_geometry(app),
        _ => {}
    }
}

fn persist_main_geometry(app: &AppHandle) {
    let Some(win) = app.get_webview_window(MAIN) else {
        return;
    };
    if win.is_minimized().unwrap_or(false) || win.is_maximized().unwrap_or(false) {
        return;
    }
    let (Ok(pos), Ok(size), Ok(scale)) =
        (win.outer_position(), win.inner_size(), win.scale_factor())
    else {
        return;
    };
    let size = size.to_logical::<f64>(scale);
    let Some(cache) = app.try_state::<UiStateCache>() else {
        return;
    };
    cache.set(
        MAIN_WINDOW_GEOMETRY_KEY,
        &format_geometry(MainGeometry {
            x: f64::from(pos.x),
            y: f64::from(pos.y),
            w: size.width,
            h: size.height,
        }),
    );
}

/// Height > 0 shows the toast stack without taking focus; 0 hides it.
pub fn position_toast(app: &AppHandle, height_logical: f64) {
    let Some(toast) = app.get_webview_window(TOAST) else {
        return;
    };
    let Some(monitor) = primary_monitor(app) else {
        if clamp_toast_height(height_logical, f64::MAX) <= 0.0 {
            let _ = toast.hide();
        }
        return;
    };
    let work_h = work_rect(&monitor).h / monitor.scale_factor();
    let height = clamp_toast_height(height_logical, work_h);
    if height <= 0.0 {
        let _ = toast.hide();
        return;
    }
    place(&toast, &monitor, (TOAST_WIDTH, height));
    let _ = toast.show();
}

fn on_pane_event(app: &AppHandle, event: &WindowEvent) {
    match event {
        WindowEvent::Focused(false) => blur_hide(app),
        WindowEvent::Resized(_) => schedule_persist(app, |s| &s.resize_gen, persist_pane_size),
        _ => {}
    }
}

fn blur_hide(app: &AppHandle) {
    if app.try_state::<UiStateCache>().is_some_and(|c| c.pinned()) {
        return;
    }
    *lock(&app.state::<PaneState>().last_blur_hide) = Some(Instant::now());
    hide_pane(app);
}

/// Runs `persist` once the counter picked by `gen_of` has been quiet for RESIZE_DEBOUNCE.
fn schedule_persist(
    app: &AppHandle,
    gen_of: fn(&PaneState) -> &AtomicU64,
    persist: fn(&AppHandle),
) {
    let gen_now = gen_of(&app.state::<PaneState>()).fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(RESIZE_DEBOUNCE).await;
        if gen_of(&app.state::<PaneState>()).load(Ordering::SeqCst) == gen_now {
            persist(&app);
        }
    });
}

fn persist_pane_size(app: &AppHandle) {
    let Some(pane) = app.get_webview_window(PANE) else {
        return;
    };
    if !pane.is_visible().unwrap_or(false) {
        return;
    }
    let (Ok(size), Ok(scale)) = (pane.inner_size(), pane.scale_factor()) else {
        return;
    };
    let logical = (
        f64::from(size.width) / scale,
        f64::from(size.height) / scale,
    );
    let applied = *lock(&app.state::<PaneState>().last_applied);
    // The resize show_pane applied itself is not a user choice.
    if applied.is_some_and(|a| (a.0 - logical.0).abs() < 1.5 && (a.1 - logical.1).abs() < 1.5) {
        return;
    }
    if let Some(cache) = app.try_state::<UiStateCache>() {
        cache.set(PANE_SIZE_KEY, &format_size(logical));
    }
}

/// Manages the pane state and hooks the pane's window events.
pub fn register(app: &AppHandle) {
    app.manage(PaneState::default());
    match app.get_webview_window(PANE) {
        Some(pane) => {
            let handle = app.clone();
            pane.on_window_event(move |event| on_pane_event(&handle, event));
        }
        None => tracing::warn!("pane window missing; events not registered"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1040.0,
    };

    #[test]
    fn parse_size_accepts_wxh_and_rejects_junk() {
        assert_eq!(parse_size("400x600"), Some((400.0, 600.0)));
        assert_eq!(parse_size("400.5x600"), Some((400.5, 600.0)));
        for bad in ["", "400", "0x600", "-1x5", "axb", "400x", "NaNx5"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
        assert_eq!(
            parse_size(&format_size((400.4, 599.6))),
            Some((400.0, 600.0))
        );
    }

    #[test]
    fn pane_size_default_uses_fractions_with_minimum() {
        // 1920x1080 @1x: 349 -> min 360 wide, 450 -> min 480 tall.
        assert_eq!(
            pane_size(None, (1920.0, 1080.0), 1.0, (1920.0, 1040.0)),
            MIN_PANE
        );
        let (w, h) = pane_size(None, (3840.0, 2160.0), 1.5, (2560.0, 1400.0));
        assert!((w - 465.92).abs() < 0.01 && (h - 600.48).abs() < 0.01);
    }

    #[test]
    fn pane_size_saved_wins_but_is_clamped_to_work_area() {
        assert_eq!(
            pane_size(
                Some((500.0, 700.0)),
                (1920.0, 1080.0),
                1.0,
                (1920.0, 1040.0)
            ),
            (500.0, 700.0)
        );
        assert_eq!(
            pane_size(
                Some((5000.0, 5000.0)),
                (1920.0, 1080.0),
                1.0,
                (800.0, 600.0)
            ),
            (776.0, 576.0)
        );
        // A tiny work area beats the default minimum.
        assert_eq!(
            pane_size(None, (800.0, 600.0), 1.0, (300.0, 300.0)),
            (276.0, 276.0)
        );
    }

    #[test]
    fn pane_size_saved_gets_the_minimum_too() {
        assert_eq!(
            pane_size(
                Some((100.0, 100.0)),
                (1920.0, 1080.0),
                1.0,
                (1920.0, 1040.0)
            ),
            MIN_PANE
        );
    }

    #[test]
    fn main_url_encodes_the_nav_into_the_hash_query() {
        assert_eq!(main_url(None), "index.html#/main");
        let nav = |c: Option<&str>, wizard| MainNav {
            section: MainSection::Settings,
            connection: c.map(str::to_owned),
            wizard,
        };
        assert_eq!(
            main_url(Some(&nav(None, false))),
            "index.html#/main?section=settings"
        );
        assert_eq!(
            main_url(Some(&nav(Some("a b&c=d#e/é"), true))),
            "index.html#/main?section=settings&connection=a%20b%26c%3Dd%23e%2F%C3%A9&wizard=1"
        );
    }

    #[test]
    fn main_nav_serde_is_camel_case_with_lowercase_sections() {
        let nav: MainNav = serde_json::from_str(r#"{"section":"hooks"}"#).unwrap();
        assert_eq!(nav.section, MainSection::Hooks);
        assert!(!nav.wizard && nav.connection.is_none());
        let json = serde_json::to_value(MainNav {
            section: MainSection::Events,
            connection: Some("x".into()),
            wizard: false,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"section":"events","connection":"x","wizard":false})
        );
        assert!(serde_json::from_str::<MainNav>(r#"{"section":"nope"}"#).is_err());
    }

    #[test]
    fn parse_geometry_round_trips_and_rejects_junk() {
        let g = MainGeometry {
            x: -2200.0,
            y: 30.0,
            w: 1000.0,
            h: 700.0,
        };
        assert_eq!(parse_geometry(&format_geometry(g)), Some(g));
        for bad in [
            "",
            "1,2",
            "1,2,3",
            "1,2,3,4",
            "1,2,0x4",
            "1,2,3x-4",
            "a,2,3x4",
            "NaN,2,3x4",
        ] {
            assert_eq!(parse_geometry(bad), None, "{bad}");
        }
    }

    #[test]
    fn clamp_geometry_is_per_monitor_scale() {
        // Physical work areas: a 1x primary and a 1.5x monitor to its right.
        let works = [
            Work {
                rect: WORK,
                scale: 1.0,
            },
            Work {
                rect: Rect {
                    x: 1920.0,
                    y: 0.0,
                    w: 2560.0,
                    h: 1400.0,
                },
                scale: 1.5,
            },
        ];
        let at = |x, y| MainGeometry {
            x,
            y,
            w: 1200.0,
            h: 760.0,
        };
        // Fits on the second monitor: kept there, not pulled to the first.
        assert_eq!(
            clamp_geometry(at(2000.0, 100.0), &works),
            Some(at(2000.0, 100.0))
        );
        // Hanging off its right and bottom edges (outer 1800x1200 physical): pulled back in.
        assert_eq!(
            clamp_geometry(at(4000.0, 900.0), &works),
            Some(at(2680.0, 200.0))
        );
        // Oversized and too small are both brought into range (outer height includes chrome).
        let big = MainGeometry {
            x: 0.0,
            y: 0.0,
            w: 5000.0,
            h: 100.0,
        };
        assert_eq!(
            clamp_geometry(big, &works[..1]),
            Some(MainGeometry {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: MIN_MAIN.1
            })
        );
        // Tall window on a short monitor: the title bar stays on screen.
        let tall = MainGeometry {
            h: 5000.0,
            ..at(0.0, 0.0)
        };
        assert_eq!(
            clamp_geometry(tall, &works).map(|g| g.h),
            Some(WORK.h - CHROME_H)
        );
        // On a monitor that is gone, or no monitors at all.
        assert_eq!(clamp_geometry(at(9000.0, 100.0), &works), None);
        assert_eq!(clamp_geometry(at(100.0, 100.0), &[]), None);
    }

    #[test]
    fn clamp_toast_height_hides_bad_values_and_fits_work_area() {
        assert_eq!(clamp_toast_height(f64::NAN, 1000.0), 0.0);
        assert_eq!(clamp_toast_height(f64::INFINITY, 1000.0), 0.0);
        assert_eq!(clamp_toast_height(-5.0, 1000.0), 0.0);
        assert_eq!(clamp_toast_height(200.0, 1000.0), 200.0);
        assert_eq!(clamp_toast_height(5000.0, 1000.0), 976.0);
        assert_eq!(clamp_toast_height(50.0, 10.0), 0.0);
    }

    #[test]
    fn anchor_position_bottom_right_and_top_right() {
        let size = (640.0, 200.0);
        assert_eq!(
            anchor_position(WORK, size, 24.0, Corner::BottomRight),
            (1920.0 - 640.0 - 24.0, 1040.0 - 200.0 - 24.0)
        );
        assert_eq!(
            anchor_position(WORK, size, 24.0, Corner::TopRight),
            (1920.0 - 640.0 - 24.0, 24.0)
        );
    }

    #[test]
    fn anchor_position_respects_work_area_offset() {
        let work = Rect {
            x: -1920.0,
            y: 40.0,
            w: 1920.0,
            h: 1000.0,
        };
        assert_eq!(
            anchor_position(work, (100.0, 100.0), 10.0, Corner::TopRight),
            (-110.0, 50.0)
        );
    }

    #[test]
    fn toggle_is_ignored_only_shortly_after_a_blur_hide() {
        let t0 = Instant::now();
        assert!(toggle_should_show(None, t0));
        assert!(!toggle_should_show(
            Some(t0),
            t0 + Duration::from_millis(299)
        ));
        assert!(toggle_should_show(
            Some(t0),
            t0 + Duration::from_millis(300)
        ));
    }
}
