# 开发与发布指南

本文面向 LiteConnect 开发者。产品功能与使用方法见 [README](../README.md)。

前端界面改动使用 [LiteConnect 界面设计约定](../DESIGN.md)。

主窗口最左侧常驻 SSH／DB／AI 快切栏。快切栏和顶部下拉菜单的 DB 均直接进入当前窗口，复用已挂载的各模块视图；切换保留终端状态、数据库编辑内容和 AI 草稿，再次点击当前模块不回到首页。设置页未保存的内容沿用原有关闭确认。独立数据库窗口和分离的 SSH 窗口保留专用布局；数据库打开方式设置仅适用于分离的 SSH 窗口。

监控入口与自动重连设置保存后通过主进程通知所有窗口。关闭监控入口会关闭当前面板，后台告警保持独立；监控间隔会更新运行中的采集任务并保留缓存。关闭自动重连取消尚未开始的重试，已发出的连接请求继续完成；调整设置不会恢复手动取消、主机信任待确认或永久错误暂停的会话。常用账号仅由用户手动选择，旧自动填充配置和接口已移除。分离 SSH 窗口的数据库打开方式收在高级窗口选项，设置搜索会自动展开命中的折叠区域。

主窗口的顶部 SSH／DB／AI 菜单和左侧快捷栏统一经过未保存确认，重复进入当前模块保留视图；设置保存中禁止关闭或切换。普通设置保存只提交相对于已加载快照发生变化的字段，壁纸只提交修改过的属性；服务端返回的规范化结果更新本窗口草稿与运行状态。用户明确确认“还原”时仍执行完整默认值重置。主题标题栏 IPC 只更新窗口装饰，配置由 settings:setMany 统一持久化，避免打开旧窗口或保存无关设置时覆盖主题。

全局跳转、Docker 入口、通知定位、解密失败后的编辑入口和 MCP 连接请求也先执行离页保护，取消时不发起后续动作。设置首次读取失败显示错误及重试入口，成功读取前禁止保存或还原。提交后通过 settings:changed 通知其他窗口更新主题、终端、文件和数据库显示；设置页保留正在编辑的字段，并接收其他字段的最新值。初始读取的迟到结果不会覆盖已收到的新设置。壁纸按不可变文件名暂存，新文件与配置均提交成功后才清理上一个引用；失败保留旧图和可重试的选择令牌。旧 wallpaper.ext 文件名继续兼容。

## 技术组成

| 部分 | 使用的库或技术 |
|---|---|
| 桌面运行时 | Electron 41 |
| 渲染层 | Vue 3、Vue I18n、Element Plus |
| 语言 | TypeScript |
| 构建与测试 | Vite、Vitest、vue-tsc、electron-builder |
| 自动更新 | electron-updater |
| SSH/SFTP | ssh2 |
| 终端 | xterm.js |
| SQL 编辑器 | CodeMirror 6 |
| MySQL | mysql2 |
| PostgreSQL | pg |
| Oracle | oracledb（Thin 优先） |

## 代码结构

```text
LiteConnect/
├── electron/                    # Electron 主进程
│   ├── application/             # 延迟服务装配、AI/巡检工厂与退出协调
│   ├── db/                      # 数据库会话、驱动、SSH 隧道、查询与导出
│   │   └── drivers/             # MySQL / PostgreSQL / Oracle 驱动
│   ├── docker/                  # Docker API 传输、容器操作、日志与 exec
│   ├── ai/                      # AI 服务域：execution / tools / providers / history / workspace / schedules
│   ├── mcp/                     # SSH MCP runtime、HTTP 网关、工具实现
│   ├── ipc/                     # renderer/main IPC 注册与输入校验
│   ├── ssh/                     # SSH、SFTP、转发、监控和传输任务
│   ├── store/                   # 连接、凭据、设置、查询历史与命令历史
│   ├── utils/                   # 主进程通用工具
│   ├── window/                  # BrowserWindow 创建、多窗口注册
│   ├── main.ts                  # 主进程入口和退出清理
│   └── preload.ts               # 暴露给 renderer 的受控 API
├── shared/                      # main 与 renderer 共用的纯逻辑
├── src/                         # Vue renderer
│   ├── components/              # 按域划分的 UI 组件
│   │   ├── ai/                  # AI 侧栏、聊天、巡检与设置组件
│   │   ├── connections/         # 连接列表、表单与凭据
│   │   ├── database/            # 数据库工作区
│   │   ├── docker/              # Docker 工作区（含容器终端）
│   │   ├── sftp/                # SFTP 侧栏与传输
│   │   ├── settings/            # 设置子页
│   │   ├── terminal/            # 终端标签与分屏
│   │   └── icons/               # 应用图标组件
│   ├── composables/             # 会话和 UI 状态逻辑（按域分子目录）
│   ├── i18n/                    # renderer 国际化配置与文案
│   ├── styles/                  # 全局样式
│   ├── utils/                   # renderer 纯工具和策略
│   ├── views/                   # 连接、数据库和设置页面
│   ├── App.vue
│   └── main.ts                  # renderer 入口
├── scripts/                     # 仓库维护脚本
├── build/                       # electron-builder 资源与第三方安装器
├── public/                      # renderer 静态资源
├── electron-builder.yml
├── vite.config.ts
├── vitest.config.ts
└── package.json
```

### 主进程与渲染进程

- `electron/main.ts` 是入口装配根，通过 `electron/application/` 管理延迟服务、巡检启动与退出收尾；IPC 接收已构造服务。
- `electron/preload.ts` 通过 context bridge 暴露有限的调用接口。
- `electron/ipc/` 负责 IPC 参数校验和调用主进程服务。
- `electron/window/` 管理主窗口与独立会话窗口。
- `src/components/` 和 `src/composables/` 负责界面及 renderer 状态。
- SSH、数据库和 Docker 的 socket、stream、日志、exec 及连接资源由主进程持有。
- 应用内 AI 与外部 MCP 客户端共用 `electron/mcp` 工具运行时；HTTP 网关仅绑定 loopback。

LiteAI 的模块职责与依赖方向见 [架构说明](../ARCHITECTURE.md#liteai-modules)，执行和中断协议见 [AI 执行服务](AI-RUNTIME.md)。前端 `useAiChat` 是对话操作入口，`chat/` 管理会话状态、历史和配置；`workspace/useAiWorkspace` 管理独立工作区生命周期。跨模块 UI 类型放在 `src/domain/ai/`，不从 composable 导入类型。新增代码直接导入实际模块路径，避免根目录再建立转发文件。

已完成的清理与后续治理顺序统一记录在 [架构说明](../ARCHITECTURE.md#governance-status-and-next-steps)，不另设重复的审查或方案文档。

## 开发

建议使用 Node.js 22（与 CI 保持一致）及 npm 9 或更高版本。主进程的数据存储使用 `node:sqlite`，不支持 Node.js 18。

CI 和正式发布使用 `npm ci`，以 `package-lock.json` 为依赖基线。首次安装和复现 CI 环境：

```bash
npm ci
```

仓库仅维护 npm 的 `package-lock.json`，已移除解析版本不同的 pnpm 锁文件。不要交替使用其他包管理器生成第二份锁文件。`npm run check:dependencies` 会检查锁文件唯一性、根包版本和依赖声明是否一致；lint 与生产构建会自动执行。排查依赖差异时，在独立代码副本中运行 `npm ci` 验证，不覆盖正在运行的开发版依赖。

启动开发环境：

```bash
npm run dev
```

Windows 开发版以 `LiteConnect Dev` 注册独立的开始菜单入口与任务栏标识，使用项目图标。启动时会迁移旧版误注册的 `Electron.lnk`：只有 AppID 属于 LiteConnect 开发版，且目标位于当前项目的 `node_modules` 内时才会处理；其他应用的 Electron 快捷方式保持不变。

开发版默认使用独立数据目录，不会读取或修改已安装正式版的连接、凭据、设置、AI 历史、日志和数据库。默认位置为：

- Windows：`%APPDATA%\LiteConnect-Dev\`
- macOS：`~/Library/Application Support/LiteConnect-Dev/`
- Linux：Electron `appData` 目录下的 `LiteConnect-Dev/`

测试数据迁移或需要一次性独立配置时，可使用仓库内的隔离数据目录：

```bash
npm run dev:isolated
```

`dev:isolated` 默认使用仓库根目录下的 `.liteconnect-dev-data/`（已加入 `.gitignore`）。也可以指定其他目录；相对路径按仓库根目录解析：

```powershell
$env:LITECONNECT_DEV_USER_DATA_DIR = "$PWD\\tmp\\migration-profile"
npm run dev:isolated
```

把待迁移的旧版 JSON/JSONL 测试数据放入该目录后启动应用，即可验证自动迁移。该开关仅在开发版生效，打包后的应用会忽略它；不要使用 Electron 的 `--user-data-dir` 代替，因为它不保证改变 LiteConnect 的业务数据目录。若需要清空普通开发环境，关闭开发版后删除 `LiteConnect-Dev` 目录即可，不会影响正式版。

### 模拟 SSH 终端高延迟

在开发版窗口按 `F12` 或 `Ctrl+Shift+I` 打开开发者工具，切换到 Console 标签。

在开发版的开发者工具 Console 执行以下命令，然后新开一个 SSH 终端标签：

```js
sessionStorage.setItem('liteconnect:terminal-simulated-latency-ms', '1500')
sessionStorage.setItem('liteconnect:terminal-typing-diagnostics', '1')
```

第一项会在终端收到 SSH 输出后额外等待 1500 毫秒再交给终端渲染，最大值为 5000 毫秒；它只在开发版和当前应用窗口中生效，关闭窗口后不会保留。模拟会延迟该标签的所有输出，包括提示符。第二项会在 Console 输出 `[TerminalTyping]` 的输入处理、按键到首段输出、输出到 xterm 写入完成的耗时。首段输出可能是服务器主动发送的数据，因此这组数字用于比较测试，不等同于精确网络 RTT。

要比较本地预览回显的效果，在「设置 → 终端」开启「本地预览回显」，保存后回到 SSH 标签输入普通命令。开关默认关闭；预览字符为浅色，服务器回显仍是最终显示内容。

测试完成后执行下面的命令，再新开标签恢复正常：

```js
sessionStorage.removeItem('liteconnect:terminal-simulated-latency-ms')
sessionStorage.removeItem('liteconnect:terminal-typing-diagnostics')
```

如果曾按旧版说明使用 `localStorage`，还需执行 `localStorage.removeItem('liteconnect:terminal-simulated-latency-ms')` 清除旧值；新版不再读取它。已打开的终端标签要重新打开才会丢弃先前创建的延迟队列。

不连接服务器也可以运行假时钟测试，覆盖 1500 毫秒回显、输出顺序和会话销毁：

```bash
npx vitest run src/composables/terminal/terminalTypingLatency.test.ts src/utils/terminal/localEchoModel.test.ts
```

类型检查和测试：

```bash
npm run typecheck
npm test
```

`typecheck` 同时检查 renderer/shared、Electron 主进程/shared 和独立的 SFTP IPC 契约，CI 和 `build` 也执行这三部分。契约检查包含错误参数、返回值、通道类别和事件载荷的类型反例。
renderer/shared 与主进程/shared 都检查未使用的局部变量和参数；导出函数无引用仍需单独审查，不能仅靠类型检查判定为无用。
局部修改可单独运行 `npm run typecheck:renderer` 或 `npm run typecheck:main`。
主进程检查只生成 `node_modules/.cache/litessh/` 下的增量缓存，不输出 JavaScript。

构建应用：

```bash
npm run build
```

生成桌面安装包：

```bash
npm run electron:build
```

安装包输出目录为 `release/`（见 `electron-builder.yml`）。本机 `npm run electron:build` 只打当前操作系统的包。

## 发版

公开仓库用 GitHub Actions 标准 runner 打包（Windows / macOS / Linux 均免费）。推送与 `package.json` 一致的版本 tag：

```bash
# 先同步 package.json、package-lock.json 中的版本，
# 准备 docs/releases/v1.0.0.md，并完成检查、提交和推送
git tag v1.0.0
git push origin v1.0.0
```

工作流见 `.github/workflows/release.yml`，三个任务并行：

| 平台 | 产物 |
|---|---|
| Windows x64 | NSIS `LiteConnect-Setup-<version>.exe`、对应 `.blockmap`、`latest.yml` |
| macOS (Actions 为 Apple Silicon) | `.dmg`、`.zip`、`latest-mac.yml` |
| Linux x64 | `.AppImage`、`.deb`、`latest-linux.yml` |

三个构建任务全部完成后，发布任务校验安装包和三平台更新清单，再统一创建公开 Release。说明正文读取 `docs/releases/<tag>.md`；标签版本必须与 `package.json` 一致。

Windows 默认生成未签名包，可配置本地证书库或微软云签名。启用后会校验主程序、安装包和自动更新配置，详见 [Windows 签名与发布](windows-release.md)。macOS 默认仍为未签名构建；配置 Developer ID 证书、公证凭据和 `MACOS_SIGNING_ENABLED=true` 后，Actions 会强制签名、公证并校验最终 DMG/ZIP，失败则停止发布。证书确认、Secrets 配置和旧版临时打开方式见 [macOS 签名与公证发布](macos-release.md)。VcXsrv 只打进 Windows 包。

也可在 Actions 里手动跑 **Release**（不打 tag）：只上传构建产物，不创建 GitHub Release。

## npm scripts

| 命令 | 作用 |
|---|---|
| `npm run dev` | 使用系统 `LiteConnect-Dev` 独立目录启动 Vite 和 Electron |
| `npm run dev:isolated` | 使用仓库内 `.liteconnect-dev-data/` 启动一次性隔离环境 |
| `npm run check:dependencies` | 检查唯一 npm 锁文件、根包版本与依赖声明 |
| `npm run check:architecture` | 用真实 ESLint 配置检查架构边界正反例，不向源码写入探针文件 |
| `npm run lint` | 检查依赖基线、架构边界与图标规范 |
| `npm run i18n:check` | 检查国际化键和消息格式 |
| `npm run typecheck` | 运行 renderer/shared 和 Electron 主进程的严格类型检查 |
| `npm run typecheck:renderer` | 单独检查 Vue renderer/shared |
| `npm run typecheck:main` | 单独检查 Electron 主进程/shared |
| `npm run typecheck:contracts` | 单独检查 SFTP IPC 契约与类型正反例 |
| `npm test` | 运行 Vitest 测试 |
| `npm run test:watch` | 以 watch 模式运行测试 |
| `npm run build` | 类型检查并构建 renderer 和 Electron 代码 |
| `npm run preview` | 预览 renderer 构建结果 |
| `npm run electron:build` | 构建并使用 electron-builder 打包 |

## AI 工具申请协议

每次侧栏工具调用都必须在 JSON 参数中携带 `risk` 和 `explanation`。例如，申请重启服务：

```json
{
  "command": "systemctl restart nginx",
  "risk": "write",
  "explanation": "重启 nginx 以应用配置，可能短暂影响网站连接。"
}
```

`risk` 只能是 `read`（只读）、`write`（修改）或 `privileged`（提权）。模型需用中文解释操作目的、涉及的资源和预期影响；`explanation` 必须是 1–500 字符的非空说明。缺少或无效的字段会导致本次不执行，要求模型补全申请。这两个字段用于应用审批，不会传给远端命令。

## Oracle 集成验收

**集成验收建议**

- [ ] 12c+ / 19c / 21c 直连，Service Name 与完整 connectString
- [ ] SSH 隧道到内网 Oracle（主机填 SSH 侧可达地址）
- [ ] `SELECT 1 FROM DUAL`、表树展开、分页、查询取消、事务提交/回滚、表导出取消
- [ ] 错误信息无明文密码 / connect string 泄露

