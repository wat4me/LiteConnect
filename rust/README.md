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
├── Cargo.toml             # Workspace 根、统一依赖与 Clippy 规则
├── crates/
│   ├── lc-protocol/       # 共享领域模型 (对齐 shared/types/)、统一错误码、会话事件契约
│   ├── lc-store/          # 兼容 liteconnect.sqlite 的 SQLite 存储层 + SecretProtector 抽象
│   └── lc-ssh/            # Tokio Actor 会话注册表与 SSH/SFTP 引擎 (Phase 1 主战场)
└── apps/
    └── tauri-app/         # Tauri v2 极薄桌面壳 + 自检控制台页
```

## 常用命令（在 `rust/` 目录下执行）

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo run -p liteconnect-tauri
```

## 阶段路线图

- **Phase 0（已完成）**：Workspace 规范、`lc-protocol` 契约、`lc-store` SQLite 兼容层、`lc-ssh` Actor 会话注册表骨架、`tauri-app` 可运行自检壳。
- **Phase 1（已完成）**：`lc-ssh` 接入 `russh 0.66`（`ring` 加密后端）实现密码/私钥认证、严格非 TOFU HostKey 校验（兼容 Electron `known-hosts` 存储格式）、带 2ms/16KB 微合帧的 PTY Actor、本地 Mock SSH Server 端到端集成测试；`tauri-app` 接入 `tauri::ipc::Channel` 流式终端 + 离线 `xterm.js` 工作台。
- **Phase 2（下一步）**：`lc-store` 接入 Windows DPAPI / `safeStorage` 兼容解密 + `lc-ssh` 接入 `russh-sftp` 并发流水线与 Criterion 压测。
- **Phase 3**：按需逐个收编 `ai` / `mcp` / `db` / `docker` 子系统，或通过 `adapters/napi-bridge` 提前合回 Electron 主线。
