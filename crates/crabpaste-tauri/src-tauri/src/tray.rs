//! Tray icon: keeps sharing alive without a window and offers the few things
//! one needs when the window is closed.

use crate::{show_main_window, AppState};
use crabpaste_core::types::{AppSnapshot, PreferenceUpdate};
use crabpaste_core::AppRuntime;
use std::future::Future;
use std::sync::Mutex;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

const TRAY_ID: &str = "main";
const APP_NAME: &str = "Crabpaste";

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayLabels {
    open: String,
    return_control: String,
    pause: String,
    quit: String,
    /// Tooltip while another machine is being controlled, with `{name}`.
    controlling: String,
    paused: String,
}

struct TrayItems {
    open: MenuItem<Wry>,
    return_control: MenuItem<Wry>,
    pause: CheckMenuItem<Wry>,
    quit: MenuItem<Wry>,
    labels: Mutex<TrayLabels>,
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let labels = TrayLabels {
        open: "Open Crabpaste".to_string(),
        return_control: "Bring control back here".to_string(),
        pause: "Pause sharing".to_string(),
        quit: "Quit".to_string(),
        controlling: "Controlling {name}".to_string(),
        paused: "Paused".to_string(),
    };
    let open = MenuItem::with_id(app, "open", &labels.open, true, None::<&str>)?;
    let return_control =
        MenuItem::with_id(app, "return", &labels.return_control, false, None::<&str>)?;
    let pause = CheckMenuItem::with_id(app, "pause", &labels.pause, true, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", &labels.quit, true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &return_control,
            &pause,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(APP_NAME)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "return" => run(app, |runtime| async move {
                let _ = runtime.return_control_to_local().await;
            }),
            "pause" => run(app, |runtime| async move {
                let paused = runtime.snapshot().await.share_settings.pause_all;
                let update = PreferenceUpdate {
                    pause_all: Some(!paused),
                    ..Default::default()
                };
                let _ = runtime.update_local_preferences(update).await;
            }),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(TrayItems {
        open,
        return_control,
        pause,
        quit,
        labels: Mutex::new(labels),
    });
    Ok(())
}

pub fn exists(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
}

fn run<F>(app: &AppHandle, action: impl FnOnce(AppRuntime) -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let state = app.state::<AppState>();
    if let (Some(runtime), Some(rt)) = (&state.runtime, &state.tokio_rt) {
        rt.spawn(action(runtime.clone()));
    }
}

pub fn set_labels(app: &AppHandle, labels: &TrayLabels) -> tauri::Result<()> {
    let Some(items) = app.try_state::<TrayItems>() else {
        return Ok(());
    };
    items.open.set_text(&labels.open)?;
    items.return_control.set_text(&labels.return_control)?;
    items.pause.set_text(&labels.pause)?;
    items.quit.set_text(&labels.quit)?;
    *items
        .labels
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = labels.clone();
    Ok(())
}

pub fn show_state(app: &AppHandle, snapshot: &AppSnapshot) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    let here = &snapshot.device.device_id;
    let elsewhere = [&snapshot.mouse_at, &snapshot.keyboard_at]
        .into_iter()
        .find(|device_id| *device_id != here)
        .and_then(|device_id| {
            snapshot
                .peers
                .iter()
                .find(|peer| peer.device_id == *device_id)
        });
    let paused = snapshot.share_settings.pause_all;
    let status = {
        let labels = items
            .labels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match elsewhere {
            Some(peer) => Some(labels.controlling.replace("{name}", &peer.device_name)),
            None if paused => Some(labels.paused.clone()),
            None => None,
        }
    };
    let _ = items
        .return_control
        .set_enabled(elsewhere.is_some() || snapshot.controlled_by.is_some());
    let _ = items.pause.set_checked(paused);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let tooltip = match status {
            Some(status) => format!("{APP_NAME}: {status}"),
            None => APP_NAME.to_string(),
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
}
