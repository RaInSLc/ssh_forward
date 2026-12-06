# SSH Forward

SSH Forward 是一个 Windows 和 macOS 桌面端 SSH 端口转发工具，提供图形界面管理服务器和 Tunnel 配置。

## 许可证

本项目源码采用 [PolyForm Noncommercial License 1.0.0](https://polyformproject.org/licenses/noncommercial/1.0.0)，完整条款见 [LICENSE](LICENSE)。

- 允许个人学习、研究、实验、测试、业余项目及其他非商业用途。
- 禁止商业使用、商业分发、商业托管服务以及将本项目用于商业产品或商业服务。
- 需要商业使用或商业授权，请联系项目维护者另行取得书面许可。

PolyForm Noncommercial 是面向软件的源码可见非商业许可证，并非 OSI 严格定义的开源许可证；本项目明确选择“允许非商业使用、禁止商业使用”的许可范围。

## 下载

前往 [Releases](https://github.com/RaInSLc/ssh_forward/releases) 下载最新版本。

| 平台 | 安装版 | 便携版 |
| --- | --- | --- |
| Windows x64 | `.msi` 或 `-setup.exe` | `-x64-portable.zip` |
| macOS Intel | `.dmg` | `-macos-x64-portable.zip` |
| macOS Apple Silicon | `.dmg` | `-macos-aarch64-portable.zip` |

Windows 可任选 MSI 或 Setup EXE。便携版解压后即可运行；Apple Silicon 对应 M 系列芯片，Intel Mac 请下载 macOS x64 包。

## 快速开始

1. 启动 SSH Forward，点击“添加服务器”。
2. 填写服务器名称、地址、SSH 端口和用户名，选择认证方式后保存。
3. 点击“新建 Tunnel”，选择服务器并填写本地和远端地址、端口。
4. 保存后点击 Tunnel 卡片的“启动”。状态显示“运行中”即可使用本地端口。

例如，将本地 `127.0.0.1:12395` 转发到远端 `127.0.0.1:80` 后，访问：

```text
http://127.0.0.1:12395
```

## 三种转发模式

开启“高级设置”后可以选择以下模式：

| 模式 | OpenSSH 参数 | 用途 |
| --- | --- | --- |
| 本地端口转发 | `-L` | 通过 SSH 服务器访问远端内网服务 |
| SOCKS5 动态代理 | `-D` | 让应用通过服务器访问任意远端地址 |
| 远程反向转发 | `-R` | 将本机服务开放给远端服务器访问 |

远程反向转发中：

- 本地目标地址与端口是本机服务，例如 `127.0.0.1:3000`。
- 远程绑定地址与端口是服务器监听位置，例如 `0.0.0.0:8080`。
- 非回环远程绑定通常需要服务器启用 `GatewayPorts`。

## 本地构建

启动桌面开发模式：

```powershell
npm --prefix apps\desktop run dev
```

开发包装器会为每次启动随机分配本机端口，先启动 Vite，再让 Tauri 连接到实际端口；不会固定占用 `1420`。

前端静态构建：

```powershell
npm --prefix apps\desktop run build
```

生成可运行的本地 EXE：

```powershell
npm --prefix apps\desktop run build:exe
```

产物位于 `target\release\ssh-forward-desktop.exe`。该命令先构建前端，再以 `--features custom-protocol` 编译，确保 EXE 内嵌前端资源。

> 不要只运行 `cargo build --release -p ssh-forward-desktop`：缺少 `custom-protocol` 特性时 Tauri 会按开发模式加载 `devUrl`（当前为 `http://127.0.0.1:0`），窗口会显示 `ERR_UNSAFE_PORT`。如需手动构建，请使用 `cargo build --release -p ssh-forward-desktop --features custom-protocol`。

生成完整 MSI、NSIS 安装包和其他桌面 bundle：

```powershell
npm --prefix apps\desktop run build:app
```

`build:app` 使用 `--no-sign` 生成本地未签名 EXE/安装包，不需要发布签名私钥；正式签名发布由 GitHub Actions 使用仓库 Secret 完成。

发布前必须先在本地执行完整闸门：

```powershell
node scripts\preflight-release.mjs v0.1.28
```

该命令会完成版本、Schema、IPC、代码规模、Rust 格式/测试/Clippy、前端检查/测试/构建以及本地未签名 Tauri bundle 构建；全部通过后才允许创建 Release Tag。闸门使用项目内 `target\preflight-release` 独立构建目录，不会覆盖或锁定正在运行的正式 EXE。

## 服务器认证与安全

支持以下认证方式：

- SSH Agent：使用系统已加载的密钥。
- 私钥：填写本机私钥文件路径。
- 密码：仅 Windows 支持，使用 Windows DPAPI 加密保存。

应用使用与配置文件同目录的私有 `known_hosts`，不会读写用户主目录下的 `~/.ssh/known_hosts`。默认策略为首次连接自动登记、之后校验密钥变化；也可以选择仅接受已知主机或关闭校验。

建议本地地址使用 `127.0.0.1` 或 `localhost`，避免将转发服务暴露给局域网。关闭主机密钥校验会产生中间人攻击风险，请谨慎使用。

## 配置文件

- 便携版：默认在程序工作目录保存 `config.json`。
- Windows 安装版：保存到 `%APPDATA%\com.sshforward.desktop\config.json`。
- macOS：保存到系统应用数据目录。

配置文件包含服务器和 Tunnel 信息，请勿提交或分享。Windows 密码只能在保存该配置的同一用户和设备上解密；迁移设备后需要重新保存密码。

## 故障排查

启动失败时，Tunnel 卡片会显示错误信息；点击“查看诊断日志”可查看完整 OpenSSH 输出。

常见原因包括：

- 本地端口已被占用。
- 服务器地址或 SSH 端口不可达。
- 用户名、密码或私钥不正确。
- Host Key 发生变化。
- 远端服务不可访问。
- 远程反向转发的服务器端口已被占用，或服务器未允许端口转发。

## 命令行工具

项目同时提供命令行工具 `ssh-forward`，位于 `apps/cli`：

```bash
# 查看帮助
ssh-forward --help

# 查看服务器和 Tunnel
ssh-forward host list
ssh-forward tunnel list

# 添加服务器
ssh-forward host add my-server --host 192.168.1.100 --user root --port 22 --key ~/.ssh/id_rsa

# 添加本地转发
ssh-forward tunnel add web --host my-server --local 127.0.0.1:18888 --remote 127.0.0.1:80

# 添加 SOCKS5 动态代理
ssh-forward tunnel add socks --host my-server --type dynamic --local 127.0.0.1:1080

# 添加远程反向转发
ssh-forward tunnel add expose --host my-server --type remote --local 127.0.0.1:3000 --remote 0.0.0.0:8080

# 启动、查看和删除
ssh-forward start web
ssh-forward config show
ssh-forward tunnel remove web
```

`--type` 支持 `local`、`dynamic` 和 `remote`。在 `remote` 模式中，`--remote` 表示远端监听地址；在 `local` 模式中表示远端目标地址；`dynamic` 模式不需要 `--remote`。

## 系统要求

- Windows：系统 OpenSSH 和 WebView2 Runtime。现代 Windows 通常已包含 WebView2。
- macOS：系统自带 OpenSSH。

macOS 当前未进行 Apple Developer 签名和公证。首次打开如被系统拦截，请在“系统设置 - 隐私与安全性”中确认打开。

## 自动发布

推送 `v*` 格式的 Git Tag 会触发 GitHub Actions，在 Windows、macOS Intel 和 macOS Apple Silicon 上构建并发布安装版与便携版资产。

发布完成后可在 [Releases](https://github.com/RaInSLc/ssh_forward/releases) 下载。
