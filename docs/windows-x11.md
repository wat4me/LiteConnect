# Windows 内置 X11 图形转发（Rust + GPUI）

`liteconnect-gpui` 在 Windows 上沿用原项目的便携 `VcXsrv` 方案，由 `crates/lc-ssh/src/x11.rs` 直接托管生命周期与认证隔离。

## 准备便携运行时

仓库追踪了 `third-party/vcxsrv-64.1.20.14.0.installer.exe`（不直接执行安装器）。在开发或打包前运行：

```powershell
pwsh -File scripts/prepare-x11-runtime.ps1
```

脚本会：
1. 校验安装器 SHA-256（`7a5cd7d9...b9dad27e`）。
2. 调用 `7z.exe` 解压至临时 staging 目录（排除 `$PLUGINSDIR` 和 `uninstall.exe`）。
3. 确认 `vcxsrv.exe` 存在后写入 `.ready` 校验标记，并原子移动至 `third-party/vcxsrv-runtime/`（已被 `.gitignore` 忽略）。

## 运行时发现顺序

`lc_ssh::x11::candidate_x11_executables` 按以下顺序查找 `vcxsrv.exe`：
1. 设置中填写的自定义路径（`x11ServerPath` / `x11ExecutablePath`）。若测试或启动时显式指定了不存在的路径，直接报错而不会静默回退。
2. 可执行文件同级 `vcxsrv-runtime/vcxsrv.exe` 及向上最多 4 级父目录下的 `third-party/vcxsrv-runtime/vcxsrv.exe`、`assets/vcxsrv/vcxsrv.exe`（覆盖 `cargo run` 与双击 `target/release/liteconnect-gpui.exe` 场景）。
3. 系统已安装的 `%ProgramFiles%` / `%ProgramFiles(x86)%` / `%LOCALAPPDATA%\Programs\VcXsrv\`。
4. 当前工作目录下的 `third-party/vcxsrv-runtime/vcxsrv.exe`（兜底）。

## 工作模式与安全设计

SSH 连接支持三种 `X11Mode`：
- **`Auto`（默认，内置受管）**：在 `:50`–`:99` 中寻找首个空闲 loopback 端口启动便携 `VcXsrv`，生成排除 `0x0A`/`0x0D`/`0x1A` 的 Windows 文本模式安全 `MIT-MAGIC-COOKIE-1` 写入临时 `Xauthority`，不传 `-ac`，就绪探针同时验证**正确 cookie 放行**且**错误 cookie 与匿名连接均被拒绝**。每条 SSH 连接生成独立随机 `remote_cookie`，在转发流入口以恒定时间比对并改写为本地 `local_cookie`。
- **`Custom`（手动外部显示）**：连接指定 `host:display`。同样会在转发通道入口恒定时间校验 `remote_cookie` 后剥离认证头，避免远端未授权客户端访问本地显示服务。
- **`Off`**：完全关闭 X11 转发。

额外防护：
- `SshClientHandler` 中的 `x11_target` 仅在远端 `channel.request_x11(...)` 返回 `Ok(())` 后才激活；远端拒绝时自动退回普通 Shell，不会接受任何反向 `x11` 通道。
- 应用退出时 `stop_managed_x11()` 设置 `SHUTTING_DOWN` 原子标志，防止与在途启动竞态遗留孤儿 `vcxsrv.exe`，并清理临时 `Xauthority` 目录。
- 失败冷却期为 120 秒；在「设置 → 网络」点击「测试内置 X11」可绕过冷却期立即探测，并会比对缓存进程的 `executable_path` 是否与当前配置一致。
