# LiteConnect Rust Core & Tauri v2 Experiment (`exp/rust-tauri`)

本目录采用 **Core + Thin Adapter（六边形/绞杀者）** 架构，为未来将 LiteConnect 后端逐步替换为 Rust 打地基。

## 架构红线

1. `crates/*` 是**100% 框架无关的纯 Rust 资产**，严禁依赖 `tauri` 或 `napi`。
2. `apps/tauri-app` 是极薄的桌面适配壳，只负责窗口生命周期、状态注入与 Command/Channel 桥接，不写业务逻辑。
3. `crates/lc-store` 严格对齐现有 Electron 版 `liteconnect.sqlite`（WAL + STRICT schema v2），保证未来迁移数据时双向兼容。
4. 全仓启用严格 lint（`unsafe_code = "deny"`、`unwrap_used = "deny"`、`expect_used = "deny"`、`clippy::pedantic`），生产代码一律通过 `Result<T, LcError>` 传播错误。

## 目录结构

```text
rust/
├── Cargo.toml             # Workspace 根、统一依赖与 Clippy 规则 (edition 2024)
├── crates/
│   ├── lc-protocol/       # 共享领域模型 (对齐 shared/types/)、统一错误码、会话与 SFTP 契约
│   ├── lc-store/          # 兼容 liteconnect.sqlite 的 SQLite 存储层 + Win32 DPAPI / Electron v10 解密 + AI 加密持久化
│   ├── lc-ssh/            # russh PTY Actor、非 TOFU HostKey、完整 SFTP CRUD/在线编辑/流水线、实时监控与延迟探针
│   ├── lc-docker/         # Docker-over-SSH 引擎 (direct-streamlocal + curl 降级、实时日志流、容器 PTY 终端)
│   ├── lc-db/             # MySQL + PostgreSQL 异步驱动 (sqlx 0.8 + rustls) + SSH direct-tcpip 隧道 + 查询取消
│   ├── lc-ai/             # reqwest 多协议流式 SSE 引擎 (OpenAI Chat / Responses / Anthropic) + 模型发现/测试
│   └── lc-mcp/            # 内嵌 Axum HTTP MCP JSON-RPC 2.0 网关 + 原生 tree-sitter-bash AST 分类器
└── apps/
    ├── tauri-app/         # Tauri v2 极薄桌面壳 (WebView2 + 完整 Vue 3 前端, ~18.28 MB / ~500 MB 内存)
    └── native-app/        # 纯 Rust 原生 GPU 客户端 (eframe/egui + vt100 自绘终端, 零 Chromium, ~10.14 MB / ~30–60 MB 内存)
```

## 常用命令

```powershell
# 在 rust/ 目录下：全仓验证
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo bench -p lc-ssh --bench sftp_pipeline

# 启动离线轻量 Rust + Tauri v2 工作台（免 Node）
cargo run -p liteconnect-tauri --features custom-protocol

# 在仓库根目录：启动完整 Vue 3 前端 + Rust/Tauri v2 后端（热重载联调）
npm run tauri:dev

# 在仓库根目录：打单文件 Release 可执行程序（内嵌完整 Vue 3 前端 + LTO + strip）
npm run tauri:build

# 在仓库根目录：实时采集运行中的 Rust+Tauri 进程树内存并与 Electron 507MB 基线对比
npm run tauri:measure
```

## 阶段路线图

- **Phase 0（已完成）**：Workspace 规范、`lc-protocol` 契约、`lc-store` SQLite 兼容层、`lc-ssh` Actor 会话注册表骨架、`tauri-app` 可运行自检壳。
- **Phase 1（已完成）**：`lc-ssh` 接入 `russh 0.66`（`ring` 加密后端）实现密码/私钥认证、严格非 TOFU HostKey 校验（兼容 Electron `known-hosts` 存储格式）、带 2ms/16KB 微合帧的 PTY Actor、本地 Mock SSH Server 端到端集成测试；`tauri-app` 接入 `tauri::ipc::Channel` 流式终端 + 离线 `xterm.js` 工作台。
- **Phase 2（已完成）**：
  - **2A**：`lc-store` 隔离 Win32 DPAPI FFI 边界（RAII `LocalFreeGuard`），实现 `ElectronCompatibleProtector`（原生 DPAPI 加密落盘 + 兼容解密 Electron `Local State` + `v10` AES-256-GCM 密文）；`tauri-app` 支持加密保存凭据与后端解密一键直连。
  - **2B**：`lc-ssh` 接入 `russh-sftp 4` 复用同一 SSH 会话开启 SFTP 子系统，实现基于 `Semaphore` + 保序滑动窗口的并发流水线下载/上传、`TransferTracker` 随时取消、Mock SFTP 集成测试与 `criterion` 吞吐基准测试；`tauri-app` 内置 SFTP 目录浏览与并发下载面板。
  - **2C**：新增 `vite.tauri.config.ts`、`src/runtime/tauriBridge.ts` 与 `scripts/tauri-dev.mjs`，零侵入将仓库现有 Vue 3 前端接入 Rust + Tauri v2 后端（Electron 下自动 no-op）。
- **Phase 3（已完成）**：
  - **`lc-ai`**：零依赖增量 SSE 解析器 + `reqwest` 多协议流式客户端（OpenAI Chat / OpenAI Responses / Anthropic），支持思维链、Usage 与 `CancellationToken` 秒级中止 + 真 HTTP SSE 集成测试。
  - **`lc-mcp`**：原生 `tree-sitter-bash` AST 命令安全分类器（替代 WASM）+ 内嵌 Axum HTTP MCP JSON-RPC 2.0 网关（Bearer 恒定时间鉴权）+ 端到端集成测试。
