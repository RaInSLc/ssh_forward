# Changelog

All notable changes to this project will be documented in this file.

## [0.1.52] - 2026-12-27

### Changed

- 连接总览默认只列运行中实例，可切换“有连接”“需关注”“全部”。搜索、类型和状态筛选联动汇总，默认按业务连接数排序。窄窗口自动收起趋势，详情增加直达 TCP 明细入口。
- Windows 桌面版为符合条件的普通 IP 直连增加受管 SSH 字节计量和直连套接字 RTT、重传字节。保留自定义 OpenSSH 路由并说明计量限制。跳板仅计目标机 B 的 SSH 字节，单独展示业务 TCP，不重复相加。配置格式不变。

### Fixed

- 修正系统未启用 TCP 扩展统计时空白图表、重复错误、未运行行和整列缺测占据主视图的问题。无流量数据时展示业务连接数、空闲隧道和运行时长。部分计量标明覆盖，区分真实零值与缺测。
- 修正采样暂停、计数回退、数据来源或实例变化后跨段测速及历史曲线随停止而消失的问题。修正 IPv6 作用域字节序、地址族读取失败和反向目标与 SSH 端点重合时的归属判断，保留 RTT 和重传的原始单位。

## [0.1.51] - 2026-12-27

### Added

- 桌面端新增跨服务器“连接总览”，提供实例链路、TCP 明细、筛选与排序、60 秒曲线、收发累计、采样覆盖和缺测原因。Windows 识别受管 SSH 进程树中的 IPv4 / IPv6 连接，并独立计量跳板到 B 的 SSH 传输。
- 增加逐跳信任文件记录来源、待切换配置预览、已授权转发清单和撤销入口。撤销同时取消未完成的首次自启，保留已运行实例。

### Changed

- 不同配置默认只加载。按路径、转发、两跳认证与连接设置记住授权。升级后旧配置中的自动启动项需在全局设置中预览确认。重新选择同一文件不会在本次会话重启转发。配置格式保持不变。
- 桌面配置切换、保存和浏览器打开前检查移至后台。系统未启用 TCP 扩展统计时保留连接表并标明缺测。跳板计量与业务流量分开显示。

### Fixed

- 修复已有配置并发保存可能覆盖外部版本的问题。Windows 保护原件并以不覆盖方式发布，遇冲突保留恢复材料。配置、密钥提交及偏好写入采用条件校验。
- 修复排队任务、握手与重连跨配置或跨实例操作。已失效的请求不能停止后续手动实例，握手取消或失败不会把临时新增的主机记录带入正式信任库。
- 反向转发在卡片、表格、连接详情中统一使用运行中的绑定端口与回传方向。通配绑定另列复制用的目标机地址。
- 修复旧设置草稿覆盖新指纹策略、全停后意外自启、运行路由与复制地址不一致及原端口已由其他进程接管时仍发起健康连接的问题。运行实例按编号管理，配置不可读时仍可按实例停止。

## [0.1.50] - 2026-12-26

### Fixed
- **P1-4 回填基线锁定、自启重排保留约束与同路径全停保护**：拆出 `useSettingsSwitch.ts`（`App.tsx` 降至 450 行内），未编辑回填时同步更新路径/修订/设置基线并在首次编辑时锁定，保存前比对未编辑字段冲突，彻底消除“回填后再改超时并导入导致严格策略回退”；`requeue_for_current_generation` 与 `dispatch_pending` 强制携带并校验 `approved_auto_start` 核准摘要，且无关配置变更不重复触发在途自启重拨；全停后重选相同路径默认维持取消状态。
- **P1-3 防止旧队列误杀手动实例、完整跳点健康检查与日志隔离**：`orchestration` 在 `AutoStart`/`Reconnect` 发现摘要不符或不符合自启时仅在无活跃实例时清除 `desired`，绝不误停刚手动启动的实例；`runtime::finish_stop` 补充兜底收敛无句柄运行项；`diagnostics` 还原运行实例完整 `target_hop`/`jump_hop` 并按 `owner_pid` 核验本地端口归属；`tunnel_log_path` 按配置路径哈希隔离同目录配置日志；`TunnelList` 按运行中实例类型统一复制前缀与按钮状态。
- **P1-2 & 工程质量**：`key_provisioning` 提交后同步 `last_known_config`；`delete_tunnel` 仅对实际活跃实例提示已停止；清理 `tunnel_by_name` 与 `start_by_id` 未使用代码使 `cargo clippy --workspace -- -D warnings` 零警告通过；修复 `key_provisioning_commit_tests` 并行目录碰撞。

## [0.1.49] - 2026-12-26

### Fixed
- **P1-2 首建条件原子写入与全写入入口统一**：`ssh_forward_config::save_with_condition` 新增 `SaveCondition::MustNotExist`（优先通过 `fs::hard_link` 实现 OS 级原子非覆盖首建），并统一接入 `ssh-forward-core`（CLI）、桌面 `with_locked_config` 与 `key_provisioning` 密钥提交；`delete_tunnel` 若停机后写盘中止则明确提示“实例已停止，配置未删除”。
- **P1-3 全拨号参数校对、实例级诊断/打开与反向拒绝返回**：`ActiveTunnelMeta` 增补保活、压缩、自动打开、访问路径、网关端口、自定义选项及密码/凭据不可逆指纹摘要；`open_tunnel_in_browser`、`check_tunnel_health` 与 `get_tunnel_diagnostics` 绑定 `id` / `instanceId` 并完整还原运行中实例的类型/端点/策略；`orchestration` 修订变更且等待失败时不再静默返回 `Ok(())`；`ActiveInstance` 端点统一按 RFC 方括号格式化 IPv6。
- **P1-4 同窗口切换导入保护、初读回填基线与冻结自启队列**：`switchConfigPath` 成功时同步重置 `settingsSnapshotRef`，防止同窗口切换后导入放行旧草稿覆盖新策略；初读回填未编辑表单时同步建立基线；切换或迟到扫描后立即释放 `toolsBusy`；`AppState.approved_auto_start` 与 `PendingStart` 冻结每次切换核准的自启隧道及完整路由参数，出队与首次初始化均校验一致后方可执行。

## [0.1.48] - 2026-12-26

### Fixed
- **P1-2 提交边界原子核对与错误区分**：`ssh_forward_config::save_with_baseline` 在临时文件落盘同步后、`fs::rename` 原子替换前的最终边界再次校验原件字节，压缩外部非协作修改窗口；`with_locked_config` 区分 `NotFound` 与真实 IO 错误，避免吞掉权限或系统读取异常。
- **P1-3 批量防换标、重连独立编号、全参数二次校对与实例级诊断/打开**：`useBatchActions` 在发起时锁定 `configGeneration` 与活动 `instanceId`，预读发现修订变更时中止启动且批量停止仅作用于有活动实例的条目；`RuntimePhase::Reconnecting` 分配单调递增非零 `generation`；`ActiveTunnelMeta` 增补全局 `host_key_policy` / `connect_timeout_seconds` 及各跳非敏感认证摘要；`open_tunnel_in_browser` 与 `check_tunnel_health` 按运行中实际端点执行并提示漂移。
- **P1-4 设置导入策略保护、扫描代次与切换原子快照**：导入主机刷新后仅在后端设置未变化时同步 `settingsBaseRef.generation`，防止旧草稿覆盖外部已生效的 `strict` 策略；`SettingsFormModal` 扫描 `~/.ssh/config` 绑定请求代次；`set_config_path` 直接从已校验配置构建快照，避免切换后二次读盘失败导致前后台分离与文件恢复后误自启。
- **P2 转发表单方向提示清理**：移除 `TunnelFormModal` 底部冗余且引用旧字段的反向流量方向提示，保留上方独立端点预览。

## [0.1.47] - 2026-12-26

### Fixed
- **CI Vitest 并发资源收敛**：在 `apps/desktop/vitest.config.ts` 将 `maxWorkers` 限制为 `2` 并设置 `testTimeout: 15000`，消除 macOS ARM64 Runner 下 4 worker 并发启动 jsdom 导致的 `Verify frontend` 超时抖动。

## [0.1.46] - 2026-12-26

### Fixed
- **macOS 条件编译 Clippy 修复**：将 `apps/desktop/src-tauri/src/terminal.rs` 中仅用于 Windows 托管控制台会话的 `ssh_forward_ssh::ConnectionSpec` 导入限定为 `#[cfg(windows)]`，消除 macOS 构建时的 `unused_imports` Clippy 阻断。

## [0.1.45] - 2026-12-26

### Fixed
- **P1-1 监听归属与地址族边界加固**：`verify_local_port_ownership` 按待核验目标地址族强制要求对应 `TCP` / `TCPv6` 查询均成功；`netstat_matches` 严格区分地址族与通配方向，禁止跨地址族通配匹配及具体回环地址反向满足通配目标。
- **P1-2 锁内停机前后端核对与日志清理后置**：`with_locked_config` 在写盘前再次核对磁盘原始字节，拦截停机等待期间不遵守文件锁的外部替换或移走；首次落盘成功立即置位 `config_seen_on_disk`；`delete_tunnel` 将 `remove_tunnel_logs` 后置到配置落盘成功之后，防止写盘失败误删旧日志。
- **P1-3 按 ID 投影状态、实例级批量停止与手动启动二次核对**：`Snapshot` 新增 `statusesById`，`TunnelList` 与 `useBatchActions` 严格按 `tunnel.id` 查找状态（同名新行不再借用旧状态）并在批量停止时携带 `instanceId` 与 `expectedStopEpoch`；`active_instances` 纳入 `reconnecting` 阶段并明确展示 Remote 方向（`远端 B → 本机`）；`start_by_id_verified` 在拨号二次读盘时校对完整跳点路由；`ensure_host_has_no_active_tunnels` 始终按运行实例实际占用的 `host_id` / `jump_hop` 阻止删除旧跳板。
- **P1-4 & P2 初读保护、导入与切换收敛、校验状态解耦**：初读未完成时前端禁止保存/导入；配置切换期间禁用 SSH Config 导入并在切换后清空旧候选、导入后同步设置基线；`switchConfigPath` 失败时主动刷新快照防止前后台分离；`snapshot` 过期读取不再修改共享缓存或递增 `config_generation`；校验配置使用独立忙碌状态，关闭设置弹窗后不再锁死按钮。
- **P1-5 隧道三模式完整端点物理隔离**：为 `Local`、`Remote`、`Dynamic` 分别维护独立的本地/远端主机与端口草稿，来回切换模式不再串用任何地址或端口，并在 Remote 模式展示明确方向预览。

## [0.1.44] - 2026-12-26

### Fixed
- **P1-1 补齐 Windows IPv6 端口归属与复用校验**：`verify_local_port_ownership` 同步执行 `netstat -ano -p TCP` 与 `netstat -ano -p TCPv6`，并正向核对每个目标地址均存在当前 SSH 进程的监听记录且无其他进程冲突，彻底拦截 IPv6 `::1` 地址复用竞争。
- **P1-2 & P1-3A 锁内重读校验与表单打开即锁定修订**：在 `ssh-forward-core` 抽取 `*_in_config` 纯配置操作函数，桌面端全部配置写命令统一通过 `with_locked_config` 在同一把 `ConfigLock` 内完成路径、文件存在性、修订号与稳定 `id` 校验后才保存；前端打开表单时固定 `id` / `path` / `generation` 基准，不再提交时取最新修订误改新记录。
- **P1-3B & P1-3C 运行实例独立投影与完整逐跳路由摘要**：`Snapshot` 新增 `activeInstances`，前端展示已从配置文件移除但仍在运行的独立实例并支持按 `instanceId` 精确停止；`ActiveTunnelMeta` 记录完整逐跳路由（含目标机与跳板机地址、端口、用户名、代理方式），任意跳变更均触发漂移提示并在自动重连时暂停迁移。
- **P1-4 & 2.7 切换配置脱离弹窗与自启竞态消除**：切换配置请求独立于弹窗生命周期，切换期间按 `Esc` 关闭设置弹窗完成后仍收敛至新配置；`supervisor` 读取配置与 `auto_start_epoch` 同一原子校验，消除快切配置时遗漏自启的竞态。
- **P1-5 反向目标端口与本地监听草稿彻底分离**：`TunnelForm` 将 `localPort` 与 `reverseLocalPort` 独立存储，切入 Remote 模式不会带入 Local 建议端口或手填监听端口，并在提交前明确展示远端 B 到本机目标的流量方向。

## [0.1.43] - 2026-12-26

### Fixed
- **P1-1 本地与动态监听归属精确校验**：`Diagnostics` 逐一解析 `Local forwarding listening on` 的绑定 IP 与局部绑定错误，配合 Windows `netstat` PID 归属检测，彻底拦截双栈（`localhost`）部分端口被抢占或 `SO_REUSEADDR` 地址复用导致的错认监听者与误打开浏览器。
- **P1-2 防止配置消失后隐式重建空配置**：启动阶段结合已保存配置路径初始化 `config_seen_on_disk`，并将 `load_active_config` 接入所有增删改写命令（含新增服务器/隧道与配置导入），消除文件移走后重建空白配置的风险。
- **P1-3 稳定 ID/修订号精确寻址与外部变动保活**：`start_tunnel` 传入 `id` 时不再按名称兜底；外部改写或 CLI 删除自动递增 `config_generation`；运行期活跃但被外部移除的隧道保留状态投影与停止能力；自动重连检测到关键路由漂移时暂停自动迁移；编辑/删除命令校验 `expectedGeneration`。
- **P1-4 切换配置隔离在途与切换期轮询**：切换配置事务期间暂停轮询、提交时作废旧请求并校验返回路径，避免切换期间晚到的旧快照覆盖新界面。
- **P1-5 建议端口晚到不覆盖手填与 Remote 模式**：新建隧道手动编辑端口或切换为 `remote` 后立即作废在途 `get_available_port` 请求，防止反向转发错填本机服务端口。
- **P2 可靠性与分段健康检查升级**：
  - `format_health_report` 升级为 `[路由与解析]` / `[运行状态与配置一致性]` / `[分段验证证据]` 结构化输出，默认不发送应用层请求；
  - 连接测试区分「仅允许端口转发、禁止执行 shell」与认证/网络失败；
  - `RuntimeStore::begin_start` 禁止运行中重复启动累积 `open_on_ready`；`stop_all_forwards` 返回超时隧道列表；托盘初始化失败时保留主窗口可见；
  - 修复前端 `HostFormModal` 改字段作废旧测试、`SettingsFormModal` 偏好保存失败回滚与防慢覆盖、`TunnelFormModal` 切换模式重置 `gatewayPorts`、保存服务器保留 `compression` 未指定继承值。

## [0.1.42] - 2026-12-26

### Fixed
- **P1① 本地/动态转发就绪归属校验**：OpenSSH 转发进程统一启用 `-v` 并在 `Diagnostics` 中核对 `Local forwarding listening on ... port <port>.` 监听确认行，结合端口绑定检查确保监听者归属当前 SSH 子进程，避免启动握手期间端口被其它进程抢占时误判就绪或误触发自动打开浏览器。
- **P1② 巡检借走句柄期间停止同步等待**：`RuntimePhase::Stopping` 引入共享完成信号 `StopSignal`，当 `supervisor::probe_running` 持有转发句柄期间触发单条或全部停止时，保持 `stopping` 并在锁外等待巡检归还并关闭进程树后再返回 `stopped`，杜绝提前报停但旧端口仍转发流量的窗口。
- **P1③ 首次配置读取失败期间停止全部撤销自动启动**：新增 `auto_start_cancelled_epoch` 并为待发队列记录 `stop_epoch`，在首次配置损坏期间点击「停止全部」后，配置恢复不再自动复活旧周期的自动启动任务（切换新配置或手动启动不受影响）。
- **P1④ 配置文件消失保活与防空覆盖**：新增 `config_seen_on_disk` 与 `last_known_config` 缓存，既有配置文件移走或暂时消失时不再静默退化为 0 条空配置、拒绝 `save_settings` 空覆盖写入，并允许通过隧道 ID 或最近缓存继续停止单条活动转发。
- **P1⑤ 按稳定 ID 与配置修订号精准寻址启停**：`Snapshot` 暴露 `configGeneration`，前后端 `start_tunnel` / `stop_tunnel` 透传稳定 `id` 与 `expectedGeneration`，手动启动遇到配置代次过期返回明确错误而不再静默返回成功。
- **P1⑥ 区分启动期与运行期错误分类**：运行期已建立连接后的普通断线不再因 stderr 尾部残留历史单次业务通道拒绝（`administratively prohibited`）而被误判为永久故障暂停重连；启动建连阶段及明确认证/换钥错误仍保持立即暂停。
- **CI 阻断与 P2 细节收尾**：修复 `supervisor.rs` 的 `clippy::unnecessary_map_or` 及 `validation_tests.rs` `unused_mut` 警告；前后端统一 IPv6 缩写/展开与全零 `::` 等价冲突判定；桌面快照裁剪 `encrypted_password`/`credential_id` 凭据字段；前端慢轮询拆分成功/失败跳过计数防止交替饿死；对齐 `terminal.rs` 跳板内层 `BatchMode` 注释。

## [0.1.41] - 2026-12-25

### Fixed
- **P1-01 连接身份高级选项统一拦截**：在 `ssh-forward-config` 禁用列表中新增 `HostName`、`HostKeyAlias`、`User`、`Port`、`ProxyJump` 并导出 `validate_custom_options`，桌面端连接测试复用于配置层校验，防止高级选项静默改写实际目标或主机密钥查找标识。
- **P1-02 系统终端逐跳身份对齐与提示修正**：`ConnectionSpec` 新增 `prepare_interactive`（不附加 `BatchMode=yes`，保留交互口令输入能力），Windows 下所有跳板机终端统一走托管跳板代理与隔离 `known_hosts`，并将提示改为「已请求打开系统终端，请在终端窗口查看登录结果」。
- **P1-03 启停序号覆盖首次快照前与单项启动**：批量启动在请求快照前捕获 `initialStopEpoch`，停止序号变化时立即中止；单项启动透传 `expectedStopEpoch`；被取消的启动不再计入失败重试列表或使用热度统计；切换配置重置批次时主动置取消标记。
- **P1-04 运行时巡检与停止代次核对**：为 `RuntimePhase::Running` 与 `Stopping` 绑定运行代次（`generation`），过期巡检与重叠停止结果均不得覆盖新启动或新提交的转发句柄，并补充全场景回归测试。
- **P1-05 配置失效期间重连保留、空文件校验与慢失败可见**：配置盘临时不可读时巡检保留重连机会，配置恢复后按最新配置自动复核重连；CLI 与桌面端 `validate_config` 显式拒绝不存在的配置文件；前端慢轮询失败分支接入防饥饿计数，确保连续慢失败及时提示。
- **P2-01~P2-04 诊断、日志、指定网卡与分享脱敏一致性**：
  - 修复 `read_log_tail` 窗口扩大至文件开头时未 `seek(0)` 导致约 80 KiB 日志读空的缺陷并补回归单测；
  - 健康检查默认只读（不盲发 HTTP `HEAD /`），隧道未运行时跳过端口探测避免误判其它进程占用；
  - `get_available_port`、前端 `listenAddressesConflict`、配置层 `validate` 统一支持任意合法网卡 IP 与同族通配端口冲突检测；修正 Remote 具体网卡复制地址与 Dynamic 非回环提示文案；
  - `sanitize_for_sharing` 默认关闭 `auto_start` 与 `auto_open_browser`，避免导入分享配置后自动连接或打开浏览器。

## [0.1.40] - 2026-12-25

### Fixed
- **修复 Windows 系统终端闪退与无错误回显问题**：改用 `powershell.exe`（`CREATE_NEW_CONSOLE`）提供真实交互式控制台 TTY，并通过 `System.Diagnostics.ProcessStartInfo`（`UseShellExecute = $false`）向 `ssh` 精确传递 MSVC 转义参数与 DPAPI/跳板环境变量；非零退出时自动暂停等待回车，保留完整 OpenSSH 报错信息。

## [0.1.39] - 2026-12-25

### Fixed
- **系统终端自动带入已保存密码与跳板凭据（Windows）**：当服务器或关联跳板机使用 Windows DPAPI 加密密码（或跳板机使用独立私钥）时，「终端」入口改用 `ConnectionSpec::prepare` 复用内置 `SSH_ASKPASS` 与内部跳板代理，以独立控制台进程（`CREATE_NEW_CONSOLE`）直接继承密文环境变量，实现跳板机与目标机全自动登录且全程不向命令行、磁盘或历史记录暴露明文密码。

## [0.1.38] - 2026-12-25

### Added
- **一键打开系统终端**：在左侧服务器列表新增「终端」入口与 `open_host_terminal` 命令，复用已配置的服务器地址、端口、用户名、私钥、跳板机（`-J`）与隔离 `known_hosts` 直接拉起系统原生终端（Windows 优先 Windows Terminal `wt.exe`，回退独立控制台 `ssh`；macOS 使用 Terminal.app；Linux 探测系统终端）。密码认证主机绝不向外部终端传递明文/密文密码，由原生 `ssh` 交互提示输入。

## [0.1.37] - 2026-12-25

### Added
- **轻量隧道健康检查与路由链展示**：新增 `check_tunnel_health` 命令与转发列表「检查」入口，展示完整跳板机路由路径（明确 `127.0.0.1` 解析归属及 `-R` 反向回传方向）、运行状态/通道告警、本地端口监听状态，并支持对运行中 `-L` 隧道发起 2 秒只读 `HEAD /` 状态行探测（不读取正文、不使用 `browser_path`）。
- **指定本机网卡 IP 绑定**：支持将本地/动态转发监听地址绑定到指定局域网/VPN 网卡 IPv4/IPv6 地址，完善通配地址与同族具体 IP 的端口冲突检测，前端表单支持常用预设并允许直接输入任意合法监听 IP。
- **`-R` 与 `-D` 真实数据通路端到端测试**：新增 `test_modes_forwarding.py`，在测试 SSH 桩中补齐 `forwarded-tcpip` 反向通道转发，实测验证 `-R` 返回本机 HTTP 正文与 `-D` 通过 SOCKS5 CONNECT 获取远端 HTTP 正文。

### Fixed
- **密码凭据与连接目标强绑定**：修改服务器 `hostname`/`port`/`username`/`jump_host_id`/`proxy_command` 时禁止隐式复用旧保存密码；新建服务器草稿测试连接时禁止按同名借用已有服务器密码，且测试前先校验 `custom_options`。
- **统一分享脱敏口径**：在 `ssh-forward-config` 中沉淀共用 `sanitize_for_sharing`，CLI `config show` 与桌面端脱敏导出复用同一实现，统一清除凭据、私钥/证书路径、`proxy_command`、`browser_path` 与自定义 SSH 选项。
- **启停竞态、跳板机变更保护与慢轮询修复**：
  - `stop_tunnel` 绕过前端 `actionLock`，允许在慢速启动期间立即取消；`start_tunnel` 透传 `expectedStopEpoch`，批量启动在触发「停止全部」后立即中止剩余队列并返回明确取消错误。
  - 存在运行中/启动中/重连中的下游隧道时，禁止编辑、删除或替换其所依赖的跳板机凭据，并在错误提示中列出受影响的隧道名称。
  - 配置盘临时不可读时，监督线程仍持续探测已运行隧道的真实存活与通道告警，仅跳过新启动与自动重连。
  - 修复前端慢速轮询在存在排队刷新时丢弃最新有效快照的问题；批量启动并发上限同步计入跳板机维度；修正 `-R` 回环绑定时复制地址误拼 SSH 主机名的问题。

## [0.1.36] - 2026-12-25

### Fixed

- 跳板转发由独立 OpenSSH 进程认证 A 与 B，各自使用配置的 Agent、私钥或 Windows 加密密码，沿真实路径核验各自的主机指纹。
- 隧道启动、连接测试与密钥向导复用同一套连接准备逻辑。
- 脱敏导出清理私钥与证书路径、密码、服务访问路径、代理命令及自定义 SSH 参数。
- 远程反向转发收到目标绑定确认后才显示运行中。

## [0.1.35] - 2026-12-12

### Fixed
- **停止全部转发原子化**：新增 `stop_epoch`，托盘/窗口“停止全部”会阻止已开始但尚未提交的启动在停止后继续上线；托盘停止改在后台线程执行，避免冻结菜单与 UI。
- **窗口销毁不再永久关闭监督线程**：`WindowEvent::Destroyed` 只停止转发，保留自动重连/监督能力；只有真正退出才关闭全局状态。
- **主线程阻塞收尾**：`get_snapshot`、`get_tunnel_diagnostics`、`restart_app` 改为 `spawn_blocking` 异步命令；轮询与诊断读取不再占用 Tauri 主线程。
- **编辑服务器一致性**：服务器存在运行中/启动中/重连中的关联 Tunnel 时拒绝编辑，避免实际进程与界面配置不一致。
- **就绪探测副作用**：本地/动态转发的就绪判定改为“再次 bind 是否 `AddrInUse`”，不再向远端目标发起一次真实连接试探。
- **自定义选项加固**：拒绝控制字符，并新增拦截 `KnownHostsCommand` / `PKCS11Provider` / `SecurityKeyProvider` / `Match` / `Include`。
- **stderr 边界与开销**：恰好等于上限的行不再被误标截断；通道告警只扫描最近 6 行，避免每次探测克隆完整 200 行。
- **端口冲突判重**：已禁用隧道不再占用本地端口冲突名额；前端提示同步忽略禁用条目。
- **复制与提示语义**：本地转发复制地址改为 `host:port`（非 HTTP 服务不再得到错误 URL）；GatewayPorts 搭配回环地址时给出局域网不可达提示；脱敏导出文案说明密码主机会转为 SSH Agent 占位。

### Changed
- 清理 Windows 全局 Job 与 `assign_to_job` 死代码，仅保留每隧道独立 `ScopedProcessJob`。

## [0.1.34] - 2026-12-12

### Fixed
- **P1 核心转发链路与稳定性全面修复**：
  - **反向转发就绪与取消**：将 `-R` 反向转发就绪等待从固定 12–30 秒缩短至最多 1.5 秒稳定窗口；前端 `starting` 状态支持直接点击「取消启动」。
  - **托盘全部停止覆盖所有活跃状态**：托盘「停止全部转发」由仅停 `Running` 改为遍历全部活跃条目（含 `Starting` / `Reconnecting`）。
  - **保存配置不再永久打断自动启动/重连**：非手动来源遇到 `config_generation` 变更时释放旧占位并保留 `desired=true` 自动按新 generation 重入队，不再静默永久关闭重连。
  - **Windows 进程树回收与非阻塞停止**：每隧道启用独立 `ScopedProcessJob`（停止时终止 `ssh` 及 `ProxyCommand` 全部后代）；`stderr` 读取线程 join 增加 1.5 秒超时后 detach；`stop_tunnel` 与 `delete_tunnel` 改为异步 `spawn_blocking` 不阻塞主线程。
  - **密钥向导支持非密码主机切换**：仅当前认证为 `Password` 时要求确认删除密码，修复 SSH Agent / 私钥主机第 5 步无法切换的问题。
  - **告警精准分类与本地通道故障感知**：SSH 端口被拒归入 `SshUnreachable`（不再误报 `RemoteServiceDown`）；`-L` 本地转发运行中监听 `open failed / connect failed` 并透出通道告警；本地端口占用文案归入永久错误立即暂停。
- **P2/P3 安全、并发与一致性加固**：
  - `custom_options` 按任意空白（含 `\t`）切分并拦截 `LocalCommand` / `PermitLocalCommand` / `RemoteCommand`；`stderr` 单行截断上限 4096 字节；`known_hosts` 预取加进程内互斥锁去重。
  - 脱敏导出将密码主机切换为 `ssh_agent` 占位保证可再导入；`key_provisioning` 自动展开 `~/` 私钥路径；`~/.ssh/config` 解析支持 `Host *` 全局默认值、去引号与当前系统用户名；Windows askpass 显式 UTF-8 输出；`single_instance` 回调调用 `show_main_window` 支持托盘唤起；稳定连接满 30 秒清零 `reconnect_count`；前端新增 `ErrorBoundary` 防止白屏。

## [0.1.33] - 2026-12-11

### Fixed
- **常用优先排序避免点击时卡片跳动**：点击「复制地址」「打开浏览器」「启动」或批量启动时，改为在后台静默累计使用频次并写入 `localStorage`，不再于操作当下立即重排当前屏幕卡片；下次打开应用、切换配置文件或切回「常用优先」时再按最新热度生效。手动「置顶（☆/★）」仍保持立即生效。

## [0.1.32] - 2026-12-06

### Added
- **系统托盘与开机自启动**：启用 Tauri 系统托盘（支持「显示主窗口 / 停止全部转发 / 退出 SSH Forward」菜单与关闭窗口最小化后台运行），新增跨平台原生开机自启动（Windows 注册表 / macOS LaunchAgent，静默 `--minimized` 驻留托盘），并在全局设置中提供开关。
- **控制台搜索、状态筛选、手动置顶与组头快捷启停**：新增 `FilterBar`（支持 `Ctrl+K` 按名称/端口/服务器搜索及全部/运行中/已停止/异常筛选）、单条手动置顶（Pin）、服务器组头一键「启动本组 / 停止本组」。
- **服务器一键「测试连接」与配置导入导出**：服务器表单新增「测试连接」即时校验连通性与认证；全局设置新增从 `~/.ssh/config` 解析导入主机与导出脱敏配置 JSON。
- **运行状态实时指标与静默更新提醒**：运行中隧道展示已持续运行时长与累计重连次数；应用启动后后台静默检查更新并在侧栏显示温和角标。

### Changed
- **批量操作按服务器分主机限流**：批量启停升级为同主机并发 ≤ 3、跨主机总并发 ≤ 6，兼顾多机并发提速与避免触发 `sshd MaxStartups` 限流；卡片次要操作区 visual 降噪并将危险「删除」右对齐隔离。

## [0.1.31] - 2026-12-06

### Added
- **在线更新一键自动重启**：新增后端 `restart_app` 命令（重启前自动优雅清理活跃 SSH 转发子进程），前端「关于 SSH Forward」弹窗在更新安装完成后提供「立即重启应用」按钮，无需手动退出重开。

### Changed
- **仓库跟踪卫生整理**：将本地 AI 工作区目录 `.agents/` 加入 `.gitignore`，并仅从 Git 索引清理历史跟踪（保留本地文件）。

## [0.1.30] - 2026-12-06

### Changed
- **批量启动/停止有限并发提速**：桌面端批量操作由串行逐条执行升级为有限并发 worker 池（并发上限 4，与后端启动调度器对齐），显著缩短多条转发同时启动耗时；完整保留取消剩余任务、实时进度与失败重试语义。
- **转发控制台默认常用优先排序**：新增本地使用频次与最近使用记录（`localStorage` 持久化，覆盖手动启动、批量启动、打开浏览器与复制地址），控制台默认按“常用在前、不常用在后”对服务器分组与组内转发稳定排序，并在顶部工具栏提供「常用优先 / 配置顺序」一键切换。

## [0.1.29] - 2026-12-06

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
