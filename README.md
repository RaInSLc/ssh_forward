# SSH Forward

SSH Forward 是一款面向 Windows 与 macOS 的桌面端 SSH 端口转发与隧道管理工具，提供直观的图形界面用于集中管理服务器、端口转发规则、跳板链路及实时连接状态。

## 核心功能

- **三种转发模式**
  - **本地端口转发（`-L`）**：将远端内网服务安全映射到本地端口。
  - **SOCKS5 动态代理（`-D`）**：在本地提供 SOCKS5 代理入口，通过 SSH 服务器访问任意远端地址。
  - **远程反向转发（`-R`）**：将本地服务端口暴露给远端服务器访问。
- **多跳跳板机链路**
  - 支持为目标服务器指定前置跳板机，实现经跳板机访问内网目标服务，跳板机与目标机支持各自独立的地址、端口与认证配置。
- **批量控制与高效管理**
  - 支持按服务器分组、多选并发批量启动/停止、常用转发优先排序、关键词搜索过滤。
  - 支持一键复制访问地址、一键在浏览器中打开目标服务，以及快速创建隧道副本。
- **连接总览与实时监控**
  - 实时展示运行中隧道的业务 TCP 连接数、SSH 传输流量、实时速率趋势（近 60 秒）与 RTT/重传等连接明细。
  - 按“运行中 / 有连接 / 需关注 / 全部”快速筛选，异常状态、重连中或配置差异自动高亮提示。
- **一键系统终端与诊断排查**
  - 支持从服务器列表一键打开系统终端直连目标主机。
  - 支持连通性测试、端口占用检测及实时诊断日志查看，快速定位连接或转发失败原因。
- **安全认证与主机指纹校验**
  - 支持 **SSH Agent**、**私钥文件** 与 **密码**（Windows 下使用系统 DPAPI 加密存储）认证方式，内置**密钥登录向导**可一键生成、部署公钥并验证免密登录。
  - 支持从本地 `~/.ssh/config` 导入服务器配置。
  - 使用应用独立的私有 `known_hosts` 文件，支持首次连接自动登记（TOFU）、严格已知主机校验等策略，并可查看当前信任指纹记录。
- **稳定保活与桌面集成**
  - 支持断线自动重连、TCP 保活、系统托盘驻留、开机自启与配置切换自启授权确认。
  - 支持配置导入/导出（自动脱敏敏感凭据），支持应用内检查 GitHub Releases 最新版本并一键更新重启。

## 下载与系统要求

前往 [Releases](https://github.com/RaInSLc/ssh_forward/releases) 下载对应平台版本：

| 平台 | 安装版 | 便携版 |
| --- | --- | --- |
| Windows x64 | `.msi` / `-setup.exe` | `-x64-portable.zip` |
| macOS Intel | `.dmg` | `-macos-x64-portable.zip` |
| macOS Apple Silicon | `.dmg` | `-macos-aarch64-portable.zip` |

- **Windows**：需系统自带 OpenSSH 与 WebView2 Runtime（Windows 10/11 通常已内置）；便携版解压后请保留同目录 `WebView2Loader.dll`。
- **macOS**：使用系统自带 OpenSSH；当前包未进行 Apple Developer 公证，首次运行若被系统拦截请在“系统设置 → 隐私与安全性”中允许打开。

## 快速开始

1. 启动应用，点击 **添加服务器**，填写地址、SSH 端口、用户名与认证方式后保存。
2. 点击 **新建 Tunnel / 代理**，选择目标服务器，选择转发模式并填写本地与远端地址端口。
3. 在转发控制台中点击 **启动**，状态变为 **运行中** 后即可通过 **打开浏览器** 或 **复制地址** 访问服务。

## 本地开发与构建

```powershell
# 启动桌面端开发模式
npm --prefix apps\desktop run dev

# 构建前端静态资源
npm --prefix apps\desktop run build

# 编译可运行的本地 EXE（内嵌前端资源）
npm --prefix apps\desktop run build:exe

# 构建完整桌面端安装包（未签名）
npm --prefix apps\desktop run build:app
```

> 推送 `v*` 格式的 Git Tag 后，GitHub Actions 会自动在 Windows 与 macOS 双平台构建并发布 Release 资产。

## 许可证

本项目源码采用 [PolyForm Noncommercial License 1.0.0](https://polyformproject.org/licenses/noncommercial/1.0.0)，完整条款见 [LICENSE](LICENSE)。允许个人学习、研究、测试及非商业用途，禁止任何商业使用或商业分发。
