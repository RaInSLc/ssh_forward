use std::process::Command;

use ssh_forward_config::{AuthType, Config, Host, load};
use ssh_forward_core::known_hosts_path;
use ssh_forward_ssh::{ConnectionSpec, interactive_ssh_arguments};
use tauri::State;

use crate::runtime::AppState;

/// 在系统原生终端中打开指定服务器的交互式 SSH 会话。
///
/// - Windows 密码认证或跳板机主机：复用 `ConnectionSpec::prepare`（DPAPI 密文 askpass + 内部跳板代理）
///   直接以独立控制台拉起 `ssh`，全程不向命令行或磁盘暴露明文密码，自动完成跳板机与目标机认证。
/// - 非密码直连主机：优先拉起 Windows Terminal（`wt.exe`），不存在时回退系统控制台。
#[tauri::command]
pub(crate) async fn open_host_terminal(
    name: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || open_host_terminal_sync(&state, &name))
        .await
        .map_err(|error| format!("打开系统终端失败：{error}"))?
}

fn open_host_terminal_sync(state: &AppState, name: &str) -> Result<String, String> {
    let path = state
        .config_path
        .lock()
        .map_err(|_| "配置路径锁不可用")?
        .clone();
    let config = load(&path).map_err(|error| error.to_string())?;
    let (host, jump_host) = resolve_host_for_terminal(&config, name)?;
    let known_hosts = known_hosts_path(&path);
    if let Some(parent) = known_hosts.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    }

    #[cfg(windows)]
    if needs_managed_session(host, jump_host) {
        let spec = ConnectionSpec {
            settings: &config.settings,
            host,
            jump_host,
            known_hosts: Some(&known_hosts),
        };
        let command = spec
            .prepare(Vec::new(), None, &[])
            .map_err(|error| format!("准备 SSH 终端连接失败：{error}"))?;
        let title = format_terminal_title(host);
        spawn_managed_windows_console(&title, &command)?;
        return Ok(format!(
            "已在系统终端中打开「{}」（已通过安全凭据自动认证）",
            host.name
        ));
    }

    let ssh_args = interactive_ssh_arguments(&config.settings, host, jump_host, Some(&known_hosts));
    let title = format_terminal_title(host);
    let launcher = spawn_system_terminal(&title, &ssh_args)?;
    let mut message = format!("已在 {launcher} 中打开「{}」终端", host.name);
    if host.auth.kind == AuthType::Password {
        message.push_str("（密码认证主机请在终端中输入密码，或使用密钥登录向导切换免密）");
    }
    Ok(message)
}

#[allow(dead_code)]
fn needs_managed_session(host: &Host, jump_host: Option<&Host>) -> bool {
    host.auth.kind == AuthType::Password
        || jump_host.is_some_and(|jump| {
            jump.auth.kind == AuthType::Password || jump.auth.kind == AuthType::PrivateKey
        })
}

fn resolve_host_for_terminal<'a>(
    config: &'a Config,
    name: &str,
) -> Result<(&'a Host, Option<&'a Host>), String> {
    let host = config
        .hosts
        .iter()
        .find(|item| item.name == name)
        .ok_or_else(|| format!("未找到服务器 '{name}'"))?;
    if !host.enabled {
        return Err(format!(
            "服务器 '{}' 已禁用，请先启用后再打开终端",
            host.name
        ));
    }
    let jump_host = match host.jump_host_id.as_deref() {
        Some(jump_id) => {
            let jump = config
                .hosts
                .iter()
                .find(|item| item.id == jump_id)
                .ok_or_else(|| format!("服务器 '{}' 关联的跳板机不存在", host.name))?;
            if !jump.enabled {
                return Err(format!(
                    "跳板机 '{}' 已禁用，请先启用后再打开终端",
                    jump.name
                ));
            }
            Some(jump)
        }
        None => None,
    };
    Ok((host, jump_host))
}

fn format_terminal_title(host: &Host) -> String {
    format!("SSH: {} ({}@{})", host.name, host.username, host.hostname)
}

#[cfg(windows)]
fn spawn_managed_windows_console(title: &str, prepared: &Command) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    const TERM_TITLE_ENV: &str = "SSH_FORWARD_TERM_TITLE";
    const TERM_CMDLINE_ENV: &str = "SSH_FORWARD_TERM_CMDLINE";
    const LAUNCH_SCRIPT: &str = "$Host.UI.RawUI.WindowTitle = $env:SSH_FORWARD_TERM_TITLE; \
$cmd = $env:SSH_FORWARD_TERM_CMDLINE; \
Remove-Item Env:SSH_FORWARD_TERM_TITLE, Env:SSH_FORWARD_TERM_CMDLINE -ErrorAction SilentlyContinue; \
$psi = New-Object System.Diagnostics.ProcessStartInfo 'ssh'; \
$psi.Arguments = $cmd; \
$psi.UseShellExecute = $false; \
$p = [System.Diagnostics.Process]::Start($psi); \
$p.WaitForExit(); \
if ($p.ExitCode -ne 0) { Write-Host ''; Write-Host \"[SSH 已退出，退出码: $($p.ExitCode)]\" -ForegroundColor Yellow; Read-Host '按回车键关闭窗口' | Out-Null }";

    let cmdline = format_windows_cmdline(
        &prepared
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
    );
    let mut ps = Command::new("powershell.exe");
    ps.args(["-NoLogo", "-NoProfile", "-Command", LAUNCH_SCRIPT]);
    for (key, value) in prepared.get_envs() {
        match value {
            Some(val) => {
                ps.env(key, val);
            }
            None => {
                ps.env_remove(key);
            }
        }
    }
    ps.env(TERM_TITLE_ENV, title)
        .env(TERM_CMDLINE_ENV, cmdline)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(drop)
        .map_err(|error| format!("启动系统终端失败：{error}"))
}

#[allow(dead_code)]
fn format_windows_cmdline(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_windows_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(dead_code)]
fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|ch| matches!(ch, ' ' | '\t' | '"')) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(windows)]
fn spawn_system_terminal(title: &str, ssh_args: &[String]) -> Result<&'static str, String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

    match Command::new("wt.exe")
        .args(["new-tab", "--title", title, "--", "ssh"])
        .args(ssh_args)
        .spawn()
    {
        Ok(_) => return Ok("Windows Terminal"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("启动 Windows Terminal 失败：{error}")),
    }

    Command::new("ssh")
        .args(ssh_args)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| "系统控制台")
        .map_err(|error| format!("启动系统终端失败（请确认系统已安装 OpenSSH 客户端）：{error}"))
}

#[cfg(target_os = "macos")]
fn spawn_system_terminal(_title: &str, ssh_args: &[String]) -> Result<&'static str, String> {
    let command_line = format_posix_ssh_command(ssh_args);
    let escaped = command_line.replace('\\', "\\\\").replace('"', "\\\"");
    let script =
        format!("tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell");
    Command::new("osascript")
        .args(["-e", &script])
        .spawn()
        .map(|_| "Terminal")
        .map_err(|error| format!("启动 macOS Terminal 失败：{error}"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_system_terminal(_title: &str, ssh_args: &[String]) -> Result<&'static str, String> {
    for (program, prefix, label) in [
        ("x-terminal-emulator", vec!["-e", "ssh"], "系统终端"),
        ("gnome-terminal", vec!["--", "ssh"], "GNOME Terminal"),
        ("konsole", vec!["-e", "ssh"], "Konsole"),
    ] {
        match Command::new(program).args(&prefix).args(ssh_args).spawn() {
            Ok(_) => return Ok(label),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("启动 {label} 失败：{error}")),
        }
    }
    Err("未找到可用的系统终端程序（已尝试 x-terminal-emulator / gnome-terminal / konsole）".into())
}

#[allow(dead_code)]
fn format_posix_ssh_command(ssh_args: &[String]) -> String {
    let mut parts = vec!["ssh".to_string()];
    parts.extend(ssh_args.iter().map(|arg| posix_single_quote(arg)));
    parts.join(" ")
}

#[allow(dead_code)]
fn posix_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_forward_config::Auth;

    fn sample_host(id: &str, name: &str, enabled: bool) -> Host {
        Host {
            id: id.into(),
            name: name.into(),
            hostname: "10.0.0.10".into(),
            port: 22,
            username: "ops".into(),
            auth: Auth::default(),
            jump_host_id: None,
            proxy_command: None,
            identities_only: None,
            certificate_file: None,
            compression: None,
            custom_options: vec![],
            enabled,
        }
    }

    #[test]
    fn rejects_disabled_or_missing_host_for_terminal() {
        let mut config = Config::default();
        config.hosts.push(sample_host("h1", "prod", false));
        let err = resolve_host_for_terminal(&config, "prod").unwrap_err();
        assert!(err.contains("已禁用"));
        let missing = resolve_host_for_terminal(&config, "unknown").unwrap_err();
        assert!(missing.contains("未找到"));
    }

    #[test]
    fn resolves_enabled_host_with_jump_and_formats_title() {
        let mut config = Config::default();
        config.hosts.push(sample_host("j1", "bastion", true));
        let mut target = sample_host("h1", "app", true);
        target.jump_host_id = Some("j1".into());
        config.hosts.push(target);

        let (host, jump) = resolve_host_for_terminal(&config, "app").unwrap();
        assert_eq!(host.name, "app");
        assert_eq!(jump.map(|item| item.name.as_str()), Some("bastion"));
        assert_eq!(format_terminal_title(host), "SSH: app (ops@10.0.0.10)");
    }

    #[test]
    fn managed_session_detects_password_and_jump_credentials() {
        let agent_host = sample_host("h1", "agent", true);
        assert!(!needs_managed_session(&agent_host, None));

        let mut password_host = sample_host("h2", "pwd", true);
        password_host.auth.kind = AuthType::Password;
        assert!(needs_managed_session(&password_host, None));

        let mut password_jump = sample_host("j1", "jump", true);
        password_jump.auth.kind = AuthType::Password;
        assert!(needs_managed_session(&agent_host, Some(&password_jump)));
    }

    #[test]
    fn posix_quoting_escapes_single_quotes_safely() {
        let quoted = format_posix_ssh_command(&["-i".into(), "/tmp/a'b/id_ed25519".into()]);
        assert_eq!(quoted, "ssh '-i' '/tmp/a'\\''b/id_ed25519'");
    }

    #[test]
    fn windows_cmdline_quotes_spaces_and_embedded_quotes_for_create_process() {
        let cmdline = format_windows_cmdline(&[
            "-o".into(),
            "ProxyCommand=\"C:\\path with spaces\\app.exe\" --ssh-forward-internal-proxy".into(),
            "user@10.0.0.1".into(),
        ]);
        assert_eq!(
            cmdline,
            "-o \"ProxyCommand=\\\"C:\\path with spaces\\app.exe\\\" --ssh-forward-internal-proxy\" user@10.0.0.1"
        );
    }
}
