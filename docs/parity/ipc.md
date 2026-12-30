# Electron IPC → Rust 功能对照表

基线：Electron 版 `98c9628`，现保存在 `electron` 分支（electron/ipc 下全部 ipcMain 处理器，含 handleSftp、ServiceIpcScope、Docker 常量注册）；对比：exp/rust-gpui 工作区（含未提交改动）。生成日期：2026-12-29。

状态说明：**已实现** 行为一致；**部分** 缺少明显部分；**有差异** 行为不同，标"疑似改进"的看起来是有意设计；**未实现** 没找到对应；**不适用** 原生应用中没有该概念。带 `?` 的为静态阅读后仍不确定，需要人工确认。

> 本表基于代码静态阅读，没有运行验证。"疑似改进"只是推测，最终要由作者确认后改成明确的结论。

| 领域 | 通道数 | 已实现 | 部分 | 有意改进(已确认) | 有差异 | 未实现 | 不适用 | 含 ? |
|---|---|---|---|---|---|---|---|---|
| SSH / SFTP / 监控 / Shell 历史 | 54 | 15 | 17 | 0 | 6 | 15 | 1 | 0 |
| 连接存储 / 应用 / 窗口 / 更新 | 46 | 8 | 8 | 0 | 10 | 18 | 2 | 1 |
| 设置 | 89 | 30 | 10 | 2 | 2 | 41 | 4 | 2 |
| 数据库 / Docker | 48 | 26 | 8 | 0 | 9 | 3 | 2 | 0 |
| AI / MCP | 48 | 10 | 14 | 0 | 5 | 18 | 1 | 3 |
| **合计** | **285** | **89** | **57** | **2** | **32** | **95** | **10** | **6** |

> 原先标为"疑似改进"的 6 条已经由作者确认：密码相关 3 条和 `db:useDatabase` 不是有意改动，需要对齐 Electron；下载冲突策略的 2 条确认为有意改进（保留 `ask`），其中的 bug 已修复。第 3 列现在是"有意改进（已确认）"。

## 跨领域优先事项

按影响排序，详细依据见各领域表格及其"要点"。

1. **老用户数据：数据库已能自动导入，部分数据格式仍不兼容。** 首次启动会把 Electron（`%APPDATA%\lite-connect\`）的数据库和 `Local State` 复制到 `%APPDATA%\com.liteconnect.app\`（`crates/lc-backend/src/data_dir.rs`），连接、分组、known hosts、设置、AI 会话随之可用。但下面几类数据的存储位置或格式不同，导入后仍读不到：
   - ~~命令片段~~：已改为读写 `settings.commandSnippets`，保存时保留 Electron 的扩展字段。
   - ~~DB 查询历史、SFTP 书签、DB 保存的查询~~：已改为读写 Electron 格式（`crates/lc-backend/src/user_data.rs`），旧 Rust 格式读取后在下次保存时迁移。仍未接入：DB 查询草稿（`renderer-state:db-query-drafts`）和批量命令历史（`renderer-state:batch-command-history`）。
2. **安全行为退化。**
   - ~~AI 工具审批~~：新增默认的“每次确认”模式，非只读命令和文件写入、上传执行前需用户确认（`crates/lc-backend/src/ai_mcp.rs`）。
   - ~~终端粘贴确认~~：已实现（`apps/gpui-app/src/paste_guard.rs`）。
   - ~~SFTP 编辑器保存~~：已改为写临时文件后原子替换。上传遇到同名文件时仍直接覆盖，没有冲突处理。
   - 危险 SQL 检测（`crates/lc-db/src/sql_util.rs:386`）：漏判 `WITH … DELETE/UPDATE`，`--` 注释里的 WHERE 也会被当成真的 WHERE。
   - ~~取消 DB 查询~~：MySQL/PostgreSQL 取消或超时时会发送 `KILL QUERY` / `pg_cancel_backend`（`crates/lc-db/src/manager.rs`）。Oracle 仍只取消本地任务。
3. **部分连接连不上。** Rust 不支持跳板机、SSH agent 和 keyboard-interactive（2FA）登录，也不能取消正在进行的连接。DB 的 SSH 隧道必须依赖应用里已经打开的 SSH 会话。
4. **整块功能缺失。** 自动更新、保存的凭据、导入 SSH config、Shell 命令历史与补全、监控告警和后台监控、AI 定时任务与通知、上下文压缩、模型能力和别名解析，以及整库导出。
5. **设置项大量缺失。** 设置类 89 个通道中有 41 个未实现。设置已统一由 `crates/lc-backend/src/settings.rs` 读写；监控间隔、自动重连次数、DB 查询超时/最大行数/分页大小的默认值和范围已与 Electron 对齐（原先写死或不一致）。
6. **导入导出格式不兼容。** DB 连接导入只接受裸数组，读不了 Electron 导出的 `{version, connections}` 格式。SSH 连接导入按原 id 写入，可能覆盖本地已有的同 id 连接。

## SSH / SFTP / 监控 / Shell 历史


Rust 路径相对于 `D:\project\liteSSH-rust`。

| 通道 | Electron 位置 | 用途 | Rust 对应 | 状态 | 备注 |
|---|---|---|---|---|---|
| monitor:getAlertRule | electron/ipc/registerMonitorHandlers.ts:36 | 读取某连接的监控告警规则 | — | 未实现 | 全仓搜索 `alert/Alert/告警` 无结果，无告警规则模型 |
| monitor:getBackgroundStatus | electron/ipc/registerMonitorHandlers.ts:48 | 查询后台监控（面板关闭时持续采样）状态 | — | 未实现 | 无 BackgroundMonitor 概念；监控只在面板打开时运行 |
| monitor:retryBackground | electron/ipc/registerMonitorHandlers.ts:53 | 让后台监控重连/重试 | — | 未实现 | 同上 |
| monitor:setAlertRule | electron/ipc/registerMonitorHandlers.ts:41 | 保存告警规则并刷新后台监控 | — | 未实现 | 同上 |
| monitor:start | electron/ipc/registerMonitorHandlers.ts:16 | 启动监控面板采样（间隔取自设置 monitorIntervalMs） | crates/lc-backend/src/ssh_sftp.rs:318 | 部分 | 采样间隔硬编码 3000ms，不读设置；没有接告警（Electron 有 monitorAlerts 时走 startPanel）。采样逻辑在 crates/lc-ssh/src/monitor.rs:102 |
| monitor:stop | electron/ipc/registerMonitorHandlers.ts:29 | 停止监控采样 | crates/lc-backend/src/ssh_sftp.rs:329 | 已实现 | MonitorService::stop 取消 token |
| sftp:cancelTransfer | electron/ipc/registerSftpTransferHandlers.ts:295 | 取消排队中或进行中的传输（含冲突询问） | crates/lc-backend/src/ssh_sftp.rs:590 | 部分 | 单文件可取消（TransferRegistry token）。文件夹传输被拆成逐文件 transfer，不能整体取消；没有传输队列，也没有“排队中取消” |
| sftp:chmod | electron/ipc/registerSftpHandlers.ts:117 | 修改权限，可递归 | crates/lc-backend/src/ssh_sftp.rs (`sftp_chmod`) | 一致 | 单路径用 SFTP setstat，递归时走 exec `chmod -R`，模式先校验为 3–4 位八进制；属性弹窗支持 rwx 网格、八进制输入和“应用到子项” |
| sftp:chown | electron/ipc/registerSftpHandlers.ts:124 | 修改属主/属组，可递归 | — | 未实现 | 搜索 `chown` 只在 lc-mcp/bash_ast.rs 命中（命令分类用）；属性弹窗只能改权限 |
| sftp:delete | electron/ipc/registerSftpHandlers.ts:145 | 删除文件/目录（目录先 rmdir，失败再 `rm -rf`） | crates/lc-backend/src/ssh_sftp.rs:780 | 有差异 | Rust 用纯 SFTP 递归删除（crates/lc-ssh/src/sftp.rs:995），对目录符号链接只 unlink，属于合理改进。但缺少 Electron 的“禁止删除 `/`”保护；大目录逐项删除比 `rm -rf` 慢 |
| sftp:directoryPreview | electron/ipc/registerSftpHandlers.ts:90 | 目录同步前对比本地/远端（new/changed/same/blocked） | — | 未实现 | 有目录同步弹窗（apps/gpui-app/src/views_sftp.rs:3004），但不做差异预览，直接整目录上传或下载 |
| sftp:download | electron/ipc/registerSftp*Handlers.ts | 下载单文件，支持冲突策略、续传、指定 localPath/localDir、记录最近目录 | crates/lc-backend/src/ssh_sftp.rs:916 | 部分 | 冲突策略 skip/rename/overwrite/ask 都有（ask 弹窗在 views_sftp.rs:2689）。缺少：断点续传（resume）、记录最近下载目录、全局传输队列 |
| sftp:downloadDirectory | electron/ipc/registerSftp*Handlers.ts | 下载整个目录，冲突策略作用于目录根，支持并发数和失败策略 | crates/lc-backend/src/ssh_sftp.rs:1145 | 有差异 | Rust 把冲突策略逐文件应用（ask 降级为 rename），Electron 只对目录根应用；没有 failPolicy（stop/continue），失败一律继续；拆成多个独立 transfer，没有目录级进度和统计 |
| sftp:editorSave | electron/ipc/registerSftpHandlers.ts:80 | 带 revision 校验保存编辑器内容，支持备份、in-place 写入、备份目录 | crates/lc-ssh/src/sftp.rs:1144 | 部分 | 有 revision 冲突检测。缺少：backup/inPlace/backupDirectory；直接 TRUNCATE 后写入（sftp.rs:1092），Electron 用临时文件替换（replaceRemote）并在写入前再次比对；没有同一文件的串行保存锁；没有内容大小上限 |
| sftp:editorSnapshot | electron/ipc/registerSftpHandlers.ts:74 | 读取文件内容及 sha256 revision | crates/lc-ssh/src/sftp.rs:1133 | 已实现 | 后端入口在 ssh_sftp.rs:817。Rust 对原始字节求哈希，Electron 对解码后的字符串求哈希，只有非 UTF-8 文件会有差别 |
| sftp:execHome | electron/ipc/registerSftpHandlers.ts:44 | 用 `printf $HOME` 获取家目录 | crates/lc-backend/src/ssh_sftp.rs:371 | 已实现 | 改用 SFTP `realpath(".")` 作为初始目录（通常就是 home） |
| sftp:exists | electron/ipc/registerSftpHandlers.ts:58 | 判断远端路径（或目录）是否存在 | crates/lc-ssh/src/sftp.rs:941 | 部分 | 只有 crate 函数，后端和 UI 都没有调用（上传不检查目标是否存在） |
| sftp:extractArchive | electron/ipc/registerSftpHandlers.ts:51 | 远端解压 tar.gz/bz2/xz/tar/zip/7z/gz | crates/lc-backend/src/ssh_sftp.rs:532 | 部分 | 只有 zip→`unzip -o`，其余一律 `tar -xf`。不支持 .7z 和单独 .gz；unzip 退出码 1（警告）被当成失败；超时 120s |
| sftp:init | electron/ipc/registerSftpHandlers.ts:15 | 打开 SFTP 子系统 | crates/lc-ssh/src/registry.rs:269 | 已实现 | `open_sftp` 按需打开并缓存。通道断开后是否会重开未核实 |
| sftp:mkdir | electron/ipc/registerSftpHandlers.ts:139 | 新建目录 | crates/lc-backend/src/ssh_sftp.rs:594 | 已实现 | |
| sftp:readdir | electron/ipc/registerSftpHandlers.ts:22 | 列目录 | crates/lc-backend/src/ssh_sftp.rs:335 | 已实现 | `list_dir`（crates/lc-ssh/src/sftp.rs:193），另有路径链加载 ssh_sftp.rs:363 |
| sftp:readFile | electron/ipc/registerSftpHandlers.ts:68 | 读取文本文件（有大小上限） | crates/lc-ssh/src/sftp.rs:1122 | 已实现 | `read_text_file` 有上限；Electron 渲染层也未调用 sftpReadFile，实际走 editorSnapshot |
| sftp:realpath | electron/ipc/registerSftpHandlers.ts:33 | 解析真实路径 | crates/lc-ssh/src/sftp.rs:170 | 已实现 | 用于跟随终端目录（ssh_sftp.rs:445） |
| sftp:rename | electron/ipc/registerSftpHandlers.ts:132 | 重命名或移动 | crates/lc-backend/src/ssh_sftp.rs:630 | 已实现 | Rust 只接受同目录下的新名字（parent_dir + new_name），不能跨目录移动 |
| sftp:resolveUploadConflict | electron/ipc/registerSftpTransferHandlers.ts:305 | 回复上传冲突询问（skip/overwrite/rename，可应用到全部） | — | 未实现 | 上传没有冲突检测，直接覆盖 |
| sftp:stat | electron/ipc/registerSftpHandlers.ts:151 | stat，并通过 `stat -c %U:%G` 解析属主和属组名 | crates/lc-backend/src/ssh_sftp.rs (`sftp_stat`) | 一致 | `stat_meta` + exec `stat -c '%U %G'` 取名字，取不到时显示 uid/gid；属性弹窗显示大小、修改/访问时间、当前权限、属主属组 |
| sftp:upload | electron/ipc/registerSftp*Handlers.ts | 上传单文件，支持冲突策略（含 ask）、续传、remoteFullPath | crates/lc-backend/src/ssh_sftp.rs:718 | 部分 | 有 pipelined 上传和进度。缺少冲突策略（直接覆盖）、resume、并发目标路径占用（claim/release）、队列 |
| sftp:uploadDirectory | electron/ipc/registerSftp*Handlers.ts | 上传整个目录，支持冲突策略（含逐文件询问）、并发数、失败策略 | crates/lc-backend/src/ssh_sftp.rs:1017 | 部分 | 有并发数（读 dirTransferConcurrency）。缺少冲突处理（直接覆盖）和 failPolicy；mkdir 失败被忽略；没有目录级 transfer |
| sftp:writeFile | electron/ipc/registerSftpHandlers.ts:110 | 写文本文件（大小上限，原子替换） | crates/lc-ssh/src/sftp.rs:1129 | 部分 | `write_text_file` 是 TRUNCATE 直写，非原子，没有大小上限；没有调用方 |
| shellHistory:clear | electron/ipc/registerShellCommandHistoryHandlers.ts:34 | 清空某连接或全部的终端命令历史 | crates/lc-backend/src/store.rs (`clear_shell_history`) | 一致 | 设置 > 终端 > 命令推荐“清空全部历史”；按连接清空暂无 UI 入口 |
| shellHistory:list | electron/ipc/registerShellCommandHistoryHandlers.ts:15 | 列出某连接的命令历史 | crates/lc-backend/src/shell_history.rs (`list`) | 一致 | 同一 `shell-command-history` 集合和记录格式，加载时同样过滤敏感和不完整命令 |
| shellHistory:push | electron/ipc/registerShellCommandHistoryHandlers.ts:21 | 记录命令（受排除规则过滤） | crates/lc-backend/src/shell_history.rs (`push`) | 部分 | 过滤、上限和输出判错与 Electron 相同；排除规则从 `terminalCommandHistoryExcludePatterns` 读取，但还没有编辑界面 |
| shellHistory:remove | electron/ipc/registerShellCommandHistoryHandlers.ts:28 | 删除单条命令历史 | crates/lc-backend/src/shell_history.rs (`remove`) | 一致 | 推荐弹窗中 Shift+Del |
| ssh:cancelConnect | electron/ipc/registerSshConnectHandlers.ts:195 | 中止进行中的连接尝试 | — | 未实现 | `connect_for_pane` spawn 后不保留句柄，没有 abort 和“取消连接”入口，只能等超时（15s） |
| ssh:confirmHostKey | electron/ipc/registerSshConnectHandlers.ts:518 | 确认待定主机指纹，恢复挂起的连接（含跳板机链、原地恢复 session） | apps/gpui-app/src/views_modals.rs:436 | 有差异 | Rust 先写入指纹（store.rs:883），再从头发起新连接（保留 pane 和 Reconnect 目标）。没有挂起连接可恢复，也没有 jump 角色；效果等价 |
| ssh:connect | electron/ipc/registerSshConnectHandlers.ts:504 | 用已保存连接建立 SSH 和 shell | crates/lc-backend/src/ssh_sftp.rs:186 | 部分 | 支持密码、私钥、X11、keepalive、主机指纹校验。缺少：跳板机（profile 有 jump_* 字段，但 SshConnectRequest 和 lc-ssh 不支持）、SSH agent（use_agent 未用）、keyboard-interactive 认证（client.rs:508 只做 publickey/password）、连接进度阶段事件、会话日志、解密失败专门事件、AI 工作区连接复用 |
| ssh:diagnoseConnectionParams | electron/ipc/registerSshConnectHandlers.ts:398 | 分阶段诊断（TCP、SSH、认证、shell 打开、首字节延迟），返回结构化结果 | crates/lc-ssh/src/client.rs:350 | 部分 | 与测试连接合并为 `diagnose_connection`。只到认证阶段，没有 shell 打开和首字节测量；不支持跳板机；UI 只显示一条状态文本 |
| ssh:disconnect | electron/ipc/registerSshConnectHandlers.ts:584 | 断开会话并清理（延迟定时器、会话日志、挂起尝试） | crates/lc-backend/src/ssh_sftp.rs:309 | 已实现 | `SessionRegistry::close` |
| ssh:exec | electron/ipc/registerExecHandlers.ts:11 | 批量命令执行，合并 stdout 和 stderr，非 0 退出码报错 | crates/lc-backend/src/ssh_sftp.rs:19 | 已实现 | 超时固定 30s（Electron 可由调用方传入并 clamp）；结果以 ok 标志返回 |
| ssh:getHostKeyFingerprint | electron/ipc/registerSshConnectHandlers.ts:294 | 查询 host:port 已信任的指纹 | crates/lc-store/src/db.rs:688 | 部分 | 只在内部用于校验（SqliteHostKeyStore），后端没有对外方法；UI 通过 list_known_hosts 间接获得 |
| ssh:listHostKeys | electron/ipc/registerSshConnectHandlers.ts:233 | 列出已信任主机 | crates/lc-backend/src/store.rs:1127 | 已实现 | 设置页“主机信任”（apps/gpui-app/src/views_settings.rs:1639） |
| ssh:measureLatency | electron/ipc/registerSshConnectHandlers.ts:739 | 测量一次会话往返延迟 | crates/lc-ssh/src/monitor.rs:175 | 部分 | `measure_ssh_latency` 已导出，但后端和 UI 都没有调用 |
| ssh:outputFlowControl | electron/ipc/registerSshConnectHandlers.ts:687 | 渲染端 xterm 积压时暂停或恢复远端输出 | — | 不适用 | IPC 加渲染进程背压在原生进程内不存在。注意 GpuiTerminalSink 用 try_send，通道满时会让 sink 返回 false，具体行为未核实 |
| ssh:reconnect | electron/ipc/registerSshConnectHandlers.ts:601 | 原地重连：同一个 sessionId，新 SSH 和 shell；会话仍存活时幂等返回 | apps/gpui-app/src/app.rs:4473 | 有差异 | Rust 新建会话后把新 session_id 换入原标签（app.rs:994），清空 SFTP 缓存和 pwd。没有“旧会话仍存活”的幂等检查。另有 UI 层自动重连（最多 3 次，app.rs:607），属于改进 |
| ssh:rejectHostKey | electron/ipc/registerSshConnectHandlers.ts:564 | 拒绝待定指纹，取消挂起的连接 | apps/gpui-app/src/views_modals.rs:426 | 已实现 | 连接已经失败，拒绝只关闭弹窗 |
| ssh:removeHostKey | electron/ipc/registerSshConnectHandlers.ts:238 | 删除已信任主机 | crates/lc-backend/src/store.rs:1135 | 已实现 | UI 在 views_settings.rs:1701 |
| ssh:resize | electron/ipc/registerSshConnectHandlers.ts:693 | 调整 PTY 尺寸 | crates/lc-backend/src/ssh_sftp.rs:302 | 已实现 | 没有 1..1000 的范围校验，输入来自本地 UI，风险低 |
| ssh:startLatencyMonitor | electron/ipc/registerSshConnectHandlers.ts:701 | 按 latencyIntervalMs 周期测延迟并推送 | — | 未实现 | 没有延迟定时器，也没有延迟显示和设置（只有测试连接的延迟徽标 app.rs:1711） |
| ssh:stopLatencyMonitor | electron/ipc/registerSshConnectHandlers.ts:730 | 停止延迟监测 | — | 未实现 | 同上 |
| ssh:takeStartupNotices | electron/ipc/registerSshConnectHandlers.ts:225 | 取出连接期间产生的启动提示（X11 状态、警告） | — | 未实现 | X11 被拒等情况只写入 tracing 日志（crates/lc-ssh/src/client.rs:277），用户看不到 |
| ssh:testConnection | electron/ipc/registerSshConnectHandlers.ts:306 | 测试已保存连接（含跳板机、checkShell） | crates/lc-backend/src/ssh_sftp.rs:101 | 部分 | 没有跳板机和 agent，不打开 shell（checkShell）；超时 10s |
| ssh:testConnectionParams | electron/ipc/registerSshConnectHandlers.ts:334 | 测试表单草稿参数（可回落到已存凭据和跳板配置） | crates/lc-backend/src/ssh_sftp.rs:61 | 部分 | 会回落到已存的密码和私钥，但不支持跳板机字段和 checkShell；未知主机时 diagnose 返回 host_key 阶段，表单里没有“信任此指纹”流程（Electron 有 ssh:trustHostKey）？ |
| ssh:updateHostKey | electron/ipc/registerSshConnectHandlers.ts:249 | 用公钥 Buffer 写入或更新信任并返回指纹 | crates/lc-backend/src/store.rs:883 | 有差异 | Rust 直接按 SHA-256 指纹字符串写入（`trust_host_key`），不保存原始公钥 |
| ssh:write | electron/ipc/registerSshConnectHandlers.ts:675 | 写终端输入；写失败时清理死会话并广播 “Connection lost” | crates/lc-backend/src/ssh_sftp.rs:295 | 有差异 | 写入错误直接丢弃，不主动标记断开，要等会话 actor 的 Closed 事件 |

## 要点

- **SSH 连接能力缺口最大**：跳板机（数据模型有 jump_* 字段，但 `SshConnectRequest` 和 lc-ssh 不支持）、SSH agent、keyboard-interactive（2FA/OTP）都没有实现。依赖这些功能的已保存连接在 Rust 版连不上（crates/lc-ssh/src/client.rs:508，crates/lc-backend/src/ssh_sftp.rs:240）。
- **（已解决）终端命令历史**：`crates/lc-backend/src/shell_history.rs` 按 Electron 格式存储，`apps/gpui-app/src/shell_suggest_ui.rs` 提供输入时的命令推荐弹窗。排除规则编辑界面仍缺。
- **监控告警和后台监控缺失**：告警规则、后台监控和重试都没有；面板监控采样间隔硬编码 3000ms（ssh_sftp.rs:325），忽略 monitorIntervalMs 设置。
- **SFTP 上传没有冲突处理**：单文件和目录上传都直接覆盖远端，没有 skip/rename/ask（`sftp:resolveUploadConflict` 未实现）。传输不支持断点续传，没有 failPolicy。文件夹传输被拆成逐文件任务，无法整体取消，也没有目录级进度。
- **编辑器保存安全性下降**：`editor_save` 用 TRUNCATE 直接覆盖（crates/lc-ssh/src/sftp.rs:1092），没有 Electron 的临时文件替换、写前二次校验、备份和 in-place 模式，也没有同一文件的串行保存锁。写入中途断线可能留下截断的文件。
- **延迟监测和启动提示缺失**：`measure_ssh_latency` 已存在但没有调用方；X11 等启动提示只写 tracing 日志，不展示给用户。
- **连接无法取消、诊断较浅**：连接过程没有取消入口，也没有进度阶段。诊断只到认证阶段，不检查 shell。
- **小项**：chown、目录同步差异预览、stat 属主名缺失；解压不支持 7z 和单独的 .gz；删除缺少 `/` 保护；重连换新 session id（附带 UI 自动重连，属于改进）。

## 连接存储 / 应用 / 窗口 / 更新


| 通道 | Electron 位置 | 用途 | Rust 对应 | 状态 | 备注 |
|---|---|---|---|---|---|
| app:getBootstrap | electron/ipc/registerStoreHandlers.ts:85 | 启动时一次性返回 settings、连接、分组、最近连接、加密可用性等 | apps/gpui-app/src/app.rs:488 | 部分 | 启动时分别调用 `load_preferences`/`list_connections`/`list_groups`/`list_known_hosts`。没有 `recentConnectionIds` 列表（“最近”改用 `last_connected_at` 过滤，views_connections.rs:303），也不向 UI 暴露 `encryptionAvailable` |
| app:getInfo | electron/ipc/settings/workspace.ts:67 | 返回版本号、Electron 版本、平台 | apps/gpui-app/src/views_settings.rs:1865 | 部分 | “关于”页里版本号是写死的字符串 `LiteConnect v1.0.22`，没用 `CARGO_PKG_VERSION`，也不显示平台/架构 |
| app:getResourceStats | electron/ipc/registerAppResourceHandlers.ts:5 | 各进程 CPU/内存、窗口角色、SSH/SFTP/DB 会话数 | crates/lc-backend/src/lib.rs:640 | 部分 | 只采样本进程内存（sysinfo）。资源弹窗显示会话数和连接数（views_settings.rs:1913），没有 CPU、峰值内存、SFTP 会话数（单进程，没有多进程拆分） |
| app:syncSystemLocale | electron/ipc/settings/workspace.ts:73 | 设置为“跟随系统”时同步系统语言并广播 | — | 未实现 | Rust UI 文案全是硬编码中文，没有 i18n 和 locale 切换 |
| clipboard:readText | electron/ipc/registerStoreHandlers.ts:400 | 读剪贴板（有长度校验） | apps/gpui-app/src/app.rs:2054 | 已实现 | 用 gpui `cx.read_from_clipboard()`。没有 Electron 的 `validateClipboardRead` 长度上限 |
| clipboard:writeText | electron/ipc/registerStoreHandlers.ts:406 | 写剪贴板（有长度上限） | apps/gpui-app/src/app.rs:2046 | 已实现 | `cx.write_to_clipboard`，多处内联调用。没有 CLIPBOARD_MAX_CHARS 上限（原生环境无 IPC 边界，影响小） |
| dialog:readPrivateKey | electron/ipc/registerStoreHandlers.ts:359 | 打开文件对话框读取私钥文件内容 | apps/gpui-app/src/inputs.rs:162 | 未实现 | 连接表单只能粘贴 OpenSSH/PEM 私钥文本，没有“从文件选择”按钮 |
| fs:getTempDir | electron/ipc/registerStoreHandlers.ts:357 | 告诉渲染端系统 %TEMP%，用于拒绝从压缩包查看器拖入的临时副本 | apps/gpui-app/src/views_sftp.rs:1443 | 未实现 | SFTP 拖放上传直接上传所有路径，没有 %TEMP% 临时副本拦截 |
| fs:isLocalDirectory | electron/ipc/registerStoreHandlers.ts:342 | 判断拖入路径是否为本地目录 | apps/gpui-app/src/views_sftp.rs:1449 | 已实现 | 在视图里内联 `p.is_dir()`/`is_file()`，再分别上传目录或文件 |
| sessionLog:openDir | electron/ipc/settings/workspace.ts:90 | 打开会话日志目录 | — | 未实现 | 没找到 session log 功能（搜过 `session_log`/`log_dir`/`会话日志`） |
| shell:openExternal | electron/ipc/registerStoreHandlers.ts:391 | 用浏览器打开 http(s) 链接 | — | 未实现? | 没找到 `cx.open_url`、`opener` 或 ShellExecute 调用；可能因为目前没有外链入口 |
| shell:openPath | electron/ipc/registerStoreHandlers.ts:377 | 用系统默认程序打开本地文件/目录 | — | 未实现 | 只有 “在资源管理器中显示”（explorer /select），没有用默认程序打开 |
| shell:showItemInFolder | electron/ipc/registerStoreHandlers.ts:384 | 在资源管理器中定位文件 | crates/lc-backend/src/ssh_sftp.rs:1276 | 已实现 | `explorer /select,`，只在 Windows 生效，其他平台是空操作；没有 `isSafeLocalPath` 校验 |
| store:deleteConnection | electron/ipc/registerStoreHandlers.ts:153 | 删除连接，并清理监控告警规则、该连接的 SFTP 书签，广播书签变更 | crates/lc-backend/src/store.rs:875 | 部分 | 只删 document（UI 入口 views_connections.rs:2562）。不清理 `sftp-bookmarks:{id}` singleton，也没看到监控告警规则联动清理 |
| store:deleteGroup | electron/ipc/registerStoreHandlers.ts:318 | 删除分组：子分组挂到上级，连接回落到默认分组，并保证至少一个默认分组 | apps/gpui-app/src/views_connections.rs:2970 | 有差异 | 子分组上提一致。连接的 `group` 被设成 None（未分组），而不是回落到默认分组。默认分组在 UI 里不能删，但没有“保证至少一个分组/重选默认”的逻辑 |
| store:deleteSavedCredential | electron/ipc/registerStoreHandlers.ts:254 | 删除已保存凭据 | crates/lc-store/src/db.rs:19 | 未实现 | 只定义了集合常量 `saved-credentials` 和 `SavedCredential` 类型（lc-protocol/src/connection.rs:178），没有 CRUD 和 UI |
| store:exportConnections | electron/ipc/registerConnectionsExportHandlers.ts:18 | 导出连接 JSON（可选含明文密钥），格式 `{version,exportedAt,includeSecrets,connections,groups}` | apps/gpui-app/src/views_connections.rs:3026 | 部分 | 只导出脱敏数据 `{version:1,groups,connections}`，没有 includeSecrets 选项，缺 `exportedAt`/`includeSecrets` 字段；默认文件名为 `liteconnect-connections.json`。顶层结构能被 Electron 的导入读取 |
| store:getConnectionPassword | electron/ipc/registerStoreHandlers.ts:205 | 返回单个连接的解密密码 | crates/lc-store/src/db.rs:404 | 有差异(待对齐) | 作者确认非有意改动，需恢复 Electron 行为。现状：没有给 UI 的接口，`get_connection_unsealed` 只在后端连接时使用（ssh_sftp.rs:71） |
| store:getConnections | electron/ipc/registerStoreHandlers.ts:108 | 列出脱敏连接 | crates/lc-backend/src/store.rs:809 | 已实现 | `list_connections_redacted`（db.rs:277），同样清空密钥并设置 `has*` 标记 |
| store:getConnectionSecrets | electron/ipc/registerStoreHandlers.ts:213 | 编辑表单/复制时取四类明文密钥 | apps/gpui-app/src/app.rs:2370 | 有差异(待对齐) | 作者确认非有意改动，需恢复 Electron 行为（编辑表单回填密钥、可复制、可清空）。现状：表单留空，保存时空值表示保留原值（db.rs:302 `save_connection_sealed`），因此无法查看、复制或清空 |
| store:getGroups | electron/ipc/registerStoreHandlers.ts:296 | 列出分组（按树序） | crates/lc-backend/src/store.rs:817 | 已实现 | 按 `sort_order,id` 读取，树形结构在 UI 构建（views_connections.rs `group_subtree_ids`） |
| store:getRendererState | electron/ipc/registerStoreHandlers.ts:266 | 读 `renderer-state:<key>` singleton（DB 草稿/收藏查询/批量历史/SFTP 书签） | crates/lc-backend/src/user_data.rs | 部分 | SFTP 书签和 DB 收藏查询已读写 `renderer-state:*`（Electron 格式），查询历史改用 `db-query-history` 集合。DB 查询草稿和批量命令历史仍未接入 |
| store:getSavedCredentialPassword | electron/ipc/registerStoreHandlers.ts:226 | 取已保存凭据的明文密码 | — | 未实现 | 同上，没有已保存凭据功能 |
| store:getSavedCredentials | electron/ipc/registerStoreHandlers.ts:221 | 列出已保存凭据 | — | 未实现 | 同上 |
| store:importConnections | electron/ipc/registerConnectionsExportHandlers.ts:49 | 导入 JSON：分组按名称+父级合并、ID 重映射，按 host+user+port 去重，返回 imported/skipped 统计 | apps/gpui-app/src/views_connections.rs:3053 | 有差异 | 直接按原 ID 反序列化后 `save_group`/`save_connection`：同 ID 覆盖本地记录，不按名称合并分组，不按 host/user/port 去重，没有 skipped 统计，也不做 `mapImportedSshConnection` 字段规范化（缺 `createdAt`/`updatedAt` 或 `id` 的条目会被静默跳过）。明文密钥（Electron includeSecrets 导出）会被重新加密，这点兼容 |
| store:importSshConfig | electron/ipc/registerConnectionsExportHandlers.ts:73 | 导入 ~/.ssh/config 主机并导入 ~/.ssh/known_hosts | — | 未实现 | 没找到 ssh_config 解析和 known_hosts 文件导入 |
| store:isEncryptionAvailable | electron/ipc/registerStoreHandlers.ts:262 | safeStorage 是否可用 | crates/lc-store/src/safe_storage.rs:86 | 部分 | `SecretProtector::is_available()`（DPAPI）存在，`seal_secret` 不可用时直接报错（fail closed），但 UI 没有可用性提示 |
| store:migrateRendererState | electron/ipc/registerStoreHandlers.ts:279 | 把渲染端 localStorage 旧数据迁移进 SQLite | — | 不适用 | 原生应用没有 localStorage。但从 Electron 的 `renderer-state:*` 迁到 Rust 键的数据迁移同样缺失（见 getRendererState） |
| store:reorderConnections | electron/ipc/registerStoreHandlers.ts:180 | 按部分 ID 列表重排，保留其他连接在主数组中的位置，再整体重编 order | apps/gpui-app/src/app.rs:6824 | 有差异 | 拖拽后只把当前可见子集重编为 0..n 并逐条保存，可能和其他分组/过滤外连接的 order 重叠（排序退化为按 id 打破平局）。只在默认排序模式生效 |
| store:reorderGroups | electron/ipc/registerStoreHandlers.ts:326 | 按完整 ID 列表重编分组 order | apps/gpui-app/src/views_connections.rs:2665 | 有差异 | 改成右键菜单“上移/下移”同级交换，并对同级重编 order，不支持任意拖拽排序。持久化字段一致 |
| store:saveConnection | electron/ipc/registerStoreHandlers.ts:113 | 校验后保存连接，密钥用 safeStorage 加密 | crates/lc-backend/src/store.rs:841 | 部分 | `save_connection_sealed` 会加密四类密钥，留空的密钥保留原值。缺少 host/username/port/UUID/X11 输入校验（只校验 id 非空），UI 表单（app.rs:3651）没有跳板机、端口转发、agent 字段。新密钥写成原始 DPAPI blob（不是 v10 格式） |
| store:saveGroup | electron/ipc/registerStoreHandlers.ts:301 | 校验名称、父级存在、防止成环后保存分组 | crates/lc-backend/src/store.rs:825 | 部分 | 后端只校验 id 非空，父级存在性和成环检查靠 UI 层（新建/重命名在 app.rs:3073/3095） |
| store:saveSavedCredential | electron/ipc/registerStoreHandlers.ts:234 | 新建/更新已保存凭据（加密密码） | — | 未实现 | 同上，没有已保存凭据功能 |
| store:setConnectionPinned | electron/ipc/registerStoreHandlers.ts:197 | 设置置顶 | crates/lc-backend/src/store.rs:868 | 已实现 | `toggle_pin`：取反后经 sealed 保存，原密钥会保留 |
| store:setDefaultGroup | electron/ipc/registerStoreHandlers.ts:334 | 设置唯一默认分组（传 null 时重新确保有默认分组） | apps/gpui-app/src/app.rs:3113 | 已实现 | 逐个 `save_group` 切换 `is_default`。不支持 null 分支 |
| store:setRendererState | electron/ipc/registerStoreHandlers.ts:271 | 写/删 `renderer-state:<key>` | crates/lc-backend/src/user_data.rs | 部分 | 同 getRendererState。书签保存时保留 Electron 的 id、名称和时间戳；收藏查询保留 `createdAt` |
| store:updateConnectionGroup | electron/ipc/registerStoreHandlers.ts:189 | 改连接分组；空值或无效值回落到默认分组 | apps/gpui-app/src/app.rs:2386 | 有差异 | 通过 `save_connection` 修改 `group`，允许 None（未分组），不校验分组是否存在，也不回落到默认分组 |
| updater:cancel-download | electron/ipc/registerUpdaterHandlers.ts:267 | 取消下载更新 | — | 未实现 | 没有自动更新模块（搜过 updater/update_check/self_update/更新） |
| updater:check | electron/ipc/registerUpdaterHandlers.ts:240 | 检查更新（20s 超时，有可用版本时自动下载） | — | 未实现 | 同上；启动 8s 后的自动检查也缺失 |
| updater:download | electron/ipc/registerUpdaterHandlers.ts:252 | 下载更新 | — | 未实现 | 同上 |
| updater:install | electron/ipc/registerUpdaterHandlers.ts:275 | 退出并安装 | — | 未实现 | 同上 |
| updater:skipVersion | electron/ipc/registerUpdaterHandlers.ts:281 | 跳过某个版本 | — | 未实现 | 同上 |
| updater:status | electron/ipc/registerUpdaterHandlers.ts:238 | 查询当前更新状态 | — | 未实现 | 同上 |
| window:focusMain | electron/ipc/registerWindowHandlers.ts:51 | 从 DB 窗口聚焦/恢复主窗口 | — | 不适用 | Rust 是单窗口（main.rs:60 只调用一次 `open_window`），没有独立 DB 窗口，不需要回到主窗口 |
| window:openConnection | electron/ipc/registerWindowHandlers.ts:62 | 把某个连接打开到独立的分离窗口（已存在则复用） | — | 未实现 | 没有多窗口或分离会话窗口 |
| window:openDatabase | electron/ipc/registerWindowHandlers.ts:26 | 打开/复用独立的 DB 窗口 | apps/gpui-app/src/app.rs:52 | 有差异 | 改成同一窗口内切换 `AppMode::Database`，不是独立窗口 |

## 要点

- **（已解决：首次启动自动导入，见 `crates/lc-backend/src/data_dir.rs`）数据目录不共享，也没有自动迁移**：Rust 打开 `%APPDATA%\com.liteconnect.rust-exp\liteconnect.sqlite`（crates/lc-backend/src/lib.rs:586），Electron 的数据在 `%APPDATA%\lite-connect\liteconnect.sqlite`。首次启动不会复制或导入 Electron 数据库，用户已有的连接、分组、known hosts 都看不到。只有手动复制 sqlite 文件或用 JSON 导入才能拿到。
- **加密密钥能解密**：`ElectronCompatibleProtector` 会读取 `%APPDATA%\lite-connect\Local State` 的 `os_crypt.encrypted_key`，并解密 v10/v11 AES-GCM 密文（crates/lc-store/src/safe_storage.rs:126、crates/lc-backend/src/store.rs:2036），有单元测试。所以只要 sqlite 文件被搬过来，密钥是可用的。新写入的密钥是原始 DPAPI 格式。
- **（已部分解决，见 `crates/lc-backend/src/user_data.rs`；草稿和批量命令历史仍未接入）renderer-state 数据不兼容**：Electron 把 SFTP 书签、DB 收藏查询和草稿、批量命令历史存在 `renderer-state:*` singleton，DB 查询历史存在 `db-query-history` 集合。Rust 用的是 `sftp-bookmarks:{id}`、`db-saved-queries`、`db-query-history`（singleton）。即使共用一个数据库，这些数据也读不到。
- **JSON 导入的语义不同**：按原 ID 覆盖本地记录，不按名称合并分组，不按 host/user/port 去重，不做字段规范化，没有 skipped 统计。导出只有脱敏版，没有“含密钥”导出。
- **以下功能整块缺失**：已保存凭据的 5 个通道、`importSshConfig`（含 known_hosts 导入）、自动更新的 6 个通道、`readPrivateKey`（只能粘贴私钥）、多窗口（`openConnection`）。
- **分组和连接的业务规则变弱**：删除分组或改分组时，连接变成“未分组”，而不是回落到默认分组。连接排序只对可见子集重编 order，可能和其他连接的 order 重叠。后端几乎不做输入校验（host/port/UUID、分组父级成环）。
- **删除连接后有残留**：不清理该连接的 SFTP 书签 singleton。
- **安全边界和小差异**：编辑表单不再回显或下发明文密钥（疑似改进），代价是无法清空已有的密码或私钥。版本号写死为 v1.0.22。没有 %TEMP% 拖放拦截。没有 i18n 和 locale 同步。没有 shell openPath/openExternal。

## 设置


Rust 侧设置统一存于 SQLite 单例 `settings`（与 Electron `SINGLETONS.settings` 同名同结构 JSON）：读 `crates/lc-backend/src/store.rs:927` `load_preferences`，写 `crates/lc-backend/src/store.rs:1039` `save_preferences`（合并写入，保留未知键）。结构体 `AppPreferences` 见 `crates/lc-backend/src/lib.rs:49`，默认值 `crates/lc-backend/src/lib.rs:75-100`。

| 通道 | Electron 位置 | 用途(键/默认/范围) | Rust 对应 | 状态 | 备注 |
|---|---|---|---|---|---|
| settings:addRecentDownloadPath | electron/ipc/registerDownloadPathHandlers.ts:82 | `recentDownloadPaths`，最近 5 个下载目录，需 strict path | 无 | 未实现 | Rust 无“最近下载目录”列表；SFTP“下载到指定目录”每次弹系统目录选择框（apps/gpui-app/src/views_sftp.rs:2679） |
| settings:exportCommandSnippets | electron/ipc/registerSnippetHandlers.ts:22 | 导出 `commandSnippets` 为 JSON（version/kind/name/command/group/pinned/sendMode/hotkey） | 无 | 未实现 | views_snippets.rs 无导入/导出入口 |
| settings:getAiSettings | electron/ipc/registerAiHandlers.ts:124 | `settings.ai`：providers[]、activeProviderId、activeModel、systemPrompt、temperature、maxToolRounds、contextWindowTokens、toolPermission、approvalNotifications、historyMaxThreads/Messages | crates/lc-backend/src/store.rs:1189 `load_ai_settings_value`、:1351 `load_ai_profile`、:1253 `load_ai_provider_groups`；apps/gpui-app/src/app.rs:500-502 | 部分 | 读取同一 `settings.ai` 并解密 apiKey（兼容 Electron）；但只用到当前 provider 的 protocol/baseUrl/apiKey/model 与 provider 列表。temperature、maxToolRounds、history 上限、systemPrompt、approvalNotifications 均未读取；toolPermission 仅内存态（app.rs:895 默认 AutoExec） |
| settings:getAll | electron/ipc/settings/workspace.ts:14 | 返回全部设置快照（含 migrations） | crates/lc-backend/src/store.rs:927 `load_preferences`（app 启动时载入 `self.prefs`） | 部分 | 只解析约 22 个键（主题、终端字体、下载、DB、SFTP、重连、监控、X11、gpui 专有键），其余 Electron 键被忽略 |
| settings:getAppBackground | electron/ipc/settings/appearance.ts:15 | `appBackground` {fileName, fit=cover(cover/contain/fill), overlay=55(0–90)} | 无 | 未实现 | 无壁纸功能 |
| settings:getAutoReconnectEnabled | electron/ipc/settings/network.ts:73 | `autoReconnectEnabled`，默认 true | store.rs:1013（兼读 `autoReconnect`）；lib.rs:96 默认 true；UI views_settings.rs:1447；消费 apps/gpui-app/src/app.rs:609 | 已实现 | 同键同默认；Rust 额外写入冗余键 `autoReconnect`（store.rs:1110） |
| settings:getAutoReconnectMaxRetries | electron/ipc/settings/network.ts:85 | `autoReconnectMaxRetries`，默认 5，范围 0–20 | crates/lc-backend/src/settings.rs `auto_reconnect_max_retries`；app.rs 重连逻辑读取 | 已实现 | 默认 5，范围 0–20，负数回退默认、超上限截断，与 Electron 一致。网络设置页提供 3/5/10/20 次；关闭重连用开关 |
| settings:getAutoUpdateEnabled | electron/ipc/settings/workspace.ts:96 | `autoUpdateEnabled`，默认 false | 无 | 未实现 | Rust 无自动更新机制 |
| settings:getBundledX11InstallerStatus | electron/ipc/settings/x11.ts:158 | 检查打包的 VcXsrv 安装程序是否存在 | 无 | 未实现 | Rust 未打包 VcXsrv 安装器；仅检测本机已有 X Server（crates/lc-ssh/src/x11.rs:277） |
| settings:getCommandSnippets | electron/ipc/registerSnippetHandlers.ts:12 | `settings.commandSnippets`（≤200 条；id/name/command/group/pinned/sortOrder/sendMode/hotkey/useCount/…） | crates/lc-backend/src/settings.rs `load_snippets` | 部分 | 已改为读写 ``settings.commandSnippets``（兼读旧的 ``command-snippets``），Electron 的片段可见。UI 仍只编辑名称和命令，分组/置顶/快捷键/发送方式不可编辑 |
| settings:getConfiguredDownloadPath | electron/ipc/registerDownloadPathHandlers.ts:22 | `downloadPath` 原值，空=系统默认 | store.rs:970 → `prefs.download_dir`；UI views_settings.rs:1030 | 已实现 | 空串表示系统下载目录，语义一致 |
| settings:getConnectionUsageStatsEnabled | electron/ipc/settings/network.ts:59 | `connectionUsageStatsEnabled`，默认 true（控制 useCount/lastConnectedAt 记录） | 无 | 未实现 | 无开关；Rust 不递增 use_count，仅在内存设 last_connected_at（app.rs:1043） |
| settings:getDbConfirmDangerousSql | electron/ipc/settings/database.ts:36 | `dbConfirmDangerousSql`，默认 true | store.rs:995；lib.rs:93；UI views_settings.rs:1286/1348；消费 apps/gpui-app/src/views_db/mod.rs:1302 | 已实现 |  |
| settings:getDbDefaultMaxRows | electron/ipc/settings/database.ts:54 | `dbDefaultMaxRows`，默认 1000，1–100000 | crates/lc-backend/src/settings.rs `db_max_rows` | 已实现 | 默认 1000，范围 1–100000，与 Electron 一致（原为 100–50000） |
| settings:getDbDefaultQueryTimeoutSec | electron/ipc/settings/database.ts:66 | `dbDefaultQueryTimeoutSec`，默认 120，1–600 | crates/lc-backend/src/settings.rs `db_timeout_secs`（兼读 `dbDefaultTimeoutSec`） | 已实现 | 默认 120，范围 1–600，与 Electron 一致（原为默认 30、5–300） |
| settings:getDbDefaultRunScope | electron/ipc/settings/database.ts:78 | `dbDefaultRunScope`，默认 smart（smart/selection/statement/all） | 无 | 未实现 | 无运行范围设置 |
| settings:getDbFontFamily | electron/ipc/settings/database.ts:7 | `dbFontFamily`，默认 Cascadia Code 等等宽栈 | 无 | 未实现 | DB 模块用全局等宽字体 |
| settings:getDbFontSize | electron/ipc/settings/database.ts:19 | `dbFontSize`，默认 13，10–24 | 无 | 未实现 |  |
| settings:getDbPageSize | electron/ipc/settings/database.ts:31 | `dbPageSize`，默认 100，取值 {50,100,200,500} | crates/lc-backend/src/settings.rs `db_page_size` | 已实现 | 只接受 50/100/200/500，其他值回退 100，与 Electron 一致（原为 10–1000 截断） |
| settings:getDefaultDownloadPath | electron/ipc/registerDownloadPathHandlers.ts:17 | 系统 Downloads 目录 | `dirs::download_dir()`：views_settings.rs:1031、crates/lc-backend/src/ssh_sftp.rs:881 | 已实现 | 原生直接调用 dirs，无需通道 |
| settings:getDirTransferConcurrency | electron/ipc/registerDownloadPathHandlers.ts:57 | `dirTransferConcurrency`，默认 3，1–8 | store.rs:1006（兼读 `sftpDirConcurrency`）clamp 1–8；UI views_settings.rs:1064（1/2/3/5）；消费 crates/lc-backend/src/ssh_sftp.rs:887-912、:1034、:1176 | 部分 | 存储/消费一致；UI 只有 1/2/3/5 四档，缺 4、6、7、8 |
| settings:getDirTransferFailPolicy | electron/ipc/registerDownloadPathHandlers.ts:67 | `dirTransferFailPolicy`，默认 stop（stop/continue） | 无 | 未实现 | 目录传输单文件失败策略不可配 |
| settings:getDownloadConflictStrategy | electron/ipc/registerDownloadPathHandlers.ts:47 | `downloadConflictStrategy`，默认 rename（overwrite/skip/rename） | store.rs:999（兼读 `sftpConflictStrategy`）；lib.rs:94 默认 `ask`；UI views_settings.rs:1040（ask/overwrite/skip/rename）；消费 views_sftp.rs:2689、ssh_sftp.rs:887-901 | 有差异(有意改进) | 作者确认保留 `ask` 并设为默认（Electron 默认 rename）。**下面的 bug 已修复**：后端遇到 `ask` 且本地有同名文件时发送 `UiEvent::SftpDownloadConflict`，所有单文件下载入口都会弹窗，多个冲突排队逐个处理；缺键时的回退改为 `ask`。修复前的情况：只有"下载到…"（views_sftp.rs:2700）会处理 `ask`；普通下载 `download_sftp_file`（ssh_sftp.rs:878，被 app.rs:3408/3445、views_sftp.rs:1952/2669 调用）把 `ask` 传给 `resolve_download_dest`，落到 `_` 分支（ssh_sftp.rs:1600）**直接覆盖本地同名文件**。缺键时回退 `overwrite`（ssh_sftp.rs:901），与默认 `ask` 和 Electron 的 rename 都不一致。目录下载把 `ask` 当 rename（ssh_sftp.rs:1177）。Electron 读到 `ask` 会回退成 rename |
| settings:getDownloadPath | electron/ipc/registerDownloadPathHandlers.ts:12 | 生效下载目录 = downloadPath 或系统 Downloads | crates/lc-backend/src/ssh_sftp.rs:878-883 | 已实现 |  |
| settings:getFancyCursorEnabled | electron/ipc/settings/appearance.ts:66 | `fancyCursorEnabled`，默认 false | 无 | 不适用 | DOM 装饰鼠标光标特效，原生 GPUI 未提供也无必要 |
| settings:getFancyCursorStyle | electron/ipc/settings/appearance.ts:80 | `fancyCursorStyle`，默认 ring（ring/dot/trail/cross） | 无 | 不适用 | 同上 |
| settings:getLatencyEnabled | electron/ipc/settings/network.ts:31 | `latencyEnabled`，默认 true（会话延迟探测） | 无（crates/lc-ssh/src/monitor.rs:175 `measure_ssh_latency` 存在但无调用者） | 未实现 | 延迟测量函数未接入 UI |
| settings:getLatencyIntervalMs | electron/ipc/settings/network.ts:45 | `latencyIntervalMs`，默认 10000，1000–60000 | 无 | 未实现 |  |
| settings:getMonitorEnabled | electron/ipc/settings/network.ts:98 | `monitorEnabled`，默认 true | store.rs:1019；lib.rs:97；UI views_settings.rs:1461/1467；消费 apps/gpui-app/src/app.rs:3569 | 已实现 |  |
| settings:getMonitorIntervalMs | electron/ipc/settings/network.ts:113 | `monitorIntervalMs`，默认 5000，2000–30000 | crates/lc-backend/src/settings.rs `monitor_interval_ms`；ssh_sftp.rs `start_monitor` 读取 | 已实现 | 默认 5000，范围 2000–30000，低于下限回退默认、超上限截断，与 Electron 一致。修改后下次打开监控生效 |
| settings:getRecentConnections | electron/ipc/settings/network.ts:14 | 由 `recentConnectionIds`（最多 12）得到最近连接列表 | apps/gpui-app/src/quick_connect.rs:43、views_connections.rs:303/372 按 `last_connected_at` 排序/过滤 | 有差异? | 不读 `recentConnectionIds`，改用连接对象的 lastConnectedAt；Rust 仅在内存更新（app.rs:1043），未见持久化 |
| settings:getRecentDownloadPaths | electron/ipc/registerDownloadPathHandlers.ts:77 | `recentDownloadPaths`（≤5） | 无 | 未实现 |  |
| settings:getSkippedUpdateVersion | electron/ipc/settings/workspace.ts:106 | `skippedUpdateVersion`，默认 '' | 无 | 未实现 | 无更新机制 |
| settings:getTerminalCommandSuggestEnabled | electron/ipc/settings/terminal.ts:75 | `terminalCommandSuggestEnabled`，默认 false | crates/lc-backend/src/settings.rs | 一致 | 设置 > 终端 > 命令推荐 |
| settings:getTerminalFontFamily | electron/ipc/settings/terminal.ts:13 | `terminalFontFamily`，默认 'Cascadia Code, Fira Code, Consolas, Courier New, monospace' | store.rs:945（`normalize_font_family`）；lib.rs:80 默认 `MONO_FONT`；UI views_settings.rs:809/835；消费 app.rs:753、2475 | 已实现 | 默认取 lc_ui MONO_FONT，CSS 字体栈需经 normalize 才能用于原生字体 |
| settings:getTerminalFontSize | electron/ipc/settings/terminal.ts:8 | `terminalFontSize`，默认 14，10–24 | store.rs:939 clamp 10–24；lib.rs:79 默认 13.5；UI views_settings.rs:953/981（±1）；消费 app.rs:1035、1480、2480 | 有差异 | 默认 13.5 vs 14（已有键时一致）；Rust 支持小数 |
| settings:getTerminalPalette | electron/ipc/settings/terminal.ts:24 | `terminalPalette`，默认 auto（auto/主题预设/dracula/solarized-dark/monokai） | 无（crates/lc-ui/src/theme.rs:336 按主题明暗选 ANSI 色） | 未实现 | 终端配色跟随 UI 主题，不可单独选择 |
| settings:getTerminalPasteConfirmEnabled | electron/ipc/settings/terminal.ts:47 | `terminalPasteConfirmEnabled`，默认 true | crates/lc-backend/src/settings.rs `terminal_paste_confirm`；apps/gpui-app/src/paste_guard.rs | 已实现 | 默认开启。多行或超过阈值的单行粘贴先弹窗确认，并提示高风险命令（Electron 规则的子集）；超过 64 KB 始终确认 |
| settings:getTerminalPasteConfirmMaxChars | electron/ipc/settings/terminal.ts:58 | `terminalPasteConfirmMaxChars`，默认 400，取值 {100,200,400,800,1600} | crates/lc-backend/src/settings.rs `terminal_paste_confirm_max_chars` | 已实现 | 选项 100/200/400/800/1600，默认 400，其他值回退 400，与 Electron 一致 |
| settings:getTerminalScrollback | electron/ipc/settings/terminal.ts:35 | `terminalScrollback`，默认 5000，2000–20000 | 无 | 未实现 | 回滚行数不可配（终端内部固定值） |
| settings:getWorkspaceRestoreEnabled | electron/ipc/settings/workspace.ts:119 | `workspaceRestoreEnabled`，默认 false | 无 | 未实现 | 无重启恢复标签页 |
| settings:getWorkspaceTabs | electron/ipc/settings/workspace.ts:129 | `workspaceTabs` {version:1, groups(sessionCount 1–8, activeIndex)} | 无（store.rs:973 `gpuiWorkspaceLayout` 仅保存停靠面板布局） | 未实现 | gpuiWorkspaceLayout 是面板布局，与 SSH 标签恢复无关 |
| settings:getX11AutoStartEnabled | electron/ipc/settings/x11.ts:31 | `x11AutoStartEnabled`，默认 true | store.rs:1023（兼读 `x11AutoStart`）；lib.rs:98；UI views_settings.rs:1514/1519；消费 crates/lc-backend/src/ssh_sftp.rs:214-269 → lc-ssh/src/client.rs:194 | 已实现 |  |
| settings:getX11ServerPath | electron/ipc/settings/x11.ts:46 | `x11ServerPath`，默认 ''（trim） | store.rs:1030（兼读 `x11ExecutablePath`）；UI views_settings.rs:1399/1578/1604；消费 ssh_sftp.rs:234-235 | 已实现 |  |
| settings:getX11ServerStatus | electron/ipc/settings/x11.ts:62 | 查询本地 X Server 状态（可执行文件、监听、端口占用等） | views_settings.rs:1391-1395 调 crates/lc-ssh/src/x11.rs:277 `detect_x11_executable` | 部分 | 只检测可执行文件是否存在，无运行/监听状态、无测试连接（testX11Server）和残留进程处理 |
| settings:importCommandSnippets | electron/ipc/registerSnippetHandlers.ts:60 | 从 JSON 导入片段，append/replace | 无 | 未实现 |  |
| settings:installBundledX11Server | electron/ipc/settings/x11.ts:162 | 打开随包 VcXsrv 安装程序 | 无 | 未实现 | 依赖打包资源 |
| settings:openX11SetupGuide | electron/ipc/settings/x11.ts:114 | 打开 https://www.xquartz.org/ | 无 | 未实现 | 实现成本很低 |
| settings:recordRecentConnection | electron/ipc/settings/network.ts:18 | 写 `recentConnectionIds`（≤12），按开关递增 connection useCount/lastConnectedAt | apps/gpui-app/src/app.rs:1043 仅内存设 `last_connected_at` | 部分? | 不写 recentConnectionIds，不递增 useCount，未见持久化 |
| settings:selectAppBackgroundImage | electron/ipc/settings/appearance.ts:20 | 选择壁纸图片（png/jpg/webp/gif/bmp，有大小上限） | 无 | 未实现 |  |
| settings:selectDirectory | electron/ipc/registerDownloadPathHandlers.ts:35 | 系统目录选择对话框 | `cx.prompt_for_paths`：views_settings.rs:1147、views_sftp.rs:2679 | 已实现 | 原生 API 直接调用 |
| settings:selectX11ServerExecutable | electron/ipc/settings/x11.ts:178 | 选择 X Server exe | views_settings.rs:1565 `prompt_for_paths` | 已实现 |  |
| settings:setAiSettings | electron/ipc/registerAiHandlers.ts:134 | 校验并写 `settings.ai`（加密 apiKey），history 上限变化时裁剪历史 | crates/lc-backend/src/store.rs:1402 `save_ai_profile`；UI apps/gpui-app/src/views_ai.rs:5533/5688/6119 | 部分 | 只改当前 provider 的 protocol/baseUrl/apiKey/model；无 temperature、systemPrompt、maxToolRounds、history 上限、多 provider 增删的完整编辑（?）；不做历史裁剪。apiKey 以 Electron 兼容方式加密 |
| settings:setAutoReconnectEnabled | electron/ipc/settings/network.ts:78 | 同 get；即时通知运行时 | views_settings.rs:1453 → save_preferences store.rs:1109 | 已实现 | 内存 prefs 即时生效 |
| settings:setAutoReconnectMaxRetries | electron/ipc/settings/network.ts:90 | 0–20 clamp | crates/lc-backend/src/settings.rs `write_json`；views_settings.rs 网络页 | 已实现 | 同上 |
| settings:setAutoUpdateEnabled | electron/ipc/settings/workspace.ts:101 | bool | 无 | 未实现 |  |
| settings:setCommandSnippets | electron/ipc/registerSnippetHandlers.ts:17 | 规范化后写 `settings.commandSnippets`（≤200，name≤80，command≤8000） | crates/lc-backend/src/settings.rs `save_snippets` | 部分 | 按 id 合并保存，保留 group/pinned/sortOrder/sendMode/hotkey/使用统计等字段，补齐 createdAt/updatedAt。片段导入导出仍未实现 |
| settings:setConnectionUsageStatsEnabled | electron/ipc/settings/network.ts:64 | bool | 无 | 未实现 |  |
| settings:setDbConfirmDangerousSql | electron/ipc/settings/database.ts:41 | bool | views_settings.rs:1348 → store.rs:1096 | 已实现 |  |
| settings:setDbDefaultMaxRows | electron/ipc/settings/database.ts:59 | 1–100000 | crates/lc-backend/src/settings.rs `write_json`；views_settings.rs 数据库页 | 已实现 | UI 提供 500/1000/5000/10000；Electron 写入的其他合法值会保留 |
| settings:setDbDefaultQueryTimeoutSec | electron/ipc/settings/database.ts:71 | 1–600 | crates/lc-backend/src/settings.rs `write_json`；views_settings.rs 数据库页 | 已实现 | UI 提供 15/30/60/120s；Electron 写入的其他合法值会保留 |
| settings:setDbDefaultRunScope | electron/ipc/settings/database.ts:83 | smart/selection/statement/all | 无 | 未实现 |  |
| settings:setDbFontFamily | electron/ipc/settings/database.ts:12 | string | 无 | 未实现 |  |
| settings:setDbFontSize | electron/ipc/settings/database.ts:24 | 10–24 | 无 | 未实现 |  |
| settings:setDbPageSize | electron/ipc/settings/database.ts:47 | {50,100,200,500}，否则 100 | crates/lc-backend/src/settings.rs `write_json`；views_settings.rs 数据库页 | 已实现 | 同上 |
| settings:setDirTransferConcurrency | electron/ipc/registerDownloadPathHandlers.ts:62 | 1–8 | views_settings.rs:1077 → store.rs:1107（并写 `sftpDirConcurrency`） | 部分 | UI 仅 1/2/3/5 |
| settings:setDirTransferFailPolicy | electron/ipc/registerDownloadPathHandlers.ts:72 | stop/continue | 无 | 未实现 |  |
| settings:setDownloadConflictStrategy | electron/ipc/registerDownloadPathHandlers.ts:52 | 仅 overwrite/skip/rename，否则抛错 | views_settings.rs:1057 → store.rs:1100（并写 `sftpConflictStrategy`） | 有差异(有意改进) | 可以写入 `ask`，Electron 不接受这个值。如果用户回到 Electron，读到 `ask` 会回退成 rename |
| settings:setDownloadPath | electron/ipc/registerDownloadPathHandlers.ts:27 | 空或 strict path | views_settings.rs:1158/1185 → store.rs:1070 | 已实现 | Rust 无 strict path 校验（路径来自系统对话框，风险低） |
| settings:setFancyCursorEnabled | electron/ipc/settings/appearance.ts:71 | bool | 无 | 不适用 | DOM 光标特效 |
| settings:setFancyCursorStyle | electron/ipc/settings/appearance.ts:85 | ring/dot/trail/cross | 无 | 不适用 | 同上 |
| settings:setLatencyEnabled | electron/ipc/settings/network.ts:36 | bool | 无 | 未实现 |  |
| settings:setLatencyIntervalMs | electron/ipc/settings/network.ts:50 | 1000–60000，越界抛错 | 无 | 未实现 |  |
| settings:setMany | electron/ipc/settings/workspace.ts:20 | 批量补丁写入 + locale/监控间隔/重连/X11/托盘/热键等联动 | store.rs:1039 `save_preferences`（每次全量写 AppPreferences 覆盖的键） | 部分 | 只覆盖 AppPreferences 字段；无 locale、托盘、全局热键等联动（这些属其他组时另计）；会额外写入多组冗余旧键 |
| settings:setMonitorEnabled | electron/ipc/settings/network.ts:103 | bool，通知运行时 | views_settings.rs:1467 → store.rs:1111 | 已实现 | 关闭后是否立即 stop 正在运行的监控未核实 |
| settings:setMonitorIntervalMs | electron/ipc/settings/network.ts:118 | 2000–30000，越界抛错，重设定时器 | crates/lc-backend/src/settings.rs `write_json`；views_settings.rs 网络页（2/5/10/30s） | 已实现 | 同上 |
| settings:setSkippedUpdateVersion | electron/ipc/settings/workspace.ts:111 | 非空 string | 无 | 未实现 |  |
| settings:setTerminalCommandSuggestEnabled | electron/ipc/settings/terminal.ts:80 | bool | crates/lc-backend/src/settings.rs | 一致 |  |
| settings:setTerminalFontFamily | electron/ipc/settings/terminal.ts:18 | string，空→默认栈 | views_settings.rs:835 → store.rs:1053 | 已实现 |  |
| settings:setTerminalFontSize | electron/ipc/settings/terminal.ts:86 | 10–24，越界抛错 | views_settings.rs:953/981 clamp 10–24 → app.rs:2490 → store.rs:1049 | 已实现 | 范围一致，默认值差异见 get |
| settings:setTerminalPalette | electron/ipc/settings/terminal.ts:29 | string | 无 | 未实现 |  |
| settings:setTerminalPasteConfirmEnabled | electron/ipc/settings/terminal.ts:52 | bool | views_settings.rs 终端页“粘贴保护” | 已实现 | 同上 |
| settings:setTerminalPasteConfirmMaxChars | electron/ipc/settings/terminal.ts:63 | 仅 {100,200,400,800,1600} | views_settings.rs 终端页“单行确认阈值” | 已实现 | 同上 |
| settings:setTerminalScrollback | electron/ipc/settings/terminal.ts:40 | 2000–20000 | 无 | 未实现 |  |
| settings:setWorkspaceRestoreEnabled | electron/ipc/settings/workspace.ts:124 | bool | 无 | 未实现 |  |
| settings:setWorkspaceTabs | electron/ipc/settings/workspace.ts:134 | 对象或 null | 无 | 未实现 |  |
| settings:setX11AutoStartEnabled | electron/ipc/settings/x11.ts:36 | bool，重配 X11 服务 | views_settings.rs:1519 → store.rs:1112；下次连接时 ssh_sftp.rs:214 读取 | 已实现 |  |
| settings:setX11ServerPath | electron/ipc/settings/x11.ts:51 | string（trim） | views_settings.rs:1578/1604 → store.rs:1115 | 已实现 |  |
| settings:switchAiModel | electron/ipc/registerAiHandlers.ts:145 | 设 `ai.activeProviderId` + `ai.activeModel` | crates/lc-backend/src/store.rs:1313 `switch_ai_provider_model`；UI views_ai.rs:5616 | 已实现 | 同键语义 |

## 要点

- **用户设置迁移**：Rust 数据库在 `%APPDATA%\com.liteconnect.rust-exp\liteconnect.sqlite`（crates/lc-backend/src/lib.rs:586-590），Electron 数据在 `%APPDATA%\lite-connect\`。两边 SQLite 格式兼容（同一 `settings` 单例和键名），Rust 也会读取 Electron 的 `Local State` 主密钥来解密（crates/lc-backend/src/store.rs:2036）。但 Rust 不会自动导入或复制 Electron 的 sqlite，用户手动复制文件后才能沿用旧设置。
- **命令片段不兼容**：Electron 存于 `settings.commandSnippets`，Rust 读写独立单例 `command-snippets`（store.rs:1142/1177），而且只保留 id/name/command。迁移后用户的片段会消失，Rust 写回时会丢掉 group/pinned/hotkey 等字段。
- **终端安全/体验设置整组缺失**：粘贴确认（开关+阈值）、回滚行数、终端配色、命令建议均未实现。粘贴确认缺失会让多行粘贴直接执行，风险最高。
- **网络运行参数被硬编码**：监控间隔固定 3000ms（ssh_sftp.rs:325，Electron 默认 5000 且可调 2–30s），重连次数固定 3（app.rs:629，Electron 默认 5、0–20），延迟探测未接入（monitor.rs:175 无调用者）。
- **DB 默认值不同**：查询超时默认 30s/范围 5–300（Electron 120s/1–600），最大行数 clamp 100–50000（Electron 1–100000）。从 Electron 迁来的超范围值会被静默改写。
- **SFTP 冲突策略**：Rust 新增 `ask` 并设为默认，看起来是有意改进。但 backend 缺键时回退 `overwrite`（ssh_sftp.rs:899），与 prefs 默认 `ask` 不一致；写入 `ask` 后，Electron 读取时会回退到 rename。
- **工作区/更新/壁纸/最近目录未移植**：workspaceRestore/workspaceTabs、autoUpdate/skippedUpdate、appBackground、recentDownloadPaths、dirTransferFailPolicy、db 字体与 runScope 均无对应实现。fancyCursor 属于 DOM 特效，判为不适用。
- `save_preferences` 每次都写一批冗余旧键（autoReconnect、x11AutoStart、x11ExecutablePath、sftpConflictStrategy、sftpDirConcurrency、dbDefaultTimeoutSec），会污染共享的 settings 单例，但不影响 Electron 读取。

## 数据库 / Docker


引擎范围：main 支持 mysql / postgres / oracle（`electron/db/types.ts:35`）；Rust `lc-db` 同样三种（sqlx mysql/postgres + 未提交的 `crates/lc-db/src/oracle.rs`，`crates/lc-db/src/types.rs:8`）。

| 通道 | Electron 位置 | 用途 | Rust 对应 | 状态 | 备注 |
|---|---|---|---|---|---|
| db:assessSqlRisk | electron/ipc/registerDbHandlers.ts:469 | 词法评估危险 SQL（`shared/sqlRisk.ts`），返回 level none/high/uncertain + kinds | crates/lc-db/src/sql_util.rs:386 `is_dangerous_sql`；调用 apps/gpui-app/src/views_db/mod.rs:1302 | 有差异 | Rust 只返回 bool。规则差异：Rust 额外把 ALTER 算危险；不处理 `WITH … DELETE/UPDATE`（CTE 外层写语句无 WHERE 不报）；没有 uncertain（未闭合字符串/注释不提示）；语句内部注释不剥离（`-- where`、`#` 注释里的 WHERE 会被当成有 WHERE，漏报）；无 multi_statement 标记 |
| db:cancelExport | electron/ipc/registerDbHandlers.ts:502 | 取消流式导出 | 无（crates/lc-db/src/manager.rs:914 `export_table_csv` 无取消令牌） | 未实现 | |
| db:cancelQuery | electron/ipc/registerDbHandlers.ts:405 | 取消运行中查询（MySQL `KILL QUERY`、PG `pg_cancel_backend`、Oracle 驱动取消） | crates/lc-db/src/manager.rs `query` / `ServerQuery` | 部分 | MySQL 发送 `KILL QUERY <连接id>`、PG 发送 `pg_cancel_backend(pid)`，超时同样处理；随后最多等 3 秒让语句返回，连接保持干净。事务内取消会关闭该事务连接（不再放回连接池）。Oracle 仍只取消本地任务 |
| db:cancelSqlScript | electron/ipc/registerDbHandlers.ts:162 | 取消 SQL 脚本导入任务 | crates/lc-backend/src/docker_db.rs:786；crates/lc-db/src/manager.rs:797 | 已实现 | 语句间及执行中 select 取消；同样为客户端侧取消。Oracle 取消时回滚 |
| db:clearQueryHistory | electron/ipc/registerDbHandlers.ts:556 | 清空查询历史（可按 connectionId） | apps/gpui-app/src/views_db/query_tab.rs:1003 → crates/lc-backend/src/store.rs:2028 | 部分 | 只能全部清空，无按连接清空；写入位置与 Electron 不同（见 listQueryHistory） |
| db:commitTransaction | electron/ipc/registerDbHandlers.ts:444 | 提交 clientKey 对应事务 | crates/lc-db/src/manager.rs:324；crates/lc-backend/src/docker_db.rs:485 | 已实现 | 以 tab_id 作为 tx_id；三引擎均支持；不返回 DbTransactionState，改为 UiEvent::DbTxChanged |
| db:connect | electron/ipc/registerDbHandlers.ts:215 | 按保存配置建立 DB 会话（含 SSH 隧道、SSL） | crates/lc-backend/src/docker_db.rs:252；crates/lc-db/src/manager.rs:147；crates/lc-db/src/tunnel.rs:16 | 部分 | SSH 隧道要求绑定的 SSH 主机已在应用中连接（复用现有 SSH 会话，否则报“请先连接绑定的 SSH 主机”）；Electron 自行用 credentialStore 建独立 SSH 客户端（含跳板机）。配置无 sslOptions(CA/cert)、extraOptions（types.rs:28）；无 db:sessionLost / takePendingSessionLost 隧道断开通知 |
| db:deleteConnection | electron/ipc/registerDbHandlers.ts:74 | 断开该连接所有会话并删除配置 | crates/lc-backend/src/store.rs:1989 | 已实现 | 断开为异步 spawn，删除不等待断开完成 |
| db:disconnect | electron/ipc/registerDbHandlers.ts:237 | 断开会话 | crates/lc-db/src/manager.rs:217；crates/lc-backend/src/docker_db.rs:321 | 已实现 | 断开前回滚该会话事务 |
| db:disconnectByConnectionId | electron/ipc/registerDbHandlers.ts:242 | 按连接 ID 断开所有会话 | crates/lc-db/src/manager.rs:229 | 已实现 | |
| db:dropObject | electron/ipc/registerDbHandlers.ts:355 | 删除库/表；删库后清理保存的默认库 | crates/lc-db/src/manager.rs:689；crates/lc-backend/src/docker_db.rs:666 | 部分 | 三引擎均实现（oracle.rs:885）；删库后不清理连接配置里的 database/defaultQueryDatabase（Electron `clearDroppedDefault`），也无 savedDefaultUpdateFailed |
| db:explain | electron/ipc/registerDbHandlers.ts:411 | 按引擎生成 EXPLAIN（PG `EXPLAIN (ANALYZE false…)`、Oracle `EXPLAIN PLAN FOR`、MySQL `EXPLAIN`），maxRows 500 / 60s | apps/gpui-app/src/views_db/mod.rs:1312 | 部分 | Rust 一律 `EXPLAIN <sql>`，Oracle 不支持该语法会失败；超时用 tab 设置而非固定 60s；maxRows 500 一致 |
| db:exportConnections | electron/ipc/registerDbHandlers.ts:90 | 导出 DB 连接 JSON（可选含密码） | apps/gpui-app/src/views_db/nav.rs:802 | 有差异 | 无 includePassword 选项（密码恒为空）；输出为裸数组 `DbConnectionConfig[]`，Electron 为 `{version, exportedAt, connections}`；不含 sslOptions/order/createdAt |
| db:exportDatabase | electron/ipc/registerDbHandlers.ts:495 | 整库导出：每表 CSV 到目录，或 MySQL SQL dump | 无 | 未实现 | Electron SQL 格式仅 MySQL |
| db:exportTable | electron/ipc/registerDbHandlers.ts:475 | 流式导出表（CSV/JSONL，带过滤，maxRows≤5M，进度事件，可取消） | crates/lc-db/src/manager.rs:914；crates/lc-backend/src/docker_db.rs:794；apps/gpui-app/src/views_db/mod.rs:1647 | 部分 | 仅 CSV，无 JSONL；通过 browse_table 每页 500 行 OFFSET 分页（大表慢、并发写入时可能重复/遗漏）；无行数上限、无进度、无取消。查询结果另有内存 CSV/JSON 导出（query_tab.rs:611/630） |
| db:getConnectionPassword | electron/ipc/registerDbHandlers.ts:62 | 编辑连接时把明文密码回填给渲染层 | apps/gpui-app/src/views_db/mod.rs:2341（密码置空）；crates/lc-store/src/db.rs:573（空密码保留旧值） | 有差异(待对齐) | 作者确认非有意改动，需恢复编辑时回填密码。现状：不把密码传给 UI，编辑时留空表示保留，只在后端解密（docker_db.rs:198） |
| db:getCreateTable | electron/ipc/registerDbHandlers.ts:287 | 取建表 DDL | crates/lc-db/src/manager.rs:521 | 已实现 | 三引擎；经 load_db_table_structure（docker_db.rs:401）调用，失败时静默为空串 |
| db:getSession | electron/ipc/registerDbHandlers.ts:247 | 取会话信息 | crates/lc-db/src/manager.rs:392 | 已实现 | main 渲染层未调用；Rust UI 用 live_sessions 缓存 |
| db:getTableColumns | electron/ipc/registerDbHandlers.ts:273 | 列信息 | crates/lc-db/src/manager.rs:487 | 已实现 | 三引擎 |
| db:getTableIndexes | electron/ipc/registerDbHandlers.ts:280 | 索引信息 | crates/lc-db/src/manager.rs:504 | 已实现 | 三引擎 |
| db:getTransactionState | electron/ipc/registerDbHandlers.ts:456 | 查询某 clientKey 事务状态 | 无查询接口；UI 状态由 apps/gpui-app/src/views_db/mod.rs:861 事件维护 | 有差异 | 取消/超时后 manager 静默丢弃事务连接（manager.rs:652），UI 的 in_transaction 仍为 true，直到下一条语句报“事务会话已失效” |
| db:importConnections | electron/ipc/registerDbHandlers.ts:111 | 从 JSON 导入 DB 连接（数组或 `{connections}`，按 host/user/port/engine 去重） | apps/gpui-app/src/views_db/nav.rs:823 | 有差异 | 只接受裸数组，Electron 导出的 `{version, connections}` 文件会报“无效格式”；无去重 skipExisting；保留文件中的 id，会覆盖/合并同 id 现有连接；无 name/host 校验 |
| db:listConnections | electron/ipc/registerDbHandlers.ts:52 | 列出 DB 连接（脱敏） | crates/lc-backend/src/store.rs:1926 | 已实现 | 同一 `db-connections` 集合，密码脱敏 |
| db:listDatabases | electron/ipc/registerDbHandlers.ts:252 | 列库 | crates/lc-db/src/manager.rs:447 | 已实现 | Oracle 列 schema |
| db:listGroups | electron/ipc/registerDbHandlers.ts:57 | 分组列表 | apps/gpui-app/src/views_db/nav.rs:71（从连接派生） | 已实现 | 无独立接口，视图内从 connections.group 派生 |
| db:listQueryHistory | electron/ipc/registerDbHandlers.ts:508 | 列查询历史（当前连接置前） | crates/lc-backend/src/store.rs:2019；apps/gpui-app/src/views_db/mod.rs:419 | 有差异 | 存储不兼容：Electron 用 documents 表集合 `db-query-history`（字段 id/at/rowCount/affectedRows/errorSummary/slow/runScope，上限 200，同 SQL+状态去重）；Rust 用 singletons 表 key `db-query-history` 的数组（字段 timestampMs/rows/connectionName，上限 100，无去重）。迁移后旧历史不可见。lc-store 已有兼容的 `list_db_query_history`（crates/lc-store/src/db.rs:675）但未被使用 |
| db:listSshConnections | electron/ipc/registerDbHandlers.ts:167 | 供隧道选择的 SSH 连接列表 | apps/gpui-app/src/views_db/modals.rs:404 | 已实现 | 直接使用应用内 SSH 配置列表 |
| db:listTableInfos | electron/ipc/registerDbHandlers.ts:265 | 表信息列表 | crates/lc-db/src/manager.rs:458；crates/lc-backend/src/docker_db.rs:346 | 已实现 | 三引擎 |
| db:listTables | electron/ipc/registerDbHandlers.ts:257 | 表名列表 | — | 不适用 | main 渲染层未调用；Rust 统一用 list_table_infos |
| db:mergeQueryHistoryLegacy | electron/ipc/registerDbHandlers.ts:565 | 合并渲染层 localStorage 旧历史 | — | 不适用 | Electron 渲染层 localStorage 遗留数据，Rust 无此来源；真正的兼容缺口见 listQueryHistory |
| db:releaseClient | electron/ipc/registerDbHandlers.ts:462 | 释放 tab 绑定的专用连接 | apps/gpui-app/src/views_db/mod.rs:1266（关 tab 时回滚事务） | 有差异 | Rust 非事务查询每次从池取连接，不为 tab 固定连接；会话变量、临时表等跨语句状态不保留（仅事务期间固定连接） |
| db:reorderConnections | electron/ipc/registerDbHandlers.ts:81 | DB 连接排序 | 无 | 未实现 | main 渲染层未调用 dbReorderConnections，影响小 |
| db:rollbackTransaction | electron/ipc/registerDbHandlers.ts:450 | 回滚事务 | crates/lc-db/src/manager.rs:357；crates/lc-backend/src/docker_db.rs:508 | 已实现 | |
| db:saveConnection | electron/ipc/registerDbHandlers.ts:68 | 新建/更新连接（校验、加密密码、order 递增） | crates/lc-backend/src/store.rs:1938；crates/lc-store/src/db.rs:573；apps/gpui-app/src/app.rs:3221 | 部分 | 无 host/username/port 校验；无 sslOptions/extraOptions；新建连接 order 为 0（Electron 为 maxOrder+1）；编辑弹窗提交时 `default_query_database: None`（apps/gpui-app/src/views_db/modals.rs:717），合并写入时可能把已保存的默认查询库覆盖为 null（?） |
| db:selectSqlScript | electron/ipc/registerDbHandlers.ts:133 | 选择 .sql 文件 | apps/gpui-app/src/views_db/mod.rs:1610 | 已实现 | gpui 文件选择框无 .sql 过滤；直接进入执行（runSqlScript 合并） |
| db:setDefaultQueryDatabase | electron/ipc/registerDbHandlers.ts:326 | 设/清默认查询库（校验库存在、配置未变） | apps/gpui-app/src/views_db/modals.rs:1199 | 有差异 | 直接改配置保存，不校验库是否存在，也不检查 profileUpdatedAt 是否过期 |
| db:testConnection | electron/ipc/registerDbHandlers.ts:178 | 测试连接（可用保存密码、SSH 隧道） | crates/lc-backend/src/docker_db.rs:189；crates/lc-db/src/manager.rs:71 | 部分 | 同 connect：隧道需 SSH 主机已连接；无 sslOptions/extraOptions；无输入校验 |
| db:useDatabase | electron/ipc/registerDbHandlers.ts:320 | 切换会话当前库 | 每次查询传 database：crates/lc-db/src/mysql.rs:262（USE）、manager.rs `pg_pool_for_db`（PG 按库建池） | 有差异(待对齐) | 作者确认非有意改动，需恢复会话级切换当前库。现状：没有会话状态，每次查询单独指定库（MySQL 执行 USE，PG 按库建连接池） |
| docker:container-action | electron/ipc/registerDockerHandlers.ts | 容器 start/stop/restart | crates/lc-docker/src/service.rs:133；crates/lc-backend/src/docker_db.rs:34 | 已实现 | 动作集合一致；操作后自动刷新列表 |
| docker:inspect-container | electron/ipc/registerDockerHandlers.ts | 容器详情 | crates/lc-docker/src/service.rs:113；crates/lc-backend/src/docker_db.rs:73 | 已实现 | |
| docker:list-containers | electron/ipc/registerDockerHandlers.ts | 列容器 | crates/lc-docker/src/service.rs:98；crates/lc-backend/src/docker_db.rs:13 | 已实现 | 与 probe 合并为 load_docker；列表错误被吞为空列表 |
| docker:probe | electron/ipc/registerDockerHandlers.ts | 探测 Docker 可用性 | crates/lc-docker/src/service.rs:61 | 已实现 | |
| docker:resize-container-exec | electron/ipc/registerDockerHandlers.ts | 调整 exec 终端尺寸 | crates/lc-docker/src/service.rs:387；crates/lc-backend/src/docker_db.rs:174 | 已实现 | |
| docker:start-container-exec | electron/ipc/registerDockerHandlers.ts | 启动容器 exec（bash/sh） | crates/lc-docker/src/service.rs:285；apps/gpui-app/src/views_docker_monitor.rs:1677 | 已实现 | 初始固定 110x30，随后 resize |
| docker:start-container-logs | electron/ipc/registerDockerHandlers.ts | 启动日志流（tail/follow） | crates/lc-docker/src/service.rs:193；crates/lc-backend/src/docker_db.rs:89 | 已实现 | tail 未限制为 100/200/500/1000 白名单 |
| docker:stop-container-exec | electron/ipc/registerDockerHandlers.ts | 停止 exec | crates/lc-docker/src/service.rs:399 | 已实现 | |
| docker:stop-container-logs | electron/ipc/registerDockerHandlers.ts | 停止日志流 | crates/lc-docker/src/service.rs:276 | 已实现 | |
| docker:write-container-exec | electron/ipc/registerDockerHandlers.ts | 写入 exec 输入 | crates/lc-docker/src/service.rs:375 | 已实现 | |

## 要点

- 查询历史存储不兼容：Electron 写 documents 表 `db-query-history` 集合，Rust 写 singletons 表同名 key，字段名也不同（at/rowCount vs timestampMs/rows），迁移后旧历史全部不可见。`crates/lc-store/src/db.rs:675` 已有兼容读取函数但未接入。
- DB 连接导入/导出格式互不兼容：Rust 导入只认裸数组，读不了 Electron 导出的 `{version, connections}`；Rust 导出也没有包装和 includePassword。
- SSH 隧道模型不同：Rust 复用应用内已连接的 SSH 会话，未连接 SSH 主机就无法连 DB；Electron 独立建 SSH 客户端（含跳板机）并有 sessionLost 通知。Rust 也缺 sslOptions(CA/cert) 和 extraOptions。
- 危险 SQL 规则与 `shared/sqlRisk.ts` 不一致：多了 ALTER，但缺 CTE 外层写语句检测、uncertain 级别和语句内注释剥离，有漏报风险。
- 取消查询只在客户端生效（丢弃 future），不发 KILL QUERY / pg_cancel_backend，服务端语句可能继续运行；事务中取消后 UI 的事务状态与后端不同步。
- 导出缺失较多：无整库导出（CSV 目录 / MySQL SQL dump），表导出只有 CSV，用 OFFSET 分页，无 JSONL、进度和取消。
- Oracle 已接入三引擎（列表、结构、浏览、事务、脚本、删除），但 EXPLAIN 仍用 `EXPLAIN <sql>`，Oracle 会失败；Oracle 建库不支持（与 main 一致性未核实）。
- 事务按 tab 固定连接已实现（mysql/pg/oracle）；非事务查询不固定连接，Electron 的 clientKey/releaseClient 语义（会话变量、临时表跨语句保留）不再存在。

## AI / MCP


Rust 路径相对 `D:\project\liteSSH-rust`；Electron 路径相对 `D:\project\liteSSH`。

| 通道 | Electron 位置 | 用途 | Rust 对应 | 状态 | 备注 |
|---|---|---|---|---|---|
| ai:abortChatStream | electron/ipc/registerAiHandlers.ts:327 | 中止指定 requestId 的流式对话 | `GpuiBackend::abort_ai_stream` crates/lc-backend/src/ai_mcp.rs:1557；UI `abort_active_ai_request` apps/gpui-app/src/app.rs:2586 | 已实现 | 取消令牌贯穿工具执行（ai_mcp.rs:1505 select） |
| ai:answerQuestion | electron/ipc/registerAiHandlers.ts:331 | 回答模型发起的用户提问（ask question 工具） | 无 | 未实现 | Rust 工具集无提问工具（ai_mcp.rs:297-492），无暂停等待用户回答的机制 |
| ai:appendSessionHistory | electron/ipc/registerAiHandlers.ts:277 | 向会话线程 upsert 单条历史记录（含草稿 openAiProtocol） | `persist_ai_history` app.rs:2536 → `save_ai_thread_messages` crates/lc-backend/src/store.rs:1602（整线程重写） | 有差异 | Rust 每次重写整线程而非单条 upsert；不应用 maxThreads/maxMessages 限制；不处理 openAiProtocol 草稿 |
| ai:cancelWorkspaceConnection | electron/ipc/registerSshConnectHandlers.ts:516 | 取消正在进行的 AI 工作区主机连接 | 无独立入口；仅流式请求内 `ensure_host_session` 随 abort 取消 ai_mcp.rs:1393-1408 | 部分 | `ensure_ai_hosts_connected`(ai_mcp.rs:1317) 发起的预连接无法取消 |
| ai:changeConversationHistory | electron/ipc/registerAiHandlers.ts:259 | 对线程执行 archive/restore/delete（运行中拒绝） | `toggle_archive_ai_thread` app.rs:2822、`delete_ai_thread` app.rs:2836 → store.rs:1771/1803 | 部分 | 支持归档/恢复/删除；缺“运行中拒绝”检查（删除前先 abort？）、不写 `ai-history-deleted:` 墓碑键，Electron 旧保存可能“复活”已删线程? |
| ai:chat | electron/ipc/registerAiHandlers.ts:293 | 非流式一次性补全（runAiChatCompletion） | 无（仅 `stream_chat` crates/lc-ai/src/client.rs:44） | 未实现? | 若仅用于标题生成等辅助场景，Rust 以首条消息作标题，影响小 |
| ai:chatStream | electron/ipc/registerAiHandlers.ts:298 | 主流式 Agent 对话：工具调用、审批、后台回复、通知 | `send_ai_agent_stream` ai_mcp.rs:1361；UI `submit_ai_prompt` app.rs:3130 | 部分 | 支持 OpenAI Chat / Responses / Anthropic 三协议（crates/lc-ai/src/provider.rs:9-16）；缺：推理强度（lc-ai 支持 client.rs:683/747，但后端固定 `reasoning_effort: None` ai_mcp.rs:1446；Anthropic thinking 不支持）、上下文压缩（Electron electron/ai/execution/contextCompaction.ts；Rust 仅按模型名估算窗口显示用量 views_ai.rs:677）、工具审批(ask)、按需加载工具组 `load_tools`/pty 工具、审批通知；最多 12 轮、max_output_tokens 固定 4096（ai_mcp.rs:30,1445）；历史回放丢弃 tool_calls（app.rs:2660-2668） |
| ai:clearSessionHistory | electron/ipc/registerAiHandlers.ts:288 | 清空会话历史记录 | 无直接等价；可删除线程 `delete_ai_thread_in_scope` store.rs:1803 | 部分? | 无“清空当前线程”操作 |
| ai:closeWorkspaceConnection | electron/ipc/registerSshConnectHandlers.ts:517 | 关闭 AI 工作区专用 SSH 连接 | `close_ai_workspace` app.rs:2998（仅关闭视图） | 部分 | 不释放 `ai_ssh_sessions` 中的后台连接 |
| ai:createConversation | electron/ipc/registerAiHandlers.ts:207 | 原子新建线程（先抑制旧线程后台回复） | `new_ai_thread` app.rs:2708 + `ensure_ai_scope_for_hosts` store.rs:1871 | 已实现 | 新线程仅在首次保存时落库；重置 `ai_bg_wake_count` |
| ai:exportGroupKnowledge | electron/ipc/registerAiHandlers.ts:106 | 将分组知识文档导出为 .md | 无 | 未实现 | Rust 无分组知识，也无导出 |
| ai:exportKnowledge | electron/ipc/registerAiHandlers.ts:111 | 将服务器知识文档导出为 .md（保存对话框） | 无 | 未实现 | 知识弹窗 views_ai.rs:3536 仅有导入 |
| ai:getConversationSummaries | electron/ipc/registerAiHandlers.ts:171 | 获取会话线程摘要列表 | `list_ai_workspace_threads` store.rs:1497 | 已实现 | 一次性列出 host/workspace/global 全部线程；`global` scope 在 Electron historyScope 中未找到，疑似 Rust 自有? |
| ai:getNotificationSettings | electron/ipc/registerAiScheduleHandlers.ts:23 | 读取定时任务通知设置（webhook 等） | 无 | 未实现 | 依赖 AI 定时任务子系统 |
| ai:getSessionHistory | electron/ipc/registerAiHandlers.ts:160 | 读取当前活动线程消息 | `load_ai_thread_messages` store.rs:1579 | 已实现 | 优先读 `ai-msg-v2:{scope}:{thread}` 集合，回退 v1 内联 |
| ai:getSessionStore | electron/ipc/registerAiHandlers.ts:166 | 读取会话完整 store 并 GC | `list_ai_workspace_threads` + `load_ai_thread_messages` | 部分 | 无 GC/限额裁剪 |
| ai:groupKnowledge | electron/ipc/registerAiHandlers.ts:86 | 管理分组级知识文档 | 无 | 未实现 | Rust 只有单主机知识 store.rs:141 |
| ai:importKnowledgeFile | electron/ipc/registerAiHandlers.ts:226 | 选择本地 Markdown 导入知识（大小/空内容校验） | 知识弹窗导入按钮 apps/gpui-app/src/views_ai.rs:3819 | 部分 | 对话框不限扩展名（提示“Markdown/文本”），直接 `read_to_string` 读取，未见导入前的 .md 扩展名/大小/空内容校验（Electron 有 isAiMarkdownFilePath + KNOWLEDGE_MAX_BYTES）；保存时 store.rs:56 有 200000 字节上限? |
| ai:knowledge | electron/ipc/registerAiHandlers.ts:91 | 主机知识：overview/list/read/setMode/save/delete/restore | `load_host_knowledge`、`save_host_knowledge_doc`、`delete_host_knowledge_doc`、`set_host_knowledge_mode` store.rs:1840-1870；UI app.rs:7496-7690 | 已实现 | 存储键与 Electron 一致（`ai-knowledge:{cid}:{sha256}` store.rs:140-143，集合 `ai-knowledge-documents-v2`）；模式 off/readonly/readwrite 一致（crates/lc-backend/src/lib.rs:112-135）；含修订恢复 app.rs:7652 |
| ai:knowledgeGroups | electron/ipc/registerAiHandlers.ts:81 | 列出知识分组 | 无 | 未实现 | |
| ai:listModels | electron/ipc/registerAiHandlers.ts:153 | 拉取供应商模型列表及能力元数据 | `discover_ai_models` ai_mcp.rs:1271 → `list_models` client.rs:160 | 部分 | 只保留前 24 个 id；解析 context_window（client.rs:223）但无能力解析/别名解析（Electron shared/aiModelCapabilities.ts:39 resolveModelCapabilities） |
| ai:listSchedules | electron/ipc/registerAiScheduleHandlers.ts:12 | 列出 AI 定时任务 | 无 | 未实现 | Rust 仅有单条命令的延迟执行 job（crates/lc-mcp/src/jobs.rs:210 schedule_job），非 AI 计划任务 |
| ai:listWorkspaceConversations | electron/ipc/registerAiHandlers.ts:334 | 按主机列表列出工作区对话（含归档，limit≤50） | `list_ai_workspace_threads` store.rs:1497 | 已实现 | 读取 `host-v1:*`、`ai-workspace-scopes-v1`、`global`；无 limit 上限，归档以字段过滤 |
| ai:openWorkspaceConnection | electron/ipc/registerSshConnectHandlers.ts:507 | 为 AI 工作区打开/复用保存的连接 | `ensure_ai_hosts_connected` ai_mcp.rs:1317 → `ensure_host_session` ai_mcp.rs:200 | 已实现 | 复用已打开的终端会话或建立专用后台连接 |
| ai:openWorkspaceScope | electron/ipc/registerAiHandlers.ts:117 | 打开/创建多主机工作区 scope | `ensure_ai_scope_for_hosts` store.rs:1871；`open_ai_workspace` app.rs:2956 | 已实现 | 共用 `ai-workspace-scopes-v1` 单例 |
| ai:previewHistoryPrune | electron/ipc/registerAiHandlers.ts:129 | 预览历史上限变更将裁剪的数量 | 无 | 未实现 | Rust 无历史上限设置与裁剪 |
| ai:removeSchedule | electron/ipc/registerAiScheduleHandlers.ts:20 | 删除 AI 定时任务 | 无 | 未实现 | |
| ai:resolveToolApproval | electron/ipc/registerAiHandlers.ts:329 | 对待审批工具调用批准/拒绝（可记住、目录级） | crates/lc-backend/src/ai_mcp.rs `resolve_ai_tool_approval` / `wait_for_approval`；views_ai.rs `render_ai_approval_modal` | 部分 | 新增“每次确认”模式并设为默认：非只读命令和 write_file/edit_file/upload_file 执行前弹窗，可“允许执行”“本轮全部允许”“拒绝”（拒绝后模型收到 USER_REJECTED）。尚无跨会话的“记住”和按目录授权 |
| ai:runSchedule | electron/ipc/registerAiScheduleHandlers.ts:21 | 立即运行定时任务 | 无 | 未实现 | |
| ai:saveConversation | electron/ipc/registerAiHandlers.ts:186 | 保存线程消息并选中 | `save_ai_thread_messages` store.rs:1602 | 有差异 | 写入 Electron v2 布局（index 存根 + `ai-msg-v2` 文档，storageVersion=2）；未变化消息保留原文档，变化消息只写 Rust 字段（toolRuns/segments 结构可能与 Electron 不一致?）；无限额裁剪、无“线程已删除不可编辑”检查 |
| ai:saveNotificationSettings | electron/ipc/registerAiScheduleHandlers.ts:24 | 保存通知设置 | 无 | 未实现 | |
| ai:saveSchedule | electron/ipc/registerAiScheduleHandlers.ts:13 | 新建/更新 AI 定时任务（需已保存服务器） | 无 | 未实现 | |
| ai:setSessionStore | electron/ipc/registerAiHandlers.ts:176 | 整体写入会话 store | `save_ai_thread_messages` / `update_ai_thread_meta` store.rs:1602/1771 | 部分 | 无整体写入；按线程写 |
| ai:stopScheduleRun | electron/ipc/registerAiScheduleHandlers.ts:22 | 停止正在运行的定时任务 | 无 | 未实现 | |
| ai:suppressBackgroundReplies | electron/ipc/registerAiHandlers.ts:202 | 抑制某线程后续后台任务自动回复 | 结果回灌 app.rs:1672-1679、`deliver_bg_job_to_ai` app.rs:2633 | 有差异 | Rust 按 scope 匹配（非线程），仅在空闲时回灌且每线程最多 3 次；切换同 scope 线程会注入到当前线程；无显式抑制 |
| ai:testNotification | electron/ipc/registerAiScheduleHandlers.ts:25 | 发送测试通知 | 无 | 未实现 | |
| ai:testProvider | electron/ipc/registerAiHandlers.ts:155 | 测试供应商连通性 | `test_ai_profile` ai_mcp.rs:1293 → `test_provider` client.rs:239 | 已实现 | |
| ai:updateConversation | electron/ipc/registerAiHandlers.ts:247 | 更新线程元数据（标题/置顶/openAiProtocol 覆盖） | `toggle_pin_ai_thread` app.rs:2808 → `update_ai_thread_meta` store.rs:1771 | 部分 | 仅 pinned/archived；无自定义标题（customTitle）、无每线程 openAiProtocol 覆盖 |
| mcp:callTool | electron/ipc/registerMcpHandlers.ts:24 | 渲染层直接调用 MCP 工具 | 无 UI 入口；HTTP MCP server crates/lc-mcp/src/server.rs | 不适用? | 无 IPC；Rust UI 不直接调用 MCP 工具 |
| mcp:getHttpStatus | electron/ipc/registerMcpHandlers.ts:26 | 获取 HTTP 网关状态（无 token 自动生成） | `McpServerHandle::status` server.rs:73；`UiEvent::McpStatusUpdated` ai_mcp.rs:1600 | 部分 | token 不持久化，每次启动随机（`start_mcp_server_with_context(port, None, ..)` ai_mcp.rs:1599），客户端配置需重贴 |
| mcp:listDirectoryApprovals | electron/ipc/registerMcpHandlers.ts:13 | 列出目录级审批记录 | 无 | 未实现 | |
| mcp:listJobs | electron/ipc/registerMcpHandlers.ts:12 | 列出后台 exec 任务 | `McpJobStore::list_summaries` crates/lc-mcp/src/jobs.rs:318；后台任务浮窗 views_ai.rs:4375/4417 | 已实现 | 另有 `cancel_bg_job` ai_mcp.rs:1348、`on_changed` jobs.rs:146 |
| mcp:listTools | electron/ipc/registerMcpHandlers.ts:11 | 列出 MCP 工具 | `builtin_tools_for` server.rs:154 | 有差异 | Rust 缺 save_connection、stat_path、tail_file、service_control、pty_*、get_metrics；新增 classify_bash_command（server.rs:369） |
| mcp:revokeDirectoryApproval | electron/ipc/registerMcpHandlers.ts:14 | 撤销目录审批 | 无 | 未实现 | |
| mcp:rotateHttpToken | electron/ipc/registerMcpHandlers.ts:47 | 轮换 HTTP bearer token | 无显式入口（重启服务即换新 token，ai_mcp.rs:1563） | 部分 | |
| mcp:setApprovalMode | electron/ipc/registerMcpHandlers.ts:52 | 设置 MCP 审批模式 | 无 | 未实现 | server.rs 中无审批逻辑 |
| mcp:setHttpEnabled | electron/ipc/registerMcpHandlers.ts:36 | 开关 HTTP 网关 | `toggle_mcp` ai_mcp.rs:1563；UI views_batch_mcp.rs:598 | 部分 | 可启停；启用状态不持久化，重启应用后不会自动恢复网关 |
| mcp:setHttpPort | electron/ipc/registerMcpHandlers.ts:42 | 设置网关端口 | `toggle_mcp(enable, port)` ai_mcp.rs:1563；端口输入 views_batch_mcp.rs:577-598 | 部分 | 端口仅存于草稿（默认 18921，app.rs:960），不持久化；启动时绑定失败才报错 |

## 要点

- 会话持久化基本兼容：Rust 读写同一 SQLite 单例键 `ai-session:{historyId}`（crates/lc-store/src/db.rs:549-554），scope 采用 Electron 的 `host-v1:{port}:{host}` / `workspace-v1:*`（store.rs:29-45），消息体读写 `ai-msg-v2:{scope}:{thread}` 集合并设 `storageVersion=2`（store.rs:1579-1768），可加载 Electron 已保存对话。风险：Rust 不执行 maxThreads/maxMessages 裁剪、删除不写 `ai-history-deleted:` 墓碑、重写的消息只带 Rust 字段，回写后 Electron 侧是否完全可读需实测。
- 安全差异最大：Electron 默认 `ask`，逐条审批，可选择记住或按目录批准（shared/aiToolPolicy.ts:7-9）。Rust 只有 AutoExec/ReadOnly 且默认 AutoExec（crates/lc-backend/src/lib.rs:105-109），写命令无需确认直接执行，仅拦截灾难命令（ai_mcp.rs:880）。MCP 侧也无审批模式和目录审批（server.rs 无相关逻辑）。
- 协议：三种协议（openai / openai-responses / anthropic）与 Electron 一致（provider.rs:9-16）。缺少每线程 openAiProtocol 覆盖、模型能力与别名解析（shared/aiModelCapabilities.ts:39）、推理强度（后端写死 None），以及上下文压缩（contextCompaction.ts）。长对话可能超出上下文窗口。
- 多轮历史回放时 Rust 丢弃 tool_calls 和工具结果（app.rs:2660-2668 构造 `tool_calls: Vec::new()`），模型在后续轮次看不到之前的工具证据。
- 后台任务：exec background、startAfterMs 和 startAt 已实现（jobs.rs:164/210，ai_mcp.rs:315-331），完成后按 scope 自动回灌给 AI（app.rs:1672）。Electron 的线程级抑制（suppressBackgroundReplies）和 AI 定时任务、通知子系统（8 个 schedule/notification 通道）全部未实现。
- 知识库：主机知识的存储键、文档集合和 off/readonly/readwrite 模式与 Electron 一致（store.rs:54-143）。分组知识、导出 .md、导入文件校验缺失。
- AI 工具集：Rust 提供 exec/get_job/cancel_job/list_jobs/read_file/grep/list_dir/download_file，AutoExec 时另有 write_file/edit_file/upload_file，外加 knowledge_*（ai_mcp.rs:297-492）。缺少 Electron 的 `load_tools` 分组加载和 pty_* 交互终端工具，以及提问工具（answerQuestion）。MCP 工具缺 save_connection/stat_path/tail_file/service_control/pty_*/get_metrics。
- MCP HTTP 网关的 token、端口和启用状态均不持久化，每次启动生成新 token（ai_mcp.rs:1599），外部客户端配置每次都要更新。
