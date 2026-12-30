#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod authorization;
mod autostart;
mod commands;
mod commands_support;
mod diagnostics;
mod files;
mod host_tools;
mod inputs;
mod key_provisioning;
mod key_provisioning_process;
mod orchestration;
mod overview;
mod platform;
mod retry;
mod runtime;
mod runtime_support;
mod sftp;
mod snapshot;
mod supervisor;
mod tcp;
mod terminal;
mod tray;
mod trust;

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
};

use runtime::{AppState, SupervisorHealth, cleanup_forwards, stop_all_forwards};
use tauri::Manager;

fn main() {
    ssh_forward_ssh::dispatch_ssh_helper();
    sftp::dispatch();
    tauri::Builder::default()
        .manage(files::FileManager::default())
        .plugin(tauri_plugin_single_instance::init(
            |app, _arguments, _cwd| {
                tray::show_main_window(app);
            },
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let default_path =
                platform::default_config_path(app.handle()).map_err(std::io::Error::other)?;
            let seen_on_disk =
                default_path.exists() || platform::has_saved_config_path(app.handle());
            let state = AppState {
                config_path: Arc::new(Mutex::new(default_path)),
                preferences_path: platform::preferences_path(app.handle())
                    .map_err(std::io::Error::other)?,
                config_operation: Arc::new(Mutex::new(())),
                runtime: Arc::new(Mutex::new(runtime::RuntimeStore::new())),
                shutdown: Arc::new(AtomicBool::new(false)),
                supervisor: Arc::new(Mutex::new(None)),
                start_workers: Arc::new(Mutex::new(Vec::new())),
                pending_starts: Arc::new(Mutex::new(VecDeque::new())),
                config_generation: Arc::new(AtomicU64::new(1)),
                auto_start_epoch: Arc::new(AtomicU64::new(1)),
                auto_start_cancelled_epoch: Arc::new(AtomicU64::new(0)),
                stop_epoch: Arc::new(AtomicU64::new(0)),
                supervisor_health: Arc::new(Mutex::new(SupervisorHealth {
                    state: "stopped".into(),
                    message: None,
                })),
                last_known_config: Arc::new(Mutex::new(None)),
                approved_auto_start: Arc::new(Mutex::new(None)),
                config_seen_on_disk: Arc::new(AtomicBool::new(seen_on_disk)),
                tray_ready: Arc::new(AtomicBool::new(false)),
            };
            app.manage(state.clone());
            supervisor::start(&state).map_err(std::io::Error::other)?;
            let tray_ok = match tray::setup_tray(app) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("tray setup skipped: {error}");
                    false
                }
            };
            state
                .tray_ready
                .store(tray_ok, std::sync::atomic::Ordering::Release);
            if tray_ok
                && std::env::args().any(|arg| arg == "--minimized")
                && let Some(window) = app.get_webview_window("main")
            {
                let _ = window.hide();
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                let tray_ready = window.try_state::<AppState>().is_some_and(|state| {
                    state.tray_ready.load(std::sync::atomic::Ordering::Acquire)
                });
                if tray_ready && platform::read_close_to_tray(window.app_handle()) {
                    api.prevent_close();
                    let _ = window.hide();
                } else if let Some(state) = window.try_state::<AppState>() {
                    cleanup_forwards(&state);
                }
            }
            tauri::WindowEvent::Destroyed => {
                if let Some(files) = window.try_state::<files::FileManager>() {
                    files.close(None);
                }
                if let Some(state) = window.try_state::<AppState>() {
                    // 窗口重建/WebView 崩溃时只停止转发，不能永久关闭监督线程。
                    let _ = stop_all_forwards(&state);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            overview::get_connection_overview,
            commands::get_available_port,
            authorization::preview_config_switch,
            authorization::get_startup_authorization,
            authorization::revoke_startup_authorization,
            commands::set_config_path,
            commands::validate_config,
            commands::save_settings,
            commands::create_host,
            commands::edit_host,
            commands::delete_host,
            commands::create_tunnel,
            commands::edit_tunnel,
            commands::delete_tunnel,
            commands::start_tunnel,
            diagnostics::get_tunnel_diagnostics,
            diagnostics::check_tunnel_health,
            commands::open_tunnel_in_browser,
            commands::stop_tunnel,
            commands::restart_app,
            autostart::get_app_preferences,
            autostart::save_app_preferences,
            host_tools::test_host_connection,
            host_tools::import_ssh_config_hosts,
            host_tools::export_sanitized_config,
            terminal::open_host_terminal,
            sftp::open_host_ssh,
            sftp::open_host_sftp,
            files::sftp_begin,
            files::sftp_connect,
            files::sftp_list,
            files::sftp_mkdir,
            files::sftp_transfer,
            files::sftp_check_transfer,
            files::sftp_status,
            files::sftp_cancel,
            files::sftp_close,
            commands::check_ssh_key_tools,
            commands::prepare_ssh_key,
            key_provisioning::deploy_host_public_key,
            key_provisioning::verify_host_private_key,
            key_provisioning::commit_host_private_key
        ])
        .build(tauri::generate_context!())
        .expect("error while building SSH Forward desktop application")
        .run(|app_handle, event| {
            if matches!(
                event,
                tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
            ) && let Some(state) = app_handle.try_state::<AppState>()
            {
                if let Some(files) = app_handle.try_state::<files::FileManager>() {
                    files.close(None);
                }
                cleanup_forwards(&state);
            }
        });
}
