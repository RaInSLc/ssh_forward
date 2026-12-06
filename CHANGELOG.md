# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased] - 2026-12-01

### Added
- **本地转发浏览器访问路径 / 安全码（2026-12-02 16:12:45 +08:00）**：本地转发新增可选 `browser_path` 字段，表单可填写并预览最终打开地址；支持相对路径、查询串，或直接粘贴完整 `http(s)://` URL，主机与端口始终替换为本地监听地址。手动“打开浏览器”和启动后自动打开共用同一地址；同步更新配置模型、Schema、CLI `tunnel add --browser-path`、前端类型/表单/测试。旧配置缺少该字段时保持原有行为。

### Fixed
- **全面体检缺陷修复与防御性加固（2026-12-06）**：
  - 修复 `TunnelFormModal` 在非回环监听地址下把合法 `browser_path` 误报为格式无效的问题，并修正自定义 OpenSSH 选项 placeholder（由受管禁止项改为 `AddressFamily=inet`）。
  - 修复保存 `remote` 反向转发时未清空 `auto_open_browser` 的问题，并在桌面后端 `open_in_browser` 中强制校验仅允许 `TunnelType::Local` 打开浏览器。
  - 对齐 Rust 与前端 `parse_browser_access` 对路径前导 `//` 的校验时机，统一拦截 `http://host:80//path` 等异常路径。
  - 校验 `fetchAvailablePort` 返回值并补全测试 mock，消除前端 `App.grouping.test.tsx` 中的 React 受控/非受控组件切换警告。
  - 禁止主机 `hostname`/`username` 以 `-` 开头或包含空白/控制字符，并在 `ssh` 与 `ssh-keyscan` 命令参数目标前补充 `--` 选项终结符。
  - 收敛 `set_config_path` 的自动启动初始化入口（由 `auto_start_epoch` 统一驱动），收窄 `release.yml` 顶层权限至 `contents: read`（`contents: write` 下沉至 `release` 作业），将 `runtime_support.rs` 统一为 LF 换行符，并在 `.gitignore` 补充忽略 `.workbuddy/`。
- **release EXE 回退 devUrl（2026-12-02 16:36:38 +08:00）**：直接用 `cargo build --release -p ssh-forward-desktop` 构建时未启用 Tauri `custom-protocol` 特性，程序按开发模式加载 `devUrl`（`http://127.0.0.1:0`），窗口显示 `ERR_UNSAFE_PORT`。桌面 crate 新增 `custom-protocol` 特性映射，`build.rs` 在 release 未启用该特性时输出警告，并新增 `npm --prefix apps\desktop run build:exe` 一键构建入口；README 更正构建命令。

### Changed
- **许可证调整**：项目采用 PolyForm Noncommercial License 1.0.0，允许非商业使用并禁止商业使用；同步 Rust workspace、桌面端 package、README 和根目录 `LICENSE`。
- **仓库开源设置**：GitHub 仓库可见性调整为公开；完整 Git 历史仍需遵守许可证和现有敏感信息管理约束。
- **CI 发布矩阵修复**：将已停止支持的 `macos-14` ARM64 runner 标签更新为当前可用的 `macos-15`，恢复 Apple Silicon CI 与 Release 打包任务。
- **本地 Tauri 构建修复**：声明 `apps/desktop/dist` 的 Cargo 重建触发条件，并增加 `build:app` 完整桌面打包入口，避免纯 Cargo 编译复用旧前端资源后回退到 localhost 开发地址。
- **本地签名体验**：`build:app` 默认使用 `tauri build --no-sign`，本地无需发布私钥即可完成未签名桌面安装包构建。
- **本地开发端口**：开发包装器每次随机选择本机端口并将实际地址传给 Tauri，移除固定 `1420` 端口占用。
- **发布前本地闸门**：增加 `scripts/preflight-release.mjs`，要求本地完整验证和未签名 bundle 构建通过后再创建 Release Tag。

## [0.1.28] - 2026-12-01

### Fixed
- **随机开发端口**：Vite/Tauri 开发模式不再固定占用 `1420`，每次启动先由操作系统分配非零随机端口，再动态注入 Tauri。
- **发布前置验证**：增加统一本地发布闸门，未完成完整测试和本地可运行 bundle 构建时不得创建发布 Tag。

### Changed
- **开发启动入口**：`npm --prefix apps\desktop run dev` 现在使用动态端口包装器；`dev:vite` 保留纯 Vite 随机端口启动方式。

## [0.1.27] - 2026-12-01

### Fixed
- **本地 Tauri 构建资源刷新**：Cargo build script 显式监听 `apps/desktop/dist`，前端重新构建后不会继续复用旧的 Tauri 内嵌资源，避免生成的 EXE 错误访问 `http://localhost:1420`。

### Changed
- **本地桌面构建入口**：增加 `npm --prefix apps\desktop run build:app`，使用未签名模式生成本地 EXE、MSI 和 NSIS 安装包；正式发布仍由 CI 负责签名。
- **CI Action 依赖更新**：升级 checkout、setup-node、cache、artifact 和 GitHub Release Actions 到当前主版本，减少 Node.js 20 弃用警告并提升发布流水线维护性。

## [0.1.26] - 2026-11-04

### Fixed
- **宽窗口滚动条悬空**：`.workspace` 不再自身限宽 1200px 居中，改为占满右侧列宽作为滚动容器（滚动条贴窗口右缘），内容限宽居中下沉到直接子元素（页头、操作提示、批量工具栏、隧道容器）。修复宽窗口下垂直滚动条漂浮在页面中部、与窗口右缘之间出现大片空白的问题。
- **滚动条槽位稳定**：`.workspace` 增加 `scrollbar-gutter: stable`，内容增减导致滚动条出现/消失时布局不再抖动。
- **操作提示居中兼容**：`.operation-notice` 的 `margin` 简写改为 `margin-block`，避免覆盖水平居中规则。
- **密钥工具测试时序脆弱修复**：`inherited_pipes_do_not_extend_local_or_ssh_deadlines` 中占住管道的子进程休眠时长由 4s 拉长至 15s、耗时断言上限由 3s 放宽至 7s，消除全量并行测试负载下「进程启动延迟」与「Deadline 被管道延长（≈4s）」无法区分导致的偶发失败。

### Improved
- **全项目健壮性增强（2026-12-01 16:13:37 +08:00）**：统一 Rust、Tauri 和桌面端对带方括号 IPv6、本机回环及 IPv4/IPv6 通配绑定地址的判断；修复密钥向导和 Host Key 预取的 IPv6 SSH 目标格式；Unix 密钥工具超时时回收进程组，避免后代进程继续持有管道；使配置 Schema 的 SSH 保活零值约束与实际实现一致，并在设置保存后恢复正常同步状态。范围包括 `crates/ssh-forward-config`、`crates/ssh-forward-ssh`、`apps/desktop/src-tauri`、`apps/desktop/src` 和 `schemas/config-v2.schema.json`。
- **回归验证**：本地 Windows 全量 `cargo test --workspace` 通过（58 个桌面端测试）；前端测试通过（11 个测试文件、88 个用例），并通过 TypeScript 检查、格式化、workspace Clippy、生产构建、版本/Schema/IPC/代码行数检查。

## [0.1.25] - 2026-10-23

### Fixed
- **桌面交互闭环**：Tunnel 表单提供明确的确认、取消按钮，Enter 辅助提交；修复主按钮白底白字、可选字段被强制填写、窄窗口覆盖视图选择、复制副本隐式切换全局模式、操作反馈不可见以及密钥向导忙碌时关闭导致卡住的问题。
- **多个转发异常合并提示**：同批掉线改为一个汇总弹窗，显示受影响数量、逐项错误和诊断入口；后续轮询合并新增异常并移除恢复项，一次关闭整批提示。

## [0.1.24] - 2026-10-18

### Changed
- **完整桌面端 UI 样式统一**：统一批量工具栏、弹窗表单和操作按钮的尺寸、边框、圆角、禁用、悬停、焦点及暗色主题表现，避免原生浏览器默认样式混入界面。
- **布局与响应式优化**：改进服务器列表溢出、Tunnel 路由换行、卡片操作区、分组头和窄窗口布局，增强 900px、720px 与 560px 窗口下的可用性。

### Internal
- 新增桌面端全量 UI 审查与 CI/CD 防踩坑本地 Skill，要求检查同类控件、跨平台构建、产物、签名和项目内输出路径。

## [0.1.23] - 2026-10-16

### Added
- **断线自动重连与监督线程**：新增后台监督线程（`supervisor`）每 250ms 轮询隧道进程存活状态，进程异常退出后按隧道级「自动重连」开关调度重试。重试采用指数退避（1/2/4/8/16/30 秒）+ 按隧道 id 的固定抖动，连续失败达到阈值（8 次）后进入「已暂停」状态并要求手动重试；连接稳定 30 秒后失败计数清零。错误被细分为永久（认证失败、Host Key 变更、远端绑定失败、端口占用等）与瞬时两类，永久错误立即暂停不再空转。
- **统一异常弹窗**：隧道进入「重连等待/已暂停」状态时，前端按错误类别弹出统一告警弹窗，分为「对端服务丢失 / SSH 无法连接 / 网络异常」三类，各自给出处置建议，并可直接跳转该隧道的诊断日志。弹窗按「隧道 + 类别 + 故障阶段」去重，同一次故障过程不会因重试倒计时或错误措辞变化反复弹出，恢复运行后再次故障会重新提示。
- **命令行支持创建三类 Tunnel**：`tunnel add` 新增 `--type <local|dynamic|remote>`（默认 `local`）。此前该子命令硬编码为本地转发，命令行无法创建 SOCKS5 代理与反向穿透隧道，只能启动配置文件中已存在的条目。`--remote` 在 `dynamic` 下不再必需，在 `remote` 模式下表示远端监听端；缺失时错误提示会按模式说明该填哪一侧。`tunnel list` 的 REMOTE 列后新增该列实际含义标注，避免 `remote` 字段语义反转造成的误读。
- **README 补齐三种转发模式说明**：新增模式对照表与「远程反向转发（-R）」专节，写明该模式下本地/远端字段的真实含义（与本地转发相反）、远端 `sshd` 侧 `GatewayPorts` 前提与常见失败原因。此前用户文档只描述了本地转发。

### Fixed
- **反向转发远端绑定失败不再空转重试**：`remote port forwarding failed` 此前被归为瞬时错误，会走完 8 次指数退避（约 61 秒）才暂停，而这类失败（远端端口被占用、`GatewayPorts` 未开启、`AllowTcpForwarding no`）重试结果完全相同。现归为永久错误，立即暂停并提示手动重试。
- **反向转发就绪判定重构**：原实现对 `Remote` 分支复用「本地是否可连接」的探测变量（该分支恒为 `false`），超时文案写的却是「未在就绪窗口内监听 <本地地址>」，对反向转发具有误导性。现 `Remote` 走独立分支：OpenSSH 恒定携带 `ExitOnForwardFailure=yes`，远端绑定失败时进程必然退出（见 `ssh.c` 的 `ssh_confirm_remote_forward`），因此「进程仍存活至宽限窗口结束」即为绑定成功的确定结论。

### Internal
- **代码文件按职责拆分**：桌面端 `main.rs`（约 1500 行）与前端 `App.tsx`（约 2000 行）等超大文件按职责拆分为 `runtime`/`runtime_support`/`supervisor`/`retry`/`orchestration`/`commands`/`diagnostics`/`key_provisioning` 等模块，所有代码文件不超过 500 行。
- **新增 `scripts/check-code-size.mjs`**：扫描仓库内手工维护的代码文件，超 500 行即失败，接入 CI 静态一致性检查，防止超大文件回归。
- **新增 `scripts/check-release-tag.mjs` 与 `scripts/check-schema.mjs`**：发布时校验 tag 与三处版本号、CHANGELOG 标题一致，并校验配置 JSON Schema 与源码定义同步。

## [0.1.21] - 2026-09-19

### Fixed
- **修复窗口不可见时仍在空转的 1.5 秒轮询**：主界面的快照轮询此前无条件执行，窗口最小化或切到其它应用后照旧运行。每次轮询都会让后端读一次配置文件、反序列化、逐条探测隧道进程，再把完整配置经 IPC 送回并触发整棵组件树重渲染——即使用户只是把窗口开着不动，也是约 **2400 次/小时** 的磁盘读取。现在窗口不可见时跳过周期触发（不影响操作后主动发起的刷新），并在重新可见时立即补一次，无需等待下一个周期。
- **修复非 Windows 平台会生成一个 `ssh` 无法执行的 askpass 脚本**：密码认证的辅助脚本此前没有任何平台隔离，在 macOS/Linux 上会写出一个 `@echo off` + `powershell.exe` 的 `.cmd`，而那里的 `ssh` 需要可执行脚本加 shebang，结果是脚本被创建、`ssh` 拿不到密码、用户只看到一句含义不明的连接失败。该路径此前被上层（非 Windows 不提供密码选项）拦截而不可达，属于「依赖上层拦截来避免的下层缺陷」。现在脚本生成与调用点都按平台隔离，非 Windows 分支返回明确错误，不再留下跑不通的脚本。

### Internal
- **新增 `scripts/check-ipc-contract.mjs`（零依赖）**：校验前端与 Rust 之间的 IPC 契约。前端以字符串命令名调用 Tauri，与 `generate_handler!` 之间没有任何编译期约束——重命名一个命令，Rust 编译通过、`tsc --noEmit` 也通过，只在运行时以「命令不存在」暴露。脚本做双向差集检查（已注册但前端零引用 = 死命令；前端引用但未注册 = 拼写错误或已删除），并检查豁免表是否过期。已接入 CI 的静态检查作业（原「版本号一致性」作业更名为「静态一致性检查」）。
- 后端测试 66 → 67 项（新增 askpass 平台分叉用例），前端测试 26 → 28 项（新增 2 项窗口可见性轮询用例）。
- 手写 TS 契约补齐缺失字段：`Tunnel` 增加 `auto_start` / `auto_reconnect`，`Host.auth` 增加 `credential_id` / `encrypted_password`——此前类型描述与线格式不符，而 `tsc` 不会发现。
- `set_config_path` 与 `validate_config` 仍然注册但前端零引用，现已在契约脚本的豁免表中逐条登记原因（前者缺「选择配置文件」入口，后者缺「校验配置」入口）。**接线还是删除属产品决策**，豁免表的作用是让每一条不可达命令都是已知且有意为之，而不是悄悄累积。

## [0.1.20] - 2026-09-19

### Fixed
- **修复隧道诊断日志无上限增长**：日志写入此前没有任何容量控制，长时间运行的隧道（反复重连、keepalive 超时刷屏）会让文件持续膨胀，且删除隧道后文件永久残留，查看诊断时还会把整个文件读进内存。现在写入端在超过 2 MiB 时轮转一次（当前文件改名为 `.log.1`，只保留一代），删除隧道时一并清理当前与轮转后的日志，读取端改为从文件尾部按窗口读取、不足 200 行时才扩张窗口，不再整文件载入。
- **修复界面可能被过期的轮询响应回退**：快照轮询既被定时器触发也被每次操作等待，两次调用可以重叠，而响应没有序号校验。先发出的慢响应后到达时，会用较旧的数据覆盖较新的数据（例如刚创建完主机，列表却短暂回退到创建前的状态）。现在每次请求带单调递增序号，落地前比较并丢弃过期响应；过期请求的失败也不再弹出错误提示。
- **修复命令行启动的隧道污染用户 `~/.ssh/known_hosts`**：桌面端在 0.1.17 已改用应用私有 `known_hosts`，但命令行端（`ssh-forward start`）一直传空的启动选项，于是 OpenSSH 退回默认行为，把应用自己的信任记录写进**用户主目录的 `~/.ssh/known_hosts`**，同时完全不产生诊断日志。现在两端共用 core 的同一套路径推导（`RuntimePaths`），命令行启动的隧道改为写入与配置文件同级的 `known_hosts` 与 `logs/tunnel-<隧道 id>.log`，并在启动后打印日志路径。

### Changed
- **打开系统默认浏览器不再经过命令行解析**：此前用 `cmd /C start` 打开本地转发地址，`cmd.exe` 有自己的解析规则，Rust 的标准参数引号机制对它不完全生效，安全性只能依赖调用点的绑定地址白名单。现在改用 `ShellExecuteW`，从根上消除了命令行解析层，并新增 URL scheme 白名单（仅 `http` / `https`）。
- 诊断日志新增轮转文件 `logs/tunnel-<隧道 id>.log.1`，单个隧道的日志磁盘占用上界为 4 MiB。

### Internal
- 后端测试 38 → 66 项（config 9 + core 15 + ssh 17 + desktop 23 + cli 2；新增日志轮转、尺寸上界、重启后计数、清理、尾部窗口读取、多字节字符边界、URL scheme 白名单、运行期路径推导与命令行启动选项等用例），前端测试 24 → 26 项（新增 2 项轮询乱序响应用例）。
- **运行期路径推导下沉到 `ssh-forward-core`**（新增 `runtime` 模块）：`known_hosts` 与隧道日志路径此前由每个壳层各自实现，命令行端因此漏传。现在统一由 `RuntimePaths::for_tunnel` 推导、`RuntimePaths::options` 组装启动选项，壳层结构上无法再遗漏。
- `windows-sys` 新增 `Win32_UI_Shell` 与 `Win32_UI_WindowsAndMessaging` feature。

## [0.1.19] - 2026-09-17

### Fixed
- **修复设置面板的未保存输入被轮询还原**：主界面每 1.5 秒拉取一次快照，此前会无条件用后端值覆盖设置表单，导致用户在「全局网络与保活设置」中的编辑在保存前被静默还原（例如正把心跳探针周期从 15 改成 99，一秒后自己变回 15）。现在表单引入编辑态标记：用户一旦输入，轮询便不再覆盖；保存成功、放弃关闭或重新打开面板时恢复跟随后端。
- **修复隧道状态可能永久停留在「已停止」**：快照命令在探测隧道进程后会把整张状态表**整体写回**，覆盖同一时刻 `start_tunnel` 写入的 `starting` / `running`；而运行中的隧道不会在后续轮询里被重新写回，于是界面回退为「已停止」且无法自愈。现在只写回本次探测真正产生变化的条目，其余条目一律不动。
- **修复隧道诊断日志可能互相覆盖**：日志文件名此前由隧道名归一化生成（非字母数字字符一律替换为 `_`），`web api`、`web:api` 与 `web_api` 会落到同一个 `tunnel-web_api.log`，不同隧道的日志互相覆盖。现在改用隧道 `id`（UUID）命名，天然唯一。

### Changed
- 诊断日志文件名由 `logs/tunnel-<隧道名>.log` 变更为 `logs/tunnel-<隧道 id>.log`。旧文件不会被自动删除，如需清理可手动删除 `logs/` 目录；日志内容首行仍记录隧道名，便于辨认。

### Internal
- 隧道进程探测逻辑抽出 `ForwardProbe` 接口，使状态回收逻辑（上述第二项修复）可以在**不启动真实 OpenSSH 进程**的前提下被单元测试覆盖——此前该逻辑直接依赖 `OpenSshForward`，而构造它必须真的拉起一个 `ssh` 子进程。
- 后端测试 29 → 38 项，前端测试 21 → 24 项（新增 3 项轮询时序用例，覆盖「编辑中不被还原」「未编辑仍跟随后端」「放弃编辑后回到后端值」）。

## [0.1.18] - 2026-09-17

### Added
- **转发列表按服务器分组**：转发控制台此前把多台服务器的转发平铺在一起，条目一多就难以辨认归属。现在按所属服务器归类，组头显示服务器名、`用户名@主机:端口`、转发条数与运行中条数，点击组头可折叠/展开（`aria-expanded` 同步）。头部新增「分组」开关，默认开启，状态持久化；关闭后退化为原有的平铺列表。
- **「创建副本」**：新增以现有转发为模板创建新条目的入口（卡片视图为「创建副本」，表格视图为「副本」）。副本会完整保留转发类型、本地/远端端点、`GatewayPorts`、自定义 `-o` 参数与「启动后自动打开浏览器」等全部字段，并以**新建**方式打开表单，不会覆盖原条目。副本名自动去重：`web-副本`、`web-副本2`、`web-副本3`……
  - 副本是**保真**的：转发列表并不按类型过滤，基础模式下同样会显示反向/动态隧道，而基础模式的保存路径会把转发类型回退为本地转发、并丢弃 `GatewayPorts` 与自定义 `-o`。因此当源条目用到其中任何一项时，副本会自动打开高级模式，避免副本被静默降级。

### Changed
- **端口冲突不再静默**：转发表单在本地端口与既有条目重复时给出显式警告（副本会原样复制端口，尤其容易撞上）。此前要等到点「启动」才会失败，且提示不指向真正原因。
- **表格视图列宽调整**：操作列 26% → 34%、转发链路 40% → 32%，以容纳新增的「副本」按钮（该按钮容器为 `nowrap`，不加宽会挤压）。

### Notes
- 分组状态存于浏览器本地存储键 `ssh-forward-group-by-host`：**默认开启**（键不存在即视为开启），仅在用户显式关闭时写入 `"false"`。折叠状态不持久化，避免下次启动时「内容不见了」的困惑。
- 副本的端口与原条目相同，因此**两者无法同时启动**——这一点由表单内的冲突警告显式告知，而非静默处理。

## [0.1.17] - 2026-09-17

### Fixed
- **修复基础模式保存会静默清空高级配置**：此前在基础模式下编辑服务器时，跳板机、`ProxyCommand`、证书、压缩与自定义 `-o` 参数会被一并写成 `null`，用户只是修改端口就会丢失这些设置。现在这些未在表单中渲染的字段会沿用原有值。
- **修复 Host Key 处理污染用户系统文件**：不再把 `ssh-keyscan` 结果写入用户主目录的 `~/.ssh/known_hosts`，改为写入应用私有文件（与 `config.json` 同目录），并在设置界面展示该路径。
- **修复 macOS 上"密码"认证被作为默认推荐**：密码认证依赖 Windows DPAPI，非 Windows 平台不再提供该选项，默认认证方式改为 SSH Agent。
- **修复关于弹窗版本号兜底值过期**（此前硬编码为 `0.1.15`）。
- **修复 `ssh-forward-ssh` 的 `windows-sys` feature 声明不足**：该 crate 用到的 `CreateJobObjectW` 实际由 `Win32_Security` 门控、`JOBOBJECT_EXTENDED_LIMIT_INFORMATION` 由 `Win32_System_Threading` 门控，此前仅靠工作区其它 crate 的 feature 合并才可见，单独 `cargo build -p ssh-forward-ssh` 会报 `E0432`。现已显式声明。
- **修复 `.gitignore` 误忽略 `examples/config.json`**：原模式 `config.json` 未锚定仓库根目录，会匹配任意层级的同名文件，导致本应入库的示例配置模板从未被跟踪。现改为 `/config.json`、`/config.json.lock`、`/known_hosts`。

### Added
- **真实错误诊断**：OpenSSH 的 stderr 不再被丢弃，改为实时捕获并按 Tunnel 落盘到 `logs/tunnel-<名称>.log`。Tunnel 异常退出时，错误卡片直接展示 OpenSSH 的原始输出尾部，并提供"查看诊断日志"弹窗与一键复制。
- **主机密钥校验策略三态化**：`settings.strict_host_key_checking`（布尔）升级为 `settings.host_key_policy`，可选 `accept_new`（默认，首次自动登记、变更则拒绝）、`strict`（未知主机直接拒绝）、`insecure`（完全不校验，需二次确认风险）。
- **跨进程配置文件锁**：`load → 修改 → save` 全程持有文件锁，避免两个应用实例或 GUI 与 CLI 并发写入时互相覆盖。
- **单实例运行**：重复启动会把已有窗口带到前台，不再产生第二个实例抢占同一端口。
- **配置文件版本迁移机制**：新增 `migrate()`，v1 配置在读取时自动升级到 v2，无需手工改动。
- **Unix 平台配置文件权限收紧**为 `0600`。

### Changed
- **配置写入路径统一**：桌面端不再内联实现服务器/Tunnel 的增改逻辑，改为复用 `ssh-forward-core` 的 `upsert_host` / `upsert_tunnel`，与 CLI 共享同一套规则；编辑服务器时留空密码表示沿用已保存的密文，不再强制重新输入。
- **错误类型细化**：新增 `Conflict` / `Disabled` / `CredentialMissing` / `Invalid` 变体，不再把"仍有关联 Tunnel""目标被禁用"一律归为 `NotFound` / `AlreadyExists`。
- **OpenSSH 启动参数改用 `ForwardSpec` 结构体传递**，消除 8 个位置参数带来的错位风险。
- 全局网络与保活设置入口改为常驻，基础模式下也可调整（主机密钥策略属于安全项，不应被高级模式隐藏）。
- CLI 的 `start` 等待改为 `thread::park()`，不再每秒空转轮询。

### Notes
- 配置文件版本号由 `1` 升为 `2`。旧版应用无法读取新版配置，新版应用可自动读取并升级旧版配置。
- 已有配置中 `strict_host_key_checking: false` 会迁移为 `host_key_policy: "insecure"`，以忠实保留原有行为，界面上会以风险提示形式标出。

## [0.1.16] - 2026-08-18

### Optimized
- **极窄窗口自适应与表格列重构**：
  - 将表格拆分的「本地端口」与「远端目标」合并为单列「转发链路 / 路由」，将表格精简为 4 列，彻底消除横向滚动条。
  - 侧边栏宽度与工作区内边距弹性紧凑化，在 800px 甚至更窄窗口下 100% 完整显示所有信息与操作按钮。
  - 窗口最小安全尺寸调整为 `800x560`，默认尺寸 `1060x720`。

## [0.1.15] - 2026-08-18

### Added
- **自适应响应式布局与表格视图**：针对窄屏或小窗口宽度自动优化降级为紧凑表格列表视图（Table View），彻底修复按钮文字换行折叠和排版拥挤问题，并支持卡片/表格视图手动切换。
- **基础模式 vs 高级设置模式分级**：
  - **基础模式 (默认)**：保持 `0.1.13` 的极简体验，界面无干扰、表单简洁专注。
  - **高级设置模式 (一键切换)**：开启后全面解锁 `0.1.14` 的 SOCKS5 动态代理、远程反向穿透、跳板机、证书、数据压缩与全局保活等专业网络设置。

## [0.1.14] - 2026-08-18

### Added
- **连接保活与高可用防假死**：引入 `ServerAliveInterval`（默认 15s）、`ServerAliveCountMax`（默认 3 次）与 `TCPKeepAlive`（默认开启），彻底解决 NAT/防火墙静默丢包导致的 SSH 假死。
- **动态端口转发 (SOCKS5 代理 `-D`)**：新增 `Dynamic` 隧道模式，仅需在本地指定端口即可建立全功能 SOCKS5 代理网关，直接访问远程全网服务。
- **远程反向端口转发 (`-R`)**：新增 `Remote` 隧道模式，支持内网穿透将本地服务端口暴露到公网服务器。
- **跳板机与代理穿透**：主机支持关联级联跳板机（`ProxyJump` / `-J`）与自定义前置代理命令（`ProxyCommand`）。
- **局域网共享支持**：支持 `GatewayPorts` / 绑定 `0.0.0.0`，允许局域网同伴设备直接访问转发端口。
- **认证隔离与安全进阶**：支持 `IdentitiesOnly=yes`（避免遍历 SSH-Agent 触发认证次数超限）及 CA 签发的用户证书认证（`CertificateFile`）。
- **传输性能优化**：支持数据流压缩（`Compression` / `-C`），提升高延迟/弱网传输速率。
- **自定义 OpenSSH 参数透传**：主机和隧道均支持配置任意自定义 `-o Option=Value` 参数列表。
- **界面与交互重塑**：新增模式分段切换、折叠式高级设置 Accordion、全局网络设置抽屉及彩色模式徽章。

## [0.1.13] - 2026-08-17

### Added
- 集成 Tauri v2 官方在线更新机制（`tauri-plugin-updater` & `@tauri-apps/plugin-updater`）。
- 桌面端关于弹窗支持检查 GitHub Releases 更新、展示版本更新说明、下载进度条与一键更新重启。
- GitHub Actions CI/CD 流水线支持私钥数字签名打包并自动生成跨平台 `latest.json` 更新清单资产。
- 转发配置本地地址支持下拉选择（`127.0.0.1`、`0.0.0.0`、`localhost`）。
- 新建 Tunnel 支持自动探测并分配空闲随机端口，表单新增“🎲 随机”端口分配按钮。
- 后端新增 `get_available_port` 系统空闲端口原子探测命令。
- 添加服务器默认认证方式调整为“密码”；增加 SSH Agent 前置使用条件说明与私钥/密码输入提示。
- Tunnel 启动失败时根据认证类型输出精准诊断指引，并在错误卡片提供一键跳转编辑服务器的快捷入口。
- `.gitignore` 增加 `.tauri/` 和私钥文件隔离规则。

### Fixed
- 修复 Windows 下软件意外关闭或直接关闭导致子进程 `ssh.exe` 变成孤儿进程持续占用端口的问题（引入 Windows 内核 Job Object 机制 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + Tauri 窗口与退出生命周期双重自动清理）。
- 修复关于弹窗中版本号未动态获取的问题，由后端 `Snapshot` 动态返回 `env!("CARGO_PKG_VERSION")`。
- 优化检查更新异常捕获，屏蔽云端暂未上传本平台清单时的报错提示，提供友好的“已是最新版本”提示。

## [0.1.11] - 2026-08-17

### Fixed
- 修复 Windows 下启动 Tunnel 时弹出 `ssh-keyscan.exe` 黑色控制台窗口的问题（增加 `CREATE_NO_WINDOW` 标记）。
- 修复 `ssh-keyscan` 强制限定 `-t ed25519` 导致 RSA/ECDSA 密钥类型服务器无法获取 Host Key 并启动失败的问题。
- 将 OpenSSH 连接策略更新为 `StrictHostKeyChecking=accept-new`，实现首次连接自动安全登记 Host Key，避免无谓阻塞与扫描失败拦截。
- 完善 `start_tunnel` 启动前置阶段的错误捕获与状态同步机制。

## [0.1.10] - 2026-08-15

### Added
- 桌面端 UI 增加删除服务器 (Host) 和删除转发 (Tunnel) 的操作按钮与二次确认防呆逻辑。
- 服务器删除前增加关联 Tunnel 关联度的校验拦截提示。
- README.md 新增 CLI 命令行工具使用说明指南、Windows 安装版配置文件保存路径说明以及 DPAPI 密码跨设备解密限制提示。

### Changed
- 升级项目 workspace 及桌面端应用版本号至 0.1.10。

## [0.1.9] - 2026-08-13

### Added
- 初始版本发布，支持 SSH Local Forward 端口转发管理与桌面控制台。
