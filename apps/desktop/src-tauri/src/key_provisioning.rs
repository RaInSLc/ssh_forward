use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde::{Deserialize, Serialize};
use ssh_forward_config::{
    Auth, AuthType, ConfigLock, Host, SaveCondition, load, save_with_condition,
};

use crate::{
    commands_support::ensure_host_has_no_active_tunnels,
    key_provisioning_process::{
        command_output, command_output_with_input, prepare_connection, run_ssh,
    },
    runtime::AppState,
};
use tauri::State;

#[tauri::command]
pub(crate) async fn deploy_host_public_key(
    host_id: String,
    private_key_path: String,
    state: State<'_, AppState>,
) -> Result<DeployResult, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || deploy_key(&state, &host_id, &private_key_path))
        .await
        .map_err(|error| format!("公钥部署后台任务失败：{error}"))?
}

#[tauri::command]
pub(crate) async fn verify_host_private_key(
    host_id: String,
    private_key_path: String,
    state: State<'_, AppState>,
) -> Result<KeyInfo, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || verify_key(&state, &host_id, &private_key_path))
        .await
        .map_err(|error| format!("私钥验证后台任务失败：{error}"))?
}

#[tauri::command]
pub(crate) async fn commit_host_private_key(
    host_id: String,
    private_key_path: String,
    remove_stored_password: bool,
    state: State<'_, AppState>,
) -> Result<KeyInfo, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        commit_key(&state, &host_id, &private_key_path, remove_stored_password)
    })
    .await
    .map_err(|error| format!("私钥认证提交后台任务失败：{error}"))?
}

const DEPLOY_SCRIPT: &str = r#"umask 077; mkdir -p "$HOME/.ssh" && chmod 700 "$HOME/.ssh" && touch "$HOME/.ssh/authorized_keys" && chmod 600 "$HOME/.ssh/authorized_keys" && IFS= read -r key && set -- $key && if awk -v t="$1" -v b="$2" '$1==t && $2==b {found=1} END {exit !found}' "$HOME/.ssh/authorized_keys"; then printf already_present; else printf '%s\n' "$key" >> "$HOME/.ssh/authorized_keys" && printf inserted; fi"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrepareKeyInput {
    pub(crate) private_key_path: String,
    pub(crate) generate: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyInfo {
    pub(crate) private_key_path: String,
    pub(crate) key_type: String,
    pub(crate) fingerprint: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolStatus {
    pub(crate) ssh_version: String,
    pub(crate) keygen_available: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeployResult {
    pub(crate) disposition: String,
    pub(crate) fingerprint: String,
}

pub(crate) fn check_tools() -> Result<ToolStatus, String> {
    let ssh = command_output(Command::new("ssh").arg("-V"))?;
    let version = String::from_utf8_lossy(if ssh.stderr.is_empty() {
        &ssh.stdout
    } else {
        &ssh.stderr
    })
    .trim()
    .to_owned();
    // ssh-keygen -? may exit nonzero even when the tool is available.
    command_output(Command::new("ssh-keygen").arg("-?"))?;
    let keygen_available = true;
    if version.is_empty() || !keygen_available {
        return Err("未找到可用的 OpenSSH ssh/ssh-keygen 工具".into());
    }
    Ok(ToolStatus {
        ssh_version: version,
        keygen_available,
    })
}

pub(crate) fn prepare_key(input: PrepareKeyInput) -> Result<KeyInfo, String> {
    let private = absolute_path(&input.private_key_path)?;
    let public = public_key_path(&private);
    if input.generate {
        if private.exists() || public.exists() {
            return Err("目标私钥或公钥文件已存在，已拒绝覆盖".into());
        }
        if let Some(parent) = private.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("无法创建密钥目录：{error}"))?;
        }
        let output = command_output(
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-a", "100", "-N", "", "-f"])
                .arg(&private),
        )?;
        require_success(output, "生成 Ed25519 密钥失败")?;
    } else if !private.is_file() {
        return Err("私钥文件不存在".into());
    }
    inspect_key(&private)
}

pub(crate) fn deploy_key(
    state: &AppState,
    host_id: &str,
    private_key_path: &str,
) -> Result<DeployResult, String> {
    let (path, config, host) = current_host(state, host_id)?;
    let key = inspect_key(Path::new(private_key_path))?;
    let public_key = derive_public_key(Path::new(&key.private_key_path))?;
    let known_hosts = ssh_forward_core::known_hosts_path(&path);
    let command = prepare_connection(&config, &host, Some(&known_hosts), None)?;
    let output = run_ssh(command, DEPLOY_SCRIPT, Some(public_key.as_bytes()))?;
    let output = require_success(output, "部署公钥失败")?;
    let disposition = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !matches!(disposition.as_str(), "inserted" | "already_present") {
        return Err("远端未返回有效的公钥部署结果".into());
    }
    Ok(DeployResult {
        disposition,
        fingerprint: key.fingerprint,
    })
}

pub(crate) fn verify_key(
    state: &AppState,
    host_id: &str,
    private_key_path: &str,
) -> Result<KeyInfo, String> {
    let (path, config, host) = current_host(state, host_id)?;
    verify_key_for_host(&path, &config, &host, private_key_path)
}

fn verify_key_for_host(
    path: &Path,
    config: &ssh_forward_config::Config,
    host: &Host,
    private_key_path: &str,
) -> Result<KeyInfo, String> {
    let private_snapshot = PrivateKeySnapshot::capture(private_key_path)?;
    let key = inspect_key(Path::new(private_key_path))?;
    let known_hosts = ssh_forward_core::known_hosts_path(path);
    let command = prepare_connection(
        config,
        host,
        Some(&known_hosts),
        Some(Path::new(&key.private_key_path)),
    )?;
    require_success(run_ssh(command, "true", None)?, "私钥登录验证失败")?;
    private_snapshot.check()?;
    Ok(key)
}

pub(crate) fn commit_key(
    state: &AppState,
    host_id: &str,
    private_key_path: &str,
    remove_stored_password: bool,
) -> Result<KeyInfo, String> {
    commit_key_with_verifier(
        state,
        host_id,
        private_key_path,
        remove_stored_password,
        verify_key_for_host,
    )
}

fn commit_key_with_verifier(
    state: &AppState,
    host_id: &str,
    private_key_path: &str,
    remove_stored_password: bool,
    verify: impl FnOnce(&Path, &ssh_forward_config::Config, &Host, &str) -> Result<KeyInfo, String>,
) -> Result<KeyInfo, String> {
    let (path, config, host, generation) = {
        let _operation = state
            .config_operation
            .lock()
            .map_err(|_| "配置操作锁不可用")?;
        let (path, config, host) = current_host(state, host_id)?;
        ensure_host_has_no_active_tunnels(state, &config, host_id, "切换为私钥认证")?;
        let generation = state
            .config_generation
            .load(std::sync::atomic::Ordering::Acquire);
        (path, config, host, generation)
    };
    if host.auth.kind == AuthType::Password && !remove_stored_password {
        return Err("切换为私钥认证前必须明确同意删除本地保存的密码".into());
    }
    let private_snapshot = PrivateKeySnapshot::capture(private_key_path)?;
    let key = verify(&path, &config, &host, private_key_path)?;
    let _operation = state
        .config_operation
        .lock()
        .map_err(|_| "配置操作锁不可用")?;
    let active_path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    if active_path != path
        || state
            .config_generation
            .load(std::sync::atomic::Ordering::Acquire)
            != generation
    {
        return Err("配置在私钥验证期间已变化，请重新执行".into());
    }

    let _guard = ConfigLock::acquire(&path).map_err(|error| error.to_string())?;
    let initial_bytes = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("读取配置文件失败：{error}")),
    };
    let mut latest = load(&path).map_err(|error| error.to_string())?;
    // 文件锁覆盖比较和写入，也检测未经过本进程generation计数的外部修改。
    if serde_json::to_value(&latest).map_err(|error| error.to_string())?
        != serde_json::to_value(&config).map_err(|error| error.to_string())?
    {
        return Err("配置在私钥验证期间已变化，请重新执行".into());
    }
    ensure_host_has_no_active_tunnels(state, &latest, host_id, "切换为私钥认证")?;
    let current = latest
        .hosts
        .iter_mut()
        .find(|item| item.id == host_id)
        .ok_or("服务器配置已不存在")?;
    if !same_connection(current, &host) {
        return Err("服务器配置在向导执行期间已变化，请重新执行".into());
    }
    current.auth = Auth {
        kind: AuthType::PrivateKey,
        private_key: Some(key.private_key_path.clone()),
        credential_id: None,
        encrypted_password: None,
    };
    current.identities_only = Some(true);
    private_snapshot.check()?;
    let condition = match initial_bytes.as_deref() {
        Some(bytes) => SaveCondition::MustMatchBytes(bytes),
        None => SaveCondition::MustNotExist,
    };
    let _path_guard = state.config_path.lock().map_err(|_| "配置路径锁不可用")?;
    save_with_condition(&path, &latest, condition).map_err(|error| error.to_string())?;
    crate::snapshot::record_saved(state, &path, &latest);
    drop(_path_guard);
    crate::authorization::track_edit(state, &path, &config, &latest);
    Ok(key)
}

#[cfg(test)]
#[path = "key_provisioning_commit_tests.rs"]
mod commit_tests;

struct PrivateKeySnapshot {
    path: PathBuf,
    contents: Vec<u8>,
}

impl PrivateKeySnapshot {
    fn capture(path: &str) -> Result<Self, String> {
        let path = absolute_path(path)?;
        let contents = fs::read(&path).map_err(|_| "无法读取待验证的私钥文件")?;
        Ok(Self { path, contents })
    }

    fn check(&self) -> Result<(), String> {
        match fs::read(&self.path) {
            Ok(contents) if contents == self.contents => Ok(()),
            _ => Err("私钥文件在验证期间已变化或无法读取，请重新执行".into()),
        }
    }
}

fn inspect_key(private: &Path) -> Result<KeyInfo, String> {
    let private = absolute_path(private.to_string_lossy().as_ref())?;
    let public = derive_public_key(&private)?;
    let parts = public.split_whitespace().collect::<Vec<_>>();
    if parts.len() < 2 || !parts[0].starts_with("ssh-") {
        return Err("公钥格式无效".into());
    }
    let mut fingerprint = Command::new("ssh-keygen");
    fingerprint.args(["-lf", "-"]);
    let output = command_output_with_input(
        &mut fingerprint,
        Some(public.as_bytes().to_vec()),
        std::time::Duration::from_secs(30),
    )?;
    let output = require_success(output, "无法读取密钥指纹")?;
    let fields = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let fingerprint = fields.get(1).cloned().ok_or("ssh-keygen 未返回密钥指纹")?;
    Ok(KeyInfo {
        private_key_path: private.display().to_string(),
        key_type: parts[0].to_owned(),
        fingerprint,
    })
}

fn derive_public_key(private: &Path) -> Result<String, String> {
    let output = command_output(Command::new("ssh-keygen").args(["-y", "-f"]).arg(private))?;
    let output = require_success(output, "无法从私钥读取公钥；私钥可能已加密或格式无效")?;
    let key = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if key.contains(['\r', '\n']) || key.split_whitespace().count() < 2 {
        return Err("公钥格式无效".into());
    }
    Ok(format!("{key}\n"))
}

fn current_host(
    state: &AppState,
    host_id: &str,
) -> Result<(PathBuf, ssh_forward_config::Config, Host), String> {
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    let host = config
        .hosts
        .iter()
        .find(|host| host.id == host_id)
        .cloned()
        .ok_or("未找到服务器")?;
    Ok((path, config, host))
}

fn same_connection(left: &Host, right: &Host) -> bool {
    left.id == right.id
        && left.hostname == right.hostname
        && left.port == right.port
        && left.username == right.username
        && left.jump_host_id == right.jump_host_id
        && left.proxy_command == right.proxy_command
        && left.auth.kind == right.auth.kind
}

fn public_key_path(private: &Path) -> PathBuf {
    let mut path = private.as_os_str().to_owned();
    path.push(".pub");
    PathBuf::from(path)
}

fn absolute_path(value: &str) -> Result<PathBuf, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("私钥路径不能为空".into());
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or("无法定位用户主目录以展开 ~ 路径")?;
        return Ok(home.join(rest));
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        Ok(path)
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|error| error.to_string())
    }
}

fn require_success(output: Output, context: &str) -> Result<Output, String> {
    if output.status.success() {
        Ok(output)
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if error.is_empty() {
            context.into()
        } else {
            format!("{context}：{error}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::Config;

    #[test]
    fn public_key_path_and_connection_comparison_are_stable() {
        assert_eq!(
            public_key_path(Path::new("id_ed25519")),
            PathBuf::from("id_ed25519.pub")
        );
        let mut host = sample_host("id");
        let same = host.clone();
        assert!(same_connection(&host, &same));
        host.port = 2200;
        assert!(!same_connection(&host, &same));
        assert!(DEPLOY_SCRIPT.contains("authorized_keys"));
        assert!(DEPLOY_SCRIPT.contains("$1==t && $2==b"));
    }

    #[test]
    fn jump_host_without_a_saved_credential_is_rejected() {
        let mut config = Config::default();
        let mut jump = sample_host("jump");
        jump.auth.kind = AuthType::Password;
        let mut target = sample_host("target");
        target.jump_host_id = Some(jump.id.clone());
        config.hosts = vec![jump, target.clone()];
        assert!(
            crate::key_provisioning_process::prepare_connection(&config, &target, None, None)
                .is_err()
        );
    }

    #[test]
    fn generates_and_inspects_real_ed25519_key() {
        let directory = std::env::temp_dir().join(format!(
            "ssh-forward-key-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let private = directory.join("id_ed25519");
        let result = prepare_key(PrepareKeyInput {
            private_key_path: private.display().to_string(),
            generate: true,
        })
        .unwrap();
        assert_eq!(result.key_type, "ssh-ed25519");
        assert!(result.fingerprint.starts_with("SHA256:"));
        assert!(private.is_file());
        assert!(public_key_path(&private).is_file());
        let _ = fs::remove_dir_all(directory);
    }

    fn sample_host(id: &str) -> Host {
        Host {
            id: id.into(),
            name: id.into(),
            hostname: "example.test".into(),
            port: 22,
            username: "user".into(),
            auth: Auth::default(),
            jump_host_id: None,
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: vec![],
            enabled: true,
        }
    }
}
