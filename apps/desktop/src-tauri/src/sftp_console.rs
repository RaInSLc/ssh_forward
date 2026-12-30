use super::Client;
use std::{env, io, path::PathBuf, process::Command};

#[cfg(windows)]
use std::{
    fs::File,
    io::{BufRead, Write},
};

pub(super) fn program(client: Client) -> Result<PathBuf, String> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    if let Some(root) = env::var_os("SystemRoot") {
        dirs.push(PathBuf::from(root).join("System32").join("OpenSSH"));
    }
    #[cfg(unix)]
    dirs.push(PathBuf::from("/usr/bin"));
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path));
    }
    let name = format!(
        "{}{}",
        client.label().to_ascii_lowercase(),
        env::consts::EXE_SUFFIX
    );
    dirs.into_iter()
        .filter(|p| p.is_absolute())
        .map(|p| p.join(&name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            format!(
                "未找到系统 {} 客户端，请先安装 OpenSSH 客户端",
                client.label()
            )
        })
}

// Start the helper before the Tauri single-instance dispatch. The user can
// close the main window without terminating an independent session.
#[cfg(windows)]
pub(super) fn open(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe)
        .args(args)
        .env("SSH_FORWARD_SFTP_CONSOLE", "1")
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(drop)
        .map_err(|e| format!("打开系统控制台失败（{e}）"))
}

#[cfg(target_os = "macos")]
pub(super) fn open(args: &[&str]) -> Result<(), String> {
    // Pass every argument as data to a fixed script, including paths with
    // quotes, spaces or shell metacharacters. Credentials never enter Terminal.
    const SCRIPT: &str = r#"on run argv
        set cmd to ""
        repeat with itemValue in argv
            set cmd to cmd & " " & quoted form of (itemValue as text)
        end repeat
        tell application "Terminal"
            activate
            do script cmd
        end tell
    end run"#;
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT, "--"])
        .arg(env::current_exe().map_err(|e| e.to_string())?)
        .args(args)
        .status()
        .map_err(|e| format!("打开系统终端失败（{e}）"))?;
    if status.success() {
        Ok(())
    } else {
        Err("无法打开命令行，请确认已允许控制 macOS 终端".into())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn open(args: &[&str]) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    for (program, sep) in [
        ("x-terminal-emulator", "-e"),
        ("gnome-terminal", "--"),
        ("konsole", "-e"),
    ] {
        match Command::new(program).arg(sep).arg(&exe).args(args).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("启动系统终端失败（{e}）")),
        }
    }
    Err("未找到可用的系统终端".into())
}

pub(super) struct Terminal {
    pub(super) client: Client,
    #[cfg(windows)]
    console: Option<(File, File)>,
}

impl Terminal {
    pub(super) fn attach(client: Client) -> io::Result<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                AllocConsole, SetConsoleCP, SetConsoleOutputCP, SetConsoleTitleW,
            };
            if env::var("SSH_FORWARD_SFTP_CONSOLE").as_deref() != Ok("1") {
                return Ok(Self {
                    client,
                    console: None,
                });
            }
            // A release GUI executable doesn't automatically inherit a console.
            // A debug executable can already have a fresh one from CreateProcess.
            if File::open("CONIN$").is_err() && unsafe { AllocConsole() } == 0 {
                return Err(io::Error::last_os_error());
            }
            let title: Vec<u16> = format!("SSH Forward · {}\0", client.label())
                .encode_utf16()
                .collect();
            unsafe {
                SetConsoleTitleW(title.as_ptr());
                SetConsoleCP(65001);
                SetConsoleOutputCP(65001);
            }
            let input = File::open("CONIN$")?;
            let output = File::options().write(true).open("CONOUT$")?;
            Ok(Self {
                client,
                console: Some((input, output)),
            })
        }
        #[cfg(not(windows))]
        Ok(Self { client })
    }

    pub(super) fn configure(&self, command: &mut Command) -> io::Result<()> {
        #[cfg(windows)]
        if let Some((input, output)) = &self.console {
            let mut screen = output;
            let hint = match self.client {
                Client::Ssh => "SSH · 登录后可执行远程命令，输入 exit 退出。",
                Client::Sftp => {
                    "SFTP · lpwd 查看本地目录，lcd 切换目录，get 下载，put 上传，bye 退出。"
                }
            };
            writeln!(screen, "{hint}")?;
            command
                .stdin(input.try_clone()?)
                .stdout(output.try_clone()?)
                .stderr(output.try_clone()?);
        }
        if command.get_current_dir().is_none()
            && let Some(home) = env::home_dir().filter(|p| p.is_absolute() && p.is_dir())
        {
            command.current_dir(home);
        }
        command.env_remove("SSH_FORWARD_SFTP_CONSOLE");
        Ok(())
    }

    pub(super) fn failure(&mut self, error: &str) {
        #[cfg(windows)]
        if let Some((input, output)) = self.console.as_mut() {
            let _ = writeln!(output, "\n{error}\n按回车键关闭窗口。");
            let _ = io::BufReader::new(input).read_line(&mut String::new());
            return;
        }
        eprintln!("{error}");
    }
}
