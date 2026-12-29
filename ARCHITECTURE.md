# LiteConnect 架构（Rust + GPUI）

本文是 Rust 工作区的架构规则和治理进度的唯一来源。Electron / Vue 版本的架构说明随 `electron` 分支归档，不再维护。
用户行为写在 `docs/AI.md`、`docs/SSH.md`，开发和发布命令写在 `docs/DEVELOPMENT.md`，UI 规范写在 `docs/UI_STYLES.md`、`docs/ICONS.md`。

## 总览

单进程原生桌面应用。`apps/gpui-app`（包名 `liteconnect-gpui`）是唯一的可执行程序，也是装配根：它创建 `lc_backend::GpuiBackend`，打开窗口，并把后端事件分发给视图。

```text
apps/gpui-app (liteconnect-gpui)      视图、交互状态、装配根
  ├── lc-ui                           GPUI 组件、主题、终端渲染模型
  └── lc-backend                      UI 无关的应用服务门面：tokio 运行时、命令入口、UiEvent
        ├── lc-docker  lc-db  lc-mcp  领域服务（经 lc-ssh 会话访问远端）
        ├── lc-ai                     模型协议适配与流式解析
        ├── lc-store                  SQLite 持久化、密钥封装（兼容 Electron safeStorage）
        ├── lc-dnd                    Windows OLE 拖出（唯一允许 unsafe 的 FFI 边界）
        └── lc-ssh                    SSH 会话注册表、SFTP、X11、监控采样
              └── lc-protocol         跨 crate 共享的纯数据类型与错误码
```

## Crate 职责

| Crate | 负责 | 不负责 |
|---|---|---|
| `lc-protocol` | 连接、会话、SFTP 传输等共享类型；`LcError` / `ErrorCode` | 任何 IO |
| `lc-ssh` | `SessionRegistry` 与会话 actor、主机密钥校验、SFTP 操作、X11 转发、监控采样与延迟测量 | 持久化；Docker/DB/MCP 语义 |
| `lc-store` | `AppDatabase`（SQLite）、单例与集合存储、密钥封装、读取 Electron `Local State` 主密钥 | 业务规则；设置项默认值 |
| `lc-docker` | 经 SSH 访问 Docker Engine：容器列表、操作、日志、exec | 自建 SSH 连接 |
| `lc-db` | `DatabaseManager`：MySQL / PostgreSQL（sqlx）、Oracle、SSH 隧道、SQL 工具函数 | 查询历史存储；UI 结果分页 |
| `lc-ai` | OpenAI / OpenAI Responses / Anthropic 协议、SSE 解码、模型发现 | 工具执行；会话持久化 |
| `lc-mcp` | MCP 服务端、SSH 工具实现、后台任务、Bash AST 命令分类 | 模型调用；审批 UI |
| `lc-dnd` | Windows `DoDragDrop` 虚拟文件流 | 其他平台的实现 |
| `lc-ui` | 基础组件（按钮、输入、菜单、弹窗、分栏、滚动条、提示）、主题、度量、终端模型、PWD 跟踪 | 业务状态；后端调用 |
| `lc-backend` | `GpuiBackend`：拥有 tokio 运行时和各服务实例；把 UI 命令转成异步任务；通过 `UiEvent` 回报结果；设置与应用数据的读写 | GPUI 类型；视图状态（不依赖 `lc-ui`） |
| `liteconnect-gpui` | 窗口、`LiteConnectGpuiApp` 状态、各 `views_*` 渲染与交互、事件分发。按功能分组的状态在 `sftp_state.rs`、`ai_state.rs`、`conn_state.rs`，分别通过 `app.sftp`、`app.ai`、`app.conn` 访问；功能自己的事件处理放在 `<功能>_events.rs`（目前有 SFTP） | 直接 IO（应经 `lc-backend`） |

## 依赖规则

由 `scripts/check-architecture.ps1` 根据 `cargo metadata` 检查，CI 中执行。

1. `lc-protocol` 不依赖任何工作区 crate。
2. `lc-ssh`、`lc-store`、`lc-ai`、`lc-dnd`、`lc-ui` 只能依赖 `lc-protocol`。
3. `lc-docker`、`lc-db`、`lc-mcp` 只能依赖 `lc-protocol` 和 `lc-ssh`。领域服务之间互不依赖。
4. `lc-backend` 可以依赖除 `lc-ui` 和应用之外的所有 crate，所以后端可以脱离 GPUI 编译和测试。
5. 只有 `lc-ui` 和 `liteconnect-gpui` 可以依赖 `gpui` / `gpui_platform`。
6. 新增 crate 必须先在检查脚本和本节登记规则，否则检查失败。

违反规则的现存依赖只能以带移除计划的例外登记在脚本里。例外消失后脚本会要求删除该条目。当前没有例外。

设置和界面共用的纯数据放在 `lc-protocol`：`workspace_layout`（工具停靠布局及其 JSON 格式）和 `appearance`（默认字体、字体栈归一化、UI 缩放范围）。`lc-ui` 只补充展示部分，例如 `WorkspaceToolUi` 提供的图标和文案。

## 设置

`crates/lc-backend/src/settings.rs` 是设置的唯一读写入口，`scripts/check-architecture.ps1` 检查只有它引用 `Singletons::SETTINGS`。

- 每个设置项只在这里定义一次：规范键名、旧别名、默认值和取值范围。读取时兼容旧别名；写入时同时写别名，旧版本仍能读到。
- 默认值和范围以 Electron `SettingsStore` 为准，有意的差异要记录在 `docs/parity/ipc.md`。
- 取值固定的设置用 enum 表示（如 `ConflictStrategy`），不用字符串比较。
- 写入是“读出整个文档 → 修改本模块负责的键 → 写回”，AI 配置、Electron 独有设置这类其他键保持不变。AI 配置（`settings.ai`）的结构仍由 `store.rs` 解析，但也通过 `settings::read_doc` / `write_doc` 访问。
- 命令片段存放在 `settings.commandSnippets`，与 Electron 相同。保存时按 id 合并，保留界面还不能编辑的字段。

新增设置项时：在 `AppPreferences` 加字段，在 `keys` 中加键名，然后补全 `Default`、`from_json`、`write_json` 和测试。

## 运行时与事件模型

- `GpuiBackend::new` 创建一个多线程 tokio `Runtime`。GPUI 主线程不运行 tokio。
- UI 调用后端的同步方法。耗时操作在后端 `spawn` 到运行时，结果通过无界 `async_channel` 发送 `UiEvent`。
- 应用在一个 GPUI 异步任务里接收 `UiEvent`，每批最多 64 条，交给 `LiteConnectGpuiApp::handle_ui_event` 处理。纯 AI 流式增量会按帧间隔合并刷新。
- 后端向 UI 回报只走 `UiEvent`。后端不持有、也不回调 GPUI 实体。

## 三类 SSH 用法

| 用法 | 位置 | 说明 |
|---|---|---|
| 交互会话 | `lc-ssh::SessionRegistry` | Shell、SFTP、传输、X11、监控 |
| Docker | `lc-docker::DockerService` | 复用已建立的 `lc-ssh` 会话访问 docker.sock |
| DB 隧道 | `lc-db::tunnel` | 当前复用应用内已连接的 SSH 会话做端口转发（与 Electron 的独立隧道客户端不同，见 `docs/parity/ipc.md`） |

MCP 工具只作用于交互会话，不触碰 Docker socket 和 DB 隧道。

## 持久化与 Electron 兼容

- 应用数据存于单个 SQLite 文件，目录为 `%APPDATA%\com.liteconnect.app\`（`lc_backend::data_dir`）。它与 Electron 的目录分开，两个应用不会同时读写同一个数据库。
- 首次启动时如果新目录里还没有数据库，会导入 Electron 的数据（先找 `lite-connect`，再找 `LiteConnect`）；只有没有 Electron 数据时，才导入早期 Rust 测试版的 `com.liteconnect.rust-exp`。导入用只读方式打开源库，通过 `VACUUM INTO` 生成一致的副本（`lc_store::snapshot_database`），不会改动源数据。删除新目录后重新启动即可重新导入。
- Electron 的 `Local State`（加密 Electron 密文的密钥）会复制一份到新目录，卸载 Electron 后旧密码仍能解密。
- 密钥使用 `lc-store` 的 `ElectronCompatibleProtector`，可解密 Electron safeStorage（v10/v11）写入的数据。
- 设置、AI 会话等存储键尽量沿用 Electron 的名称和格式。已知不兼容项记录在 `docs/parity/ipc.md`。
- SFTP 书签、DB 收藏查询、DB 查询历史由 `lc_backend::user_data` 按 Electron 格式读写（`renderer-state:sftp-path-bookmarks`、`renderer-state:db-saved-queries`、`db-query-history` 集合）。界面使用自己的记录结构，格式转换只在这个模块里做。早期 Rust 格式只作为读取后备，下次保存时迁移并删除。
- `docs/parity/ipc.md` 是迁移期间的临时台账，Electron 正式下线并完成数据迁移后删除。

## 质量门禁

CI（`.github/workflows/ci.yml`，Windows）依次执行：

| 步骤 | 命令 | 说明 |
|---|---|---|
| 格式 | `cargo fmt --all -- --check` | |
| 分层 | `scripts/check-architecture.ps1` | 见“依赖规则” |
| Clippy | `scripts/check-clippy.ps1` | 有 error 即失败；warning 数超过 `scripts/clippy-baseline.txt` 即失败。修复 warning 后用 `-Update` 下调基线 |
| 测试 | `cargo test --workspace --locked` | |
| 构建 | `cargo build -p liteconnect-gpui --locked` | 包含 `build.rs` 的 Windows 资源编译 |

工具链固定在 `rust-toolchain.toml`。升级工具链时同一提交里刷新 clippy 基线。
工作区 lint 规定 `unsafe_code`、`unwrap_used`、`expect_used`、`panic` 为 deny。只有 `lc-dnd` 和 `lc-store::dpapi` 可以局部放开 `unsafe_code`。

尚未覆盖：macOS 构建、UI 回归、发布打包与签名。

## 架构债务与治理计划

2026-12 扫描时的基线：`LiteConnectGpuiApp` 有 182 个字段，`impl` 分布在 21 个文件；`app.rs` 7.7k 行，`views_ai.rs` 6.3k 行；`UiEvent` 有 46 个变体；工作区约 110 个测试；clippy 有 192 个 warning。

| 批次 | 问题与证据 | 做法 | 验收 |
|---|---|---|---|
| 0 门禁（已完成） | Rust 分支没有 CI；本文档描述的是 Electron | 恢复 CI，加入分层检查和 clippy 基线，固定工具链，重写本文档 | CI 通过；本文提到的模块真实存在 |
| 1 设置单一来源（已完成） | `store.rs` 解析 `AppPreferences`，`ssh_sftp.rs` 又直接读原始 JSON，两边默认值不同，已导致下载冲突策略 bug；策略值是字符串；`lc-backend` 依赖 `lc-ui` | `lc_backend::settings` 作为唯一读写入口，策略用 enum，Electron 键名与别名集中定义；纯数据和纯函数迁出 `lc-ui` | 分层检查强制只有 `settings.rs` 引用 `Singletons::SETTINGS`；`lc-backend -> lc-ui` 例外已移除 |
| 2 拆分应用状态（进行中：`SftpState`、`AiState`、`ConnState` 已拆出，182 → 93 个字段；SFTP 事件已移到 `sftp_events.rs`） | 所有功能共用一个 182 字段的结构体，任意视图可改任意状态；46 个变体集中在一个 `match` | 按功能收拢状态：先 SFTP（26 个 `sftp_*` 字段）收入 `SftpState`，再改为独立 GPUI `Entity` 并自行处理本功能事件；随后 AI、连接管理 | 每批后应用字段数下降；被拆出功能的事件不再经过 `handle_ui_event` 主 `match` |
| 3 后端稳健性 | UI 线程有约 120 处同步 `load_/save_/get_` 调用持锁访问 SQLite；154 处 `let _ = tx.try_send`、15 处 `lock().ok()` 静默丢弃错误 | 存储访问移出 UI 线程；错误进入日志或用户提示 | 剩余的 `let _ =` 都有注释说明可以忽略的原因 |

测试和每一批同步补：改哪个模块，先把 `electron` 分支对应的 `*.test.ts` 用例转成 Rust 测试或夹具。

不做的事：不再增加 crate 数量；不引入全局状态框架；不按行数机械拆文件。
