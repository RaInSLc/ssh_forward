use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(windows)]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use ssh_forward_config::{Tunnel, TunnelType};
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(target_os = "macos")]
use std::process::Command;
use tauri::{AppHandle, Manager};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData},
    Storage::FileSystem::ReplaceFileW,
    UI::Shell::ShellExecuteW,
    UI::WindowsAndMessaging::SW_SHOWNORMAL,
};

const BROWSER_URL_SCHEMES: [&str; 2] = ["http", "https"];

fn default_close_to_tray() -> bool {
    true
}

#[derive(Deserialize, Serialize)]
struct Preferences {
    #[serde(default)]
    config_path: String,
    #[serde(default = "default_close_to_tray")]
    close_to_tray: bool,
}

#[cfg(debug_assertions)]
fn fallback_config_path(_app: &AppHandle) -> Result<PathBuf, String> {
    Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join("config.json"))
}

#[cfg(not(debug_assertions))]
fn fallback_config_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|path| path.join("config.json"))
        .map_err(|error| format!("无法定位应用配置目录：{error}"))
}

fn preferences_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|path| path.join("preferences.json"))
        .map_err(|error| format!("无法定位应用配置目录：{error}"))
}

fn read_preferences_file(app: &AppHandle) -> Option<Preferences> {
    let preferences = preferences_path(app).ok()?;
    let content = fs::read_to_string(preferences).ok()?;
    serde_json::from_str::<Preferences>(&content).ok()
}

fn write_preferences_file(app: &AppHandle, value: &Preferences) -> Result<(), String> {
    let preferences = preferences_path(app)?;
    let parent = preferences.parent().ok_or("应用偏好路径缺少父目录")?;
    fs::create_dir_all(parent).map_err(|error| format!("无法创建应用配置目录：{error}"))?;
    let content =
        serde_json::to_vec_pretty(value).map_err(|error| format!("无法序列化应用偏好：{error}"))?;
    let temporary = preferences.with_extension(format!("json.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| format!("无法创建应用偏好临时文件：{error}"))?;
        file.write_all(&content)
            .and_then(|_| file.sync_all())
            .map_err(|error| format!("无法写入应用偏好：{error}"))?;
        replace_preferences(&temporary, &preferences)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

pub(crate) fn default_config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let stored = read_preferences_file(app)
        .map(|preferences| PathBuf::from(preferences.config_path))
        .filter(|path| !path.as_os_str().is_empty());
    stored.map_or_else(|| fallback_config_path(app), Ok)
}

pub(crate) fn save_config_path(app: &AppHandle, path: &Path) -> Result<(), String> {
    let close_to_tray = read_close_to_tray(app);
    write_preferences_file(
        app,
        &Preferences {
            config_path: path.display().to_string(),
            close_to_tray,
        },
    )
}

pub(crate) fn read_close_to_tray(app: &AppHandle) -> bool {
    read_preferences_file(app)
        .map(|prefs| prefs.close_to_tray)
        .unwrap_or(true)
}

pub(crate) fn save_close_to_tray(app: &AppHandle, close_to_tray: bool) -> Result<(), String> {
    let config_path = read_preferences_file(app)
        .map(|prefs| prefs.config_path)
        .unwrap_or_default();
    write_preferences_file(
        app,
        &Preferences {
            config_path,
            close_to_tray,
        },
    )
}

#[cfg(windows)]
fn replace_preferences(temporary: &Path, preferences: &Path) -> Result<(), String> {
    if !preferences.exists() {
        return fs::rename(temporary, preferences)
            .map_err(|error| format!("无法保存应用偏好：{error}"));
    }
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    let replaced = unsafe {
        ReplaceFileW(
            wide(preferences).as_ptr(),
            wide(temporary).as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if replaced == 0 {
        Err(format!(
            "无法原子替换应用偏好：{}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_preferences(temporary: &Path, preferences: &Path) -> Result<(), String> {
    fs::rename(temporary, preferences).map_err(|error| format!("无法保存应用偏好：{error}"))
}

pub(crate) fn platform_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn normalized_hostname(host: &str) -> String {
    let host = host.trim();
    host.strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host)
        .to_owned()
}

fn local_browser_url(tunnel: &Tunnel) -> Result<String, String> {
    if tunnel.kind != TunnelType::Local {
        return Err("仅本地端口转发支持用浏览器打开".into());
    }
    let host = match normalized_hostname(&tunnel.local.host).as_str() {
        "127.0.0.1" => "127.0.0.1",
        "localhost" => "localhost",
        "::1" => "[::1]",
        _ => return Err("仅支持用浏览器打开本地绑定地址".into()),
    };
    let (scheme, path) =
        ssh_forward_config::parse_browser_access(tunnel.browser_path.as_deref().unwrap_or(""))?;
    Ok(format!("{scheme}://{}:{}{path}", host, tunnel.local.port))
}

fn ensure_openable_url(url: &str) -> Result<(), String> {
    let Some((scheme, _)) = url.split_once("://") else {
        return Err("URL 缺少 scheme，已拒绝打开".into());
    };
    if !BROWSER_URL_SCHEMES
        .iter()
        .any(|item| scheme.eq_ignore_ascii_case(item))
    {
        return Err(format!("不支持用浏览器打开 {scheme} 链接"));
    }
    Ok(())
}

#[cfg(windows)]
fn open_url_with_system(url: &str) -> Result<(), String> {
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let operation = wide("open");
    let target = wide(url);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        return Err(format!(
            "无法打开系统默认浏览器（ShellExecuteW 返回 {result}）"
        ));
    }
    Ok(())
}

pub(crate) fn open_in_browser(tunnel: &Tunnel) -> Result<(), String> {
    let url = local_browser_url(tunnel)?;
    ensure_openable_url(&url)?;
    #[cfg(windows)]
    open_url_with_system(&url)?;
    #[cfg(target_os = "macos")]
    Command::new("open")
        .arg(&url)
        .spawn()
        .map_err(|error| format!("无法打开系统默认浏览器：{error}"))?;
    #[cfg(not(any(windows, target_os = "macos")))]
    return Err("当前平台尚不支持打开系统默认浏览器".into());
    #[cfg(any(windows, target_os = "macos"))]
    Ok(())
}

#[cfg(windows)]
pub(crate) fn protect_password(password: &str) -> Result<String, String> {
    let mut input = password.as_bytes().to_vec();
    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().map_err(|_| "密码长度无效")?,
        pbData: input.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let success = unsafe {
        CryptProtectData(
            &input_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if success == 0 {
        return Err("Windows DPAPI 无法加密密码".into());
    }
    let encrypted =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(STANDARD.encode(encrypted))
}

#[cfg(not(windows))]
pub(crate) fn protect_password(_password: &str) -> Result<String, String> {
    Err("当前版本仅支持 Windows 的密码认证；请使用 SSH Agent 或私钥".into())
}

#[cfg(test)]
mod tests {
    use super::{ensure_openable_url, local_browser_url};
    use ssh_forward_config::{Endpoint, Tunnel, TunnelType};

    fn tunnel(host: &str) -> Tunnel {
        Tunnel {
            id: "id".into(),
            name: "web".into(),
            host_id: "host".into(),
            kind: TunnelType::Local,
            local: Endpoint {
                host: host.into(),
                port: 8080,
            },
            remote: Some(Endpoint::localhost(80)),
            gateway_ports: false,
            custom_options: vec![],
            auto_start: false,
            auto_reconnect: true,
            auto_open_browser: false,
            browser_path: None,
            enabled: true,
        }
    }

    #[test]
    fn browser_urls_are_restricted() {
        assert!(ensure_openable_url("https://127.0.0.1").is_ok());
        assert!(ensure_openable_url("HTTP://127.0.0.1").is_ok());
        assert!(ensure_openable_url("file:///tmp/a").is_err());
        assert!(ensure_openable_url("javascript://127.0.0.1").is_err());
        assert!(ensure_openable_url("127.0.0.1:8080").is_err());
        assert!(local_browser_url(&tunnel("127.0.0.1")).is_ok());
        assert!(local_browser_url(&tunnel("0.0.0.0")).is_err());
    }

    #[test]
    fn browser_url_formats_ipv6_loopback() {
        assert_eq!(
            local_browser_url(&tunnel("::1")).unwrap(),
            "http://[::1]:8080"
        );
        assert_eq!(
            local_browser_url(&tunnel("localhost")).unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            local_browser_url(&tunnel("[::1]")).unwrap(),
            "http://[::1]:8080"
        );
    }

    #[test]
    fn browser_url_appends_access_path() {
        let mut value = tunnel("127.0.0.1");
        value.browser_path = Some("0bf9b742cb".into());
        assert_eq!(
            local_browser_url(&value).unwrap(),
            "http://127.0.0.1:8080/0bf9b742cb"
        );

        value.browser_path = Some("http://127.0.0.1:37938/0bf9b742cb".into());
        assert_eq!(
            local_browser_url(&value).unwrap(),
            "http://127.0.0.1:8080/0bf9b742cb"
        );

        value.browser_path = Some("https://example.test:8443/panel".into());
        assert_eq!(
            local_browser_url(&value).unwrap(),
            "https://127.0.0.1:8080/panel"
        );
    }

    #[test]
    fn browser_url_rejects_unsupported_access_scheme_and_non_local_tunnels() {
        let mut value = tunnel("127.0.0.1");
        value.browser_path = Some("javascript://alert".into());
        assert!(local_browser_url(&value).is_err());

        value.browser_path = None;
        value.kind = TunnelType::Dynamic;
        assert!(local_browser_url(&value).is_err());

        value.kind = TunnelType::Remote;
        assert!(local_browser_url(&value).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_produces_a_user_scoped_ciphertext() {
        let encrypted = super::protect_password("test-password-123").unwrap();
        assert_ne!(encrypted, "test-password-123");
        assert!(!encrypted.is_empty());
    }
}
