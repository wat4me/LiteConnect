# Windows 打包、签名与发布

Rust 版发布的是免安装的压缩包：`LiteConnect-<版本>-windows-x64.zip`，以及对应的 `.sha256` 校验文件。包里有 `LiteConnect.exe`、便携版 VcXsrv（`vcxsrv-runtime/`）、`LICENSE` 和 `VcXsrv-NOTICE.txt`。

## 本地打包

```powershell
pwsh -File scripts/package-windows.ps1          # 构建并打包到 dist/
pwsh -File scripts/package-windows.ps1 -Stage   # 只构建并暂存到 dist/stage/
pwsh -File scripts/package-windows.ps1 -Pack    # 只把 dist/stage/ 压缩并生成校验和
```

打包前会运行 `scripts/prepare-x11-runtime.ps1`，需要本机装有 7-Zip（GitHub 托管 runner 自带）。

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
6. 全部完成后才创建 GitHub Release，正文取自 `docs/releases/v<版本>.md`。应用内的更新检查读取的是最新 Release，所以用户不会看到半成品。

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
4. `git tag v<版本>` 并推送标签。

版本号要大于已发布的最大版本（Electron 最后一版是 v1.0.22），否则应用内的更新检查会判断错误。
