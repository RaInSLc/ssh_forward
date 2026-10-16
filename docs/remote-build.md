# 本地与远程打包操作手册

## 本次环境结论（2026-09-26）

指定主机已通过 SSH 连通，为 Ubuntu 22.04 x86_64，6 核、约 8 GiB 内存。初检磁盘剩余约 8.6 GiB，后续检查显示约 36 GiB 空闲；该容量变化不是本任务执行的操作。
已完成 WebKit/GTK 等系统依赖、Node 22.22.2、Rust 1.98.1、rustfmt 和 Clippy 安装。
**远程 Linux 构建与自动取回已实测通过**：构建 ID `v0-1-22-validation`，Rust 66 项测试、前端 31 项测试通过，生成 `.deb` 并取回校验 SHA256；单独 fetch 也已验证。
本地产物：`target/remote-build/v0-1-22-validation/SSH Forward_0.1.22_amd64.deb`。

该主机可以承担 Linux `.deb` 打包与测试。本地使用的 Windows `.exe/.msi` 需要 Windows 构建环境。
如需把 Windows 打包也迁走，可在该主机扩容后配置 Windows 虚拟机（检测到 `/dev/kvm`），安装 Visual Studio Build Tools 的 C++ 桌面组件、Windows SDK、WebView2、Node 22.22.2+、Rust MSVC 与 OpenSSH，再在虚拟机中执行下述 Windows 命令。
Windows 虚拟机、Windows 镜像与许可尚未配置，部署前需另外规划磁盘与内存。

## 远程初始化

新建环境需至少 15 GiB 空闲（建议 25 GiB 以上），并可访问依赖下载服务。
在本机 SSH 配置中添加别名 `build-linux`，指定目标主机和账号。脚本不保存密码，使用 SSH 密钥或终端交互认证。

```powershell
python scripts/remote-build.py setup --host build-linux
```

初始化先检查 DNS 和磁盘，再通过 sudo 安装系统依赖，Node 安装到专用目录，Rust 安装到当前用户目录。
sudo 密码仅在终端提示时输入。脚本默认使用 Node 22.22.2，下载 Node 后验证 SHA256。
如镜像站返回 403，可在远程使用 `APT_OFFICIAL_SOURCE=1 bash ~/ssh-forward-build/scripts/remote-linux-setup.sh`，仅此次 apt 命令使用专用官方 HTTPS 源文件，不覆盖系统源配置。本次已通过该方式完成系统依赖安装。

## 下载代理

上传脚本会把当前进程的 `http_proxy`、`https_proxy` 转交远程 setup/build。代理地址通过环境变量设置，不固化到仓库。PowerShell 示例（替换占位值为已提供的代理）：

```powershell
$env:http_proxy = 'http://<代理主机>:<端口>'
$env:https_proxy = $env:http_proxy
```

远程 Bash 可使用 `export http_proxy=... https_proxy=...`。本次 Node、Rust 和构建依赖下载已使用用户提供的代理。

## 上传、打包与自动取回

在仓库根目录运行：

```powershell
python scripts/remote-build.py build --host build-linux
```

上传当前工作树中的正式源码（包含未提交修改），仅允许 `apps/`、`crates/`、`scripts/` 及根 Cargo/更新日志文件。
不上传根运行配置、`.git`、报告、`node_modules` 或本地 target 缓存。
每次创建时间戳加随机后缀的独立构建目录，缓存保留在远程 `~/ssh-forward-build/target`；默认 Cargo 并发为 2，降低资源压力。
显式指定的构建 ID 也必须未被使用：远程原子创建目录，重复 ID 立即失败，避免覆盖正在编译的源码或混入旧文件。失败后重新 build 请使用新 ID；已有产物用 fetch 取回。
运行版本/IPC 检查、Rust 格式/Clippy/测试、前端检查/测试/构建，随后生成 `.deb`。
产物位于远程 `~/ssh-forward-build/artifacts/<构建ID>/`，先下载到本地临时目录，流式验证 SHA256 和完整清单后，交付到 `target/remote-build/<构建ID>/verified-<唯一后缀>/`。下载或校验失败会清理临时文件，之前已验证的包保持可用；每次取回输出实际交付路径。
本流程不会发布 GitHub Release。SSH 中断时远程命令不保证继续，可重新运行 build；若产物已完成则单独取回。

```powershell
python scripts/remote-build.py fetch --host build-linux --run-id <构建ID>
```

## 本地 Windows 打包

在仓库根目录运行发布自检：

```powershell
node scripts/check-version.mjs
cargo fmt --all -- --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
npm --prefix apps\desktop run check
npm --prefix apps\desktop test
npm --prefix apps\desktop run build
```

全部通过后，在 `apps/desktop` 目录运行：

```powershell
npm ci
npx --no-install tauri build --bundles nsis msi
```

安装包位于根目录 `target/release/bundle/nsis/` 与 `target/release/bundle/msi/`；可直接运行的程序是 `target/release/ssh-forward-desktop.exe`。
先退出旧客户端，再运行新安装包。应用标识保持一致，安装后使用原应用配置目录。
每次新版本必须同步 Cargo.toml、桌面 package.json、tauri.conf.json、CHANGELOG.md 以及锁文件版本。

## 清理与故障定位

- DNS 失败：修复主机网络后重跑 setup，不要把下载失败当成环境已搭建。
- 磁盘不足：扩容或清理确认不再需要的旧构建目录；保留 target 缓存可加速后续打包。
- 认证失败：先单独确认 `ssh build-linux` 可用；不要把密码写入命令或仓库。
- SHA256 不一致：不要使用该产物，重新 fetch。
- `~/ssh-forward-build/runs/<旧ID>`、`artifacts/<旧ID>` 和本地 `target/remote-build/<旧ID>` 可在确认不再使用后清理。
