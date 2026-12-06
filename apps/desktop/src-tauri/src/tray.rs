use tauri::{
    App, AppHandle, Manager,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use crate::runtime::{AppState, ForwardControl, cleanup_forwards};

const MENU_SHOW: &str = "tray_show";
const MENU_STOP_ALL: &str = "tray_stop_all";
const MENU_QUIT: &str = "tray_quit";

pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn stop_all_tunnels(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    crate::supervisor::clear_pending(&state);
    let forwards = if let Ok(mut runtime) = state.runtime.lock() {
        let ids = runtime.running_ids();
        let mut collected = Vec::new();
        for id in ids {
            if let Some(forward) = runtime.cancel(&id) {
                collected.push((id, forward));
            }
        }
        collected
    } else {
        Vec::new()
    };
    for (id, mut forward) in forwards {
        let err = forward.stop_forward().err();
        if let Ok(mut runtime) = state.runtime.lock() {
            runtime.finish_stop(&id, err);
        }
    }
}

pub(crate) fn setup_tray(app: &App) -> Result<(), Box<dyn std::error::Error>> {
    let show = MenuItem::with_id(app, MENU_SHOW, "显示主窗口", true, None::<&str>)?;
    let stop_all = MenuItem::with_id(app, MENU_STOP_ALL, "停止全部转发", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, "退出 SSH Forward", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &stop_all, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("SSH Forward")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            MENU_SHOW => show_main_window(app),
            MENU_STOP_ALL => stop_all_tunnels(app),
            MENU_QUIT => {
                if let Some(state) = app.try_state::<AppState>() {
                    cleanup_forwards(&state);
                }
                app.exit(0);
            }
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
        builder = builder.icon(icon.clone());
    }
    let _ = builder.build(app)?;
    Ok(())
}
