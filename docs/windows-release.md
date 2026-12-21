# Windows 签名与发布

本地 `npm run electron:build` 和 GitHub Release 的 Windows 任务都使用 `scripts/package-desktop.cjs`。未配置 `WINDOWS_SIGNING_MODE` 或设置为 `off` 时，沿用未签名构建。没有证书时保留默认值，其他签名配置也留空。

个人开发者可使用受信任的代码签名证书。选择个人身份通常会在签名中公开经核验的姓名。申请前确认显示的发布者名称和地区资格。自签名证书不会让其他电脑自动信任程序。即使正式签名，新文件仍可能触发 [SmartScreen 信誉提示](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)。

## 本地证书库或硬件令牌

在 Windows 上安装发证机构或令牌厂商的驱动，让签名账户能通过证书库调用私钥。可先查看可用证书。

```powershell
Get-ChildItem Cert:\CurrentUser\My,Cert:\LocalMachine\My -CodeSigningCert |
  Select-Object Subject,Thumbprint,NotAfter,HasPrivateKey
```

在当前 PowerShell 会话中填写证书的发布者名称和 40 位指纹。指纹用于定位证书，文件签名和时间戳使用 SHA-256。

```powershell
$env:WINDOWS_SIGNING_MODE = 'store'
$env:WINDOWS_PUBLISHER_NAME = '证书上的发布者名称'
$env:WINDOWS_CERT_THUMBPRINT = '替换为无空格的证书指纹'
npm run electron:build
```

硬件令牌可能需要在本机确认 PIN。GitHub 托管的 Windows runner 无法访问开发者电脑的证书库。此流程无需导出或提交私钥。

## GitHub Actions 云签名

1. 按[微软 Artifact Signing 快速入门](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart)确认地区和身份资格，完成身份核验并创建 Public Trust 证书配置。服务可能收费。
2. 使用专用 Microsoft Entra 应用，授权范围限于发布所需的证书配置，授予证书配置签名者角色。保护仓库的发布分支、标签及工作流修改权限，只在受信任的提交上运行签名。
3. 在 GitHub 仓库的 Settings → Secrets and variables → Actions 中填写下表。客户端密钥只存入 Secret，不写入仓库、配置文件或命令行。

| 类型 | 名称 | 值 |
| --- | --- | --- |
| Variable | `WINDOWS_SIGNING_MODE` | `azure` |
| Variable | `WINDOWS_PUBLISHER_NAME` | 签名证书的发布者 CN，与自动更新验证名称一致 |
| Variable | `WINDOWS_SIGNING_ENDPOINT` | 账户的区域地址，例如 `https://eus.codesigning.azure.net/` |
| Variable | `WINDOWS_SIGNING_ACCOUNT` | 签名账户名 |
| Variable | `WINDOWS_SIGNING_PROFILE` | Public Trust 证书配置名 |
| Variable | `WINDOWS_AZURE_TENANT_ID` | Entra 租户 ID |
| Variable | `WINDOWS_AZURE_CLIENT_ID` | 应用的客户端 ID |
| Secret | `WINDOWS_AZURE_CLIENT_SECRET` | 应用客户端密钥的值 |

先从受保护的主分支手动运行 Release 工作流，不推送标签。确认 Windows 任务验签成功后再按[发版流程](DEVELOPMENT.md#发版)推送版本标签。启用签名后，凭据缺失、签名失败、发布者不符、时间戳缺失或更新清单校验失败都会阻止发布。发布者名称会写入客户端更新配置，变更身份前应先规划旧客户端的升级路径。

## 核对产物

签名发生在打包过程中，签名完成后生成更新清单。不要手动修改最终安装包，否则更新校验会失败。可在仓库根目录复核发布者、签名状态和时间戳。

```powershell
$version = (Get-Content -Raw package.json | ConvertFrom-Json).version
Get-AuthenticodeSignature -LiteralPath "release\LiteConnect-Setup-$version.exe","release\win-unpacked\LiteConnect.exe" |
  Select-Object Path,Status,SignerCertificate,TimeStamperCertificate
```
