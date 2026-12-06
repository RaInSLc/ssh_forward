use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::process::Command;
use tauri::AppHandle;

use crate::platform;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppPreferences {
    pub(crate) close_to_tray: bool,
    pub(crate) auto_launch: bool,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            auto_launch: false,
        }
    }
}

#[tauri::command]
pub(crate) fn get_app_preferences(app: AppHandle) -> AppPreferences {
    load_preferences(&app)
}

#[tauri::command]
pub(crate) fn save_app_preferences(
    prefs: AppPreferences,
    app: AppHandle,
) -> Result<AppPreferences, String> {
    save_preferences(&app, prefs)
}

pub(crate) fn load_preferences(app: &AppHandle) -> AppPreferences {
    let close_to_tray = platform::read_close_to_tray(app);
    let auto_launch = is_autostart_enabled();
    AppPreferences {
        close_to_tray,
        auto_launch,
    }
}

pub(crate) fn save_preferences(
    app: &AppHandle,
    prefs: AppPreferences,
) -> Result<AppPreferences, String> {
    platform::save_close_to_tray(app, prefs.close_to_tray)?;
    set_autostart_enabled(prefs.auto_launch)?;
    Ok(AppPreferences {
        close_to_tray: prefs.close_to_tray,
        auto_launch: is_autostart_enabled(),
    })
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "SSHForward";

#[cfg(windows)]
pub(crate) fn is_autostart_enabled() -> bool {
    let mut cmd = Command::new("reg");
    cmd.args(["query", RUN_KEY, "/v", RUN_VALUE])
        .creation_flags(0x0800_0000);
    cmd.output().is_ok_and(|out| out.status.success())
}

#[cfg(windows)]
pub(crate) fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let mut cmd = Command::new("reg");
    cmd.creation_flags(0x0800_0000);
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|error| format!("无法获取当前可执行文件路径：{error}"))?;
        let value = format!("\"{}\" --minimized", exe.display());
        let output = cmd
            .args([
                "add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &value, "/f",
            ])
            .output()
            .map_err(|error| format!("无法写入开机自启注册表：{error}"))?;
        if !output.status.success() {
            return Err("设置开机自启动失败（reg add 返回非零状态）".into());
        }
    } else if is_autostart_enabled() {
        let output = cmd
            .args(["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])
            .output()
            .map_err(|error| format!("无法清理开机自启注册表：{error}"))?;
        if !output.status.success() {
            return Err("取消开机自启动失败（reg delete 返回非零状态）".into());
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn plist_path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .map(|home| home.join("Library/LaunchAgents/com.sshforward.desktop.plist"))
}

#[cfg(target_os = "macos")]
pub(crate) fn is_autostart_enabled() -> bool {
    plist_path().is_some_and(|path| path.is_file())
}

#[cfg(target_os = "macos")]
pub(crate) fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let path = plist_path().ok_or("无法定位 macOS LaunchAgents 目录")?;
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|error| format!("无法获取当前可执行文件路径：{error}"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建 LaunchAgents 目录：{error}"))?;
        }
        let plist = format!(
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" ",
                "\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
                "<plist version=\"1.0\"><dict>\n",
                "  <key>Label</key><string>com.sshforward.desktop</string>\n",
                "  <key>ProgramArguments</key><array><string>{}</string><string>--minimized</string></array>\n",
                "  <key>RunAtLoad</key><true/>\n",
                "</dict></plist>\n"
            ),
            exe.display()
        );
        std::fs::write(&path, plist).map_err(|error| format!("无法写入开机自启配置：{error}"))?;
    } else if path.exists() {
        std::fs::remove_file(&path).map_err(|error| format!("无法移除开机自启配置：{error}"))?;
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn is_autostart_enabled() -> bool {
    false
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    Err("当前平台暂不支持开机自启动设置".into())
}
