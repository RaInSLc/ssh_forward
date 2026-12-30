use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

use sha2::{Digest, Sha256};
use ssh_forward_config::{Config, ConfigLock, Host, load};
use ssh_forward_core::known_hosts_path;
use ssh_forward_ssh::ConnectionSpec;
use tauri::State;

use crate::{runtime::AppState, snapshot, trust::KnownHostsStage};

#[path = "sftp_console.rs"]
mod console;

const SSH_FLAG: &str = "--ssh-forward-internal-ssh";
const SFTP_FLAG: &str = "--ssh-forward-internal-sftp";
const CHANGED: &str = "配置已变更或切换，请刷新后重新打开命令行";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Client {
    Ssh,
    Sftp,
}

impl Client {
    fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Self::Ssh => SSH_FLAG,
            Self::Sftp => SFTP_FLAG,
        }
    }

    fn from_flag(value: &std::ffi::OsStr) -> Option<Self> {
        [Self::Ssh, Self::Sftp]
            .into_iter()
            .find(|kind| value == kind.flag())
    }
}

#[tauri::command]
pub(crate) async fn open_host_ssh(
    id: String,
    expected_path: String,
    expected_generation: u64,
    state: State<'_, AppState>,
) -> Result<String, String> {
    open(Client::Ssh, id, expected_path, expected_generation, state).await
}

#[tauri::command]
pub(crate) async fn open_host_sftp(
    id: String,
    expected_path: String,
    expected_generation: u64,
    state: State<'_, AppState>,
) -> Result<String, String> {
    open(Client::Sftp, id, expected_path, expected_generation, state).await
}

async fn open(
    client: Client,
    id: String,
    expected_path: String,
    expected_generation: u64,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        launch(&state, client, &id, &expected_path, expected_generation)
    })
    .await
    .map_err(|_| format!("启动 {} 任务失败", client.label()))?
}

fn launch(
    state: &AppState,
    client: Client,
    id: &str,
    expected_path: &str,
    generation: u64,
) -> Result<String, String> {
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    if state.shutdown.load(Ordering::Acquire) {
        return Err("应用正在退出".into());
    }
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    if path.to_str() != Some(expected_path) || !path.is_absolute() {
        return Err(CHANGED.into());
    }
    let _lock = ConfigLock::acquire(&path).map_err(|e| e.to_string())?;
    let signature = revision(&path, &state.preferences_path)?;
    let (config, current) = snapshot::read_and_track_config(state, &path)?;
    if generation != current || revision(&path, &state.preferences_path)? != signature {
        return Err(CHANGED.into());
    }
    let (host, _) = route(&config, id)?;
    console::program(client)?;
    let args = [
        client.flag(),
        expected_path,
        state
            .preferences_path
            .to_str()
            .ok_or("无法识别偏好文件路径")?,
        id,
        &signature,
    ];
    console::open(&args)?;
    Ok(format!(
        "已请求打开「{}」的 {} 命令行，请在系统终端查看连接结果",
        host.name,
        client.label()
    ))
}

pub(crate) fn route<'a>(
    config: &'a Config,
    id: &str,
) -> Result<(&'a Host, Option<&'a Host>), String> {
    let host = config
        .hosts
        .iter()
        .find(|h| h.id == id)
        .ok_or("未找到目标服务器，请刷新配置")?;
    if !host.enabled {
        return Err("目标服务器已禁用".into());
    }
    let jump = host
        .jump_host_id
        .as_deref()
        .map(|id| {
            config
                .hosts
                .iter()
                .find(|h| h.id == id && h.enabled)
                .ok_or("跳板机不存在或已禁用")
        })
        .transpose()?;
    Ok((host, jump))
}

// Only public selectors and a revision are handed to the terminal. The child
// reads credentials from the same validated config, never from argv or JS.
pub(crate) fn revision(path: &Path, preferences: &Path) -> Result<String, String> {
    let mut hash = Sha256::new();
    let bytes = fs::read(path).map_err(|_| "无法读取服务器配置")?;
    hash.update(Sha256::digest(bytes));
    match fs::read(preferences) {
        Ok(bytes) => hash.update(Sha256::digest(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("无法核对当前配置选择".into()),
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn dispatch() {
    let mut args = env::args_os().skip(1);
    let Some(client) = args.next().as_deref().and_then(Client::from_flag) else {
        return;
    };
    let (Some(path), Some(prefs), Some(id), Some(rev), None) = (
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) else {
        std::process::exit(2);
    };
    let path = PathBuf::from(path);
    let prefs = PathBuf::from(prefs);
    if !path.is_absolute() || !prefs.is_absolute() {
        std::process::exit(2);
    }
    let mut terminal = match console::Terminal::attach(client) {
        Ok(terminal) => terminal,
        Err(_) => std::process::exit(1),
    };
    let result = session(
        &path,
        &prefs,
        &id.to_string_lossy(),
        &rev.to_string_lossy(),
        &terminal,
    );
    if let Err(error) = result {
        terminal.failure(&error);
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn session(
    path: &Path,
    preferences: &Path,
    id: &str,
    expected_revision: &str,
    terminal: &console::Terminal,
) -> Result<(), String> {
    let check = || {
        if revision(path, preferences)? != expected_revision {
            return Err(CHANGED.to_owned());
        }
        Ok(())
    };
    let label = terminal.client.label();
    let (mut client, stage) = {
        let _lock = ConfigLock::acquire(path).map_err(|e| e.to_string())?;
        check()?;
        let config = load(path).map_err(|_| "无法加载服务器配置，请检查服务器设置")?;
        let (host, jump_host) = route(&config, id)?;
        let known_hosts = known_hosts_path(path);
        if let Some(parent) = known_hosts.parent() {
            fs::create_dir_all(parent).map_err(|_| "创建主机指纹目录失败")?;
        }
        let stage = KnownHostsStage::prepare(&known_hosts, config.settings.host_key_policy)?;
        let spec = ConnectionSpec {
            settings: &config.settings,
            host,
            jump_host,
            known_hosts: Some(stage.path()),
        };
        let program = console::program(terminal.client)?;
        let mut command = match terminal.client {
            Client::Ssh => spec.prepare_ssh_console(&program),
            Client::Sftp => spec.prepare_sftp(&program),
        }
        .map_err(|e| e.to_string())?;
        terminal
            .configure(&mut command)
            .map_err(|e| format!("无法连接控制台（{e}）"))?;
        check()?;
        let child = command
            .spawn()
            .map_err(|e| format!("启动系统 {label} 失败（{e}）"))?;
        (child, stage)
    };
    // Do not lock the configuration for the duration of an interactive session.
    let status = client
        .wait()
        .map_err(|e| format!("等待 {label} 退出失败（{e}）"))?;
    if !status.success() {
        let reason = match terminal.client {
            Client::Ssh => "SSH 会话未正常结束，请查看上方登录提示和远程命令退出状态。",
            Client::Sftp => "SFTP 会话失败。请检查上方登录、主机指纹或 SFTP 子系统提示。",
        };
        return Err(reason.into());
    }
    let _lock = ConfigLock::acquire(path).map_err(|e| e.to_string())?;
    check().map_err(|_| "会话期间配置已变更，未写入本次主机指纹".to_owned())?;
    stage.commit().map(|_| ())
}

#[cfg(test)]
#[path = "sftp_tests.rs"]
mod tests;
