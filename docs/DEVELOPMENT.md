# 开发指南（Rust + GPUI）

本文面向 `main` 分支（Rust + GPUI）开发者。原 Electron / Vue 版本保留在 `electron` 分支，已停止维护。

## 技术栈

| 模块 | 实现 |
|---|---|
| 桌面 UI | Rust + GPUI 0.3（GPU 加速原生界面） |
| 核心运行时 | Tokio 多线程异步运行时 |
| SSH / SFTP | `russh` + `russh-sftp` + 严格非 TOFU KnownHosts |
| Windows X11 | 内置便携 `VcXsrv` 1.20.14.0（`lc-ssh::x11` 受管实例 + cookie 改写） |
| 数据库工作台 | `sqlx`（MySQL / PostgreSQL，可选 SSH 隧道） |
| Docker | Docker Engine HTTP over SSH streamlocal（失败回退 `curl --unix-socket`） |
| AI 助手 | `reqwest` 多协议 SSE（OpenAI Chat / Responses / Anthropic Messages） |
| MCP 网关 | `axum` 本地 loopback HTTP JSON-RPC 2.0 + `tree-sitter-bash` 风险分类 |
| 本地存储 | `rusqlite`（WAL + STRICT schema v2，兼容 `liteconnect.sqlite`）+ DPAPI / Electron `v10` 密文 |

## 目录结构

```text
.
├── Cargo.toml                 # Workspace 根配置、统一依赖与严格 lint（deny unwrap/expect/panic/unsafe）
├── Cargo.lock
├── rustfmt.toml
├── apps/
│   └── gpui-app/              # `liteconnect-gpui` 原生桌面应用
│       ├── build.rs           # Windows MSVC 图标资源编译（UTF-8 /c65001）
│       ├── assets/            # 应用图标与内嵌字体（JetBrains Mono / Fira Code）
│       └── src/
│           ├── app.rs         # 主壳、标签/分屏、事件循环、自动重连与根浮层
│           ├── backend/       # 异步后端桥接（store / ssh_sftp / docker_db / ai_mcp）
│           ├── terminal.rs    # vt100 终端渲染与按键映射
│           ├── terminal_input.rs # SSH 与 Docker Exec 共享 IME / 粘贴处理
│           ├── pwd_tracker.rs # OSC 7 / 提示符 / 隐藏探针目录追踪
│           ├── ui/            # 通用组件（输入框水平滚动、滚动条、分屏、停靠栏、弹窗、Toast）
│           └── views_*.rs     # 连接 / SFTP / DB / AI / Docker / 监控 / 批量与 MCP / 设置
├── crates/
│   ├── lc-protocol/           # 共享领域模型、错误码与契约
│   ├── lc-store/              # SQLite 文档库 + DPAPI / Electron safeStorage 加密
│   ├── lc-ssh/                # SSH PTY Actor、SFTP 并发流水线、监控与受管 X11
│   ├── lc-docker/             # Docker-over-SSH 服务与容器终端
│   ├── lc-db/                 # MySQL/PG 驱动、事务管理、方言转义与安全校验
│   ├── lc-ai/                 # 多协议流式 AI 客户端与字节缓冲 SSE 解码器
│   └── lc-mcp/                # loopback MCP HTTP 服务与 Bash AST 安全分类
├── scripts/
│   └── prepare-x11-runtime.ps1 # 校验 SHA-256 并使用 7z 解压便携 VcXsrv（带 .ready 标记）
├── third-party/
│   ├── vcxsrv-64.1.20.14.0.installer.exe
│   ├── VcXsrv-NOTICE.txt
│   └── vcxsrv-runtime/        # .gitignore 忽略，本地按需解压
└── docs/
```

## 常用命令

```powershell
# 启动 GPUI 桌面应用（default-members 指向 apps/gpui-app）
cargo run

# 全仓单元测试与集成测试
cargo test --workspace

# 全仓静态检查（unsafe / unwrap / expect / panic 均设为 deny）
cargo clippy --workspace --all-targets

# 构建 Release 版本
cargo build --release -p liteconnect-gpui

# 准备便携版 Windows X11 运行时
pwsh -File scripts/prepare-x11-runtime.ps1
```

### 提交前检查（与 CI 一致）

```powershell
cargo fmt --all -- --check
pwsh -File scripts/check-architecture.ps1   # crate 分层规则
pwsh -File scripts/check-clippy.ps1         # clippy 不得新增 warning；修复后加 -Update 下调基线
cargo test --workspace --locked
```

工具链固定在 `rust-toolchain.toml`。规则说明见 `ARCHITECTURE.md` 的“依赖规则”和“质量门禁”。

## 数据目录与兼容性

- Windows 数据目录：`%APPDATA%\com.liteconnect.app\liteconnect.sqlite`。首次启动时如果它不存在，会从 Electron 的 `lite-connect` / `LiteConnect` 导入；没有 Electron 数据时才用 `com.liteconnect.rust-exp`（早期 Rust 测试版），规则见 `ARCHITECTURE.md`“持久化与 Electron 兼容”。想重新测试导入，删除 `com.liteconnect.app` 目录后再启动。
- 存储格式保持 `liteconnect.sqlite`（WAL + STRICT schema v2）camelCase JSON 兼容，支持读取 Electron `Local State` 的 `v10` AES-256-GCM 密文与 DPAPI 凭据。
- 设置键兼容 Electron 命名（如 `dbDefaultQueryTimeoutSec`、`downloadConflictStrategy`、`dirTransferConcurrency`、`autoReconnectEnabled`、`x11AutoStartEnabled`、`x11ServerPath`）。

## 代码约束

- 除 [dpapi.rs](../crates/lc-store/src/dpapi.rs) 外全仓禁止 `unsafe`。
- 生产代码禁止 `unwrap()`、`expect()`、`panic!()`。
- 凭据字段在写入 SQLite 前必须经由 `lc_store::seal_secret` 加密（fail-closed）；解密失败不得静默清空已有密文。
- SFTP 下载默认严格校验单文件名与目标目录前缀，防止 Windows 路径穿越；AI 只读模式同时限制 SFTP 写工具、`download_file` 与非只读 `exec` 命令。
