# Windows 打包、签名与发布

每个版本发布三样东西：

- `LiteConnect-Setup-<版本>.exe`：安装包（NSIS，按用户安装，不需要管理员权限）。
- `latest.yml`：给 Electron 1.0.x 的自动更新读取，让老用户把新版当作普通更新安装。
- `LiteConnect-<版本>-windows-x64.zip`：免安装版。

安装包和压缩包都附带 `.sha256` 校验文件。里面的内容相同：`LiteConnect.exe`、便携版 VcXsrv（`vcxsrv-runtime/`）、`LICENSE` 和 `VcXsrv-NOTICE.txt`。

## 从 Electron 版升级

Electron 1.0.x 用 electron-updater 检查 GitHub 上最新的正式 Release，读取其中的 `latest.yml`，下载安装包并核对 sha512 后运行。1.0.x 没有签名，`app-update.yml` 里也没有 `publisherName`，所以不会校验签名。安装脚本 `packaging/windows/LiteConnect.nsi` 按 electron-builder 的约定原地覆盖旧版：

| 项目 | 做法 |
| --- | --- |
| 安装位置 | 读取 `HKCU\Software\a9973a48-9aad-569e-b9c4-7f086ea63fc1\InstallLocation`，装回旧版所在目录（包括自定义目录） |
| 卸载项 | 沿用同一个 GUID（electron-builder 由 appId `com.liteconnect.app` 生成），「应用和功能」里只有一项 |
| 旧程序文件 | 用旧版卸载程序 `/S /KEEP_APP_DATA --updated` 静默卸载，再清理剩下的 Electron 运行库文件 |
| 快捷方式 | 程序名仍是 `LiteConnect.exe`，原有快捷方式继续可用；升级时不新建用户删掉的快捷方式 |
| 更新参数 | 支持 `/S`、`--updated`、`--force-run`；由更新触发时跳过页面并在结束后启动新版 |
| 用户数据 | 不碰 `%APPDATA%`。新版首次启动时从 `%APPDATA%\lite-connect` 复制数据，见 `crates/lc-backend/src/data_dir.rs` |

如果旧版是“为所有用户”安装在 Program Files 下的，这个按用户安装的安装包不能覆盖它，会另装一份到 `%LOCALAPPDATA%\Programs\LiteConnect`。

`scripts/test-installer.ps1` 用独立的 GUID 和快捷方式名构建测试版安装包，在临时目录里检查三种情况：覆盖假的 Electron 安装、全新安装、卸载。它不会关闭或启动任何进程，也不会碰真实安装。发布工作流每次都会运行它。

## 本地打包

```powershell
pwsh -File scripts/package-windows.ps1              # 全部阶段，产物在 dist/
pwsh -File scripts/package-windows.ps1 -Stage       # 只构建并暂存到 dist/stage/
pwsh -File scripts/package-windows.ps1 -Pack        # 把 dist/stage/ 压缩并生成校验和
pwsh -File scripts/package-windows.ps1 -Installer   # 生成安装包
pwsh -File scripts/package-windows.ps1 -UpdateInfo  # 生成 latest.yml 和安装包校验和
pwsh -File scripts/test-installer.ps1               # 检查安装包（需要先 -Stage）
```

打包前会运行 `scripts/prepare-x11-runtime.ps1`，需要本机装有 7-Zip（GitHub 托管 runner 自带）。生成安装包需要 NSIS 3：安装 NSIS，或设置 `MAKENSIS` 指向 `makensis.exe`。装过 electron-builder 的机器上，脚本也会使用它缓存的 NSIS。

签名必须在 `-UpdateInfo` 之前完成，因为 `latest.yml` 里记录的是最终文件的 sha512。

### 用本机证书签名

个人开发者可以使用受信任的代码签名证书。自签名证书不会让其他电脑信任程序；即使正式签名，新文件仍可能触发 [SmartScreen 信誉提示](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)。

```powershell
Get-ChildItem Cert:\CurrentUser\My,Cert:\LocalMachine\My -CodeSigningCert |
  Select-Object Subject,Thumbprint,NotAfter,HasPrivateKey

$env:WINDOWS_SIGNING_MODE = 'store'
$env:WINDOWS_CERT_THUMBPRINT = '证书指纹（40 位，无空格）'
$env:WINDOWS_PUBLISHER_NAME = '证书上的发布者名称'   # 可选，用于核对签名者
pwsh -File scripts/package-windows.ps1
```

需要安装 Windows SDK（提供 `signtool.exe`）。签名使用 SHA-256 并加时间戳。`-Pack` 阶段会验证签名有效、带时间戳，并在设置了 `WINDOWS_PUBLISHER_NAME` 时核对签名者。

## GitHub Actions 发布

`.github/workflows/release.yml` 在推送 `v*` 标签时运行，也可以手动运行（手动运行只生成构件，不发布）：

1. 检查标签与工作区版本（`Cargo.toml` 的 `workspace.package.version`）一致，并且存在 `docs/releases/v<版本>.md`。
2. 运行全部测试。
3. `package-windows.ps1 -Stage` 构建并暂存。
4. 配置了云签名时，用 `azure/artifact-signing-action` 签名 `LiteConnect.exe`。
5. `package-windows.ps1 -Pack` 验证签名并打包。
6. 安装 NSIS（runner 上没有时用 Chocolatey 安装），生成安装包并运行 `scripts/test-installer.ps1`。
7. 配置了云签名时签名安装包，然后用 `-UpdateInfo` 生成 `latest.yml`。
8. 全部完成后创建 GitHub Release，正文取自 `docs/releases/v<版本>.md`。Release 总是先作为预发布（pre-release）创建：应用内的更新检查和 Electron 版的自动更新都不看预发布，所以在你确认之前没有用户会收到这个版本。

### 云签名（可选）

1. 按[微软 Artifact Signing 快速入门](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart)完成身份核验并创建 Public Trust 证书配置，服务可能收费。
2. 使用专用的 Microsoft Entra 应用，授予该证书配置的签名者角色。保护好发布分支、标签和工作流文件的修改权限。
3. 在仓库 Settings → Secrets and variables → Actions 中填写：

| 类型 | 名称 | 值 |
| --- | --- | --- |
| Variable | `WINDOWS_SIGNING_MODE` | `azure`（不填或填 `off` 表示不签名） |
| Variable | `WINDOWS_PUBLISHER_NAME` | 证书发布者 CN，用于核对签名者 |
| Variable | `WINDOWS_SIGNING_ENDPOINT` | 区域地址，例如 `https://eus.codesigning.azure.net/` |
| Variable | `WINDOWS_SIGNING_ACCOUNT` | 签名账户名 |
| Variable | `WINDOWS_SIGNING_PROFILE` | 证书配置名 |
| Variable | `WINDOWS_AZURE_TENANT_ID` | Entra 租户 ID |
| Variable | `WINDOWS_AZURE_CLIENT_ID` | 应用的客户端 ID |
| Secret | `WINDOWS_AZURE_CLIENT_SECRET` | 应用客户端密钥 |

建议先在 Actions 页面手动运行一次 Release 工作流，确认签名步骤成功，再推送版本标签。启用签名后，签名失败、签名者不符或缺少时间戳都会让发布失败。

## 发版步骤

1. 修改 `Cargo.toml` 中的 `workspace.package.version`，运行 `cargo check` 更新 `Cargo.lock`。
2. 新建 `docs/releases/v<版本>.md`。
3. 提交并推送到 `main`，等 CI 通过。
4. `git tag v<版本>` 并推送标签，等 Release 工作流完成。
5. 在一台装着旧版的机器上，从预发布页面下载安装包，验证覆盖安装、数据导入和已保存的密码。
6. 转为正式版，用户从这一刻开始收到更新：

   ```powershell
   gh release edit v<版本> --repo wat4me/LiteConnect --prerelease=false --latest
   ```

如果正式发布后发现严重问题，可以用 `gh release edit v<版本> --prerelease` 撤回为预发布，还没升级的用户就不会再收到它。已经升级的用户需要重新安装 Electron 1.0.22 安装包；他们的 Electron 数据目录没有被改动。

版本号要大于已发布的最大版本（Electron 最后一版是 v1.0.22），否则应用内的更新检查会判断错误。
