<h1 align="center">LiteConnect (Rust + GPUI)</h1>

<p align="center"><strong>纯 Rust + GPUI 原生 GPU 加速桌面客户端 — 一条 SSH 连接驱动终端、SFTP、监控、Docker、数据库、AI 与 MCP。</strong></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-green?style=flat-square" alt="License" /></a>
  <img src="https://img.shields.io/badge/stack-Rust%20%2B%20GPUI-blue?style=flat-square" alt="Rust + GPUI" />
</p>

> `main` 分支为 Rust + GPUI 版本，根目录是单一 Rust Workspace。原 Electron / Vue 版本保留在 `electron` 分支，已停止维护。

## 目录结构

```text
.
├── Cargo.toml             # 统一 Workspace 根配置、依赖与严格 lint 规则 (edition 2024)
├── rustfmt.toml           # 代码格式规范
├── crates/                # 核心层；除 lc-ui 外不依赖 GPUI（分层规则见 ARCHITECTURE.md）
│   ├── lc-protocol/       # 共享领域模型、统一错误码、会话与 SFTP 契约
│   ├── lc-store/          # 兼容 liteconnect.sqlite 的 SQLite 存储层 + DPAPI/AES 加密
│   ├── lc-ssh/            # russh PTY Actor、非 TOFU HostKey、SFTP 并发流水线与监控
│   ├── lc-docker/         # Docker-over-SSH 引擎 (日志流、容器 PTY 终端)
│   ├── lc-db/             # MySQL + PostgreSQL + Oracle 异步驱动 (sqlx + oracledb) + SSH 隧道 + 事务/CRUD
│   ├── lc-ai/             # 多协议流式 SSE 引擎 (OpenAI Chat / Responses / Anthropic)
│   ├── lc-mcp/            # 内嵌 Axum HTTP MCP JSON-RPC 2.0 网关 + tree-sitter-bash 安全分类
│   ├── lc-dnd/            # Windows OLE 虚拟文件拖出（SFTP 直接拖到资源管理器）
│   ├── lc-ui/             # GPUI 基础组件、主题、终端模型
│   └── lc-backend/        # 应用服务门面：tokio 运行时、命令入口与 UiEvent
├── apps/
│   └── gpui-app/          # 纯 Rust + GPUI 原生桌面应用 (`liteconnect-gpui`)
└── docs/                  # 文档与截图
```

## 主要特性

- **SSH 工作区**：多标签、**拖拽标签左右/上下/跨主机分屏**、可拖动分隔线、**工具栏图标拖拽重排与左右双侧停靠**（右键菜单支持上移/下移/换侧/锁定/重置，配置自动持久化）。
- **连接管理**：分组树、标签/排序/紧凑模式、**拖动连接行手动排序**、**拖动连接行直接归组**。
- **SFTP / 监控 / Docker / 批量命令 / 同步输入 / 命令片段**：复用同一 SSH 会话，支持左右双侧抽屉同时展开并各自拖拽调节宽度。
- **数据库工作台**：DBeaver 风格连接弹窗、多会话/多标签 SQL 编辑器与表数据 CRUD、事务控制、可拖动导航树与编辑器/结果分隔线。
- **AI 助手与独立 AI 工作台**：侧栏与全屏工作台共享流式对话、工具调用、知识文档与权限模式。
- **MCP 服务**：本地 loopback HTTP 网关，居中配置页 + 运行状态胶囊 + 7 种客户端模板一键复制。

## 常用命令

```powershell
# 启动 GPUI 桌面应用（default-members 已指向 liteconnect-gpui）
cargo run

# 运行全仓单元测试与集成测试
cargo test --workspace

# 全仓 Clippy 静态检查（unsafe / unwrap / expect / panic 全部 deny）
cargo clippy --workspace --all-targets

# 构建 Release 版本
cargo build --release -p liteconnect-gpui
```

## 数据兼容性

- 存储格式兼容 Electron 版（`electron` 分支）的 `liteconnect.sqlite`（WAL + STRICT schema v2）。
- Windows 数据目录：`%APPDATA%\com.liteconnect.app\`。首次启动会自动导入 Electron 版（或早期 Rust 测试版）的数据，原数据不改动。

## 许可

[GNU General Public License v3.0](LICENSE)
