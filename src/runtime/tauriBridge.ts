/**
 * Thin runtime adapter that mounts `window.LiteConnect` onto the Rust + Tauri v2 backend
 * when running inside the Tauri shell (`window.__TAURI__`).
 *
 * When running inside Electron (where `electron/preload.ts` already defines `window.LiteConnect`),
 * `installTauriBridgeIfNeeded()` is a complete no-op.
 */

import { defaultWorkspaceLayout } from '@shared/workspaceLayout'
import { cloneDefaultTerminalHighlightRules } from '@shared/terminalHighlight'
import { resolveAppLocale, sanitizeLocalePreference } from '@shared/appLocale'
import { DEFAULT_MONITOR_ALERT_RULE } from '@shared/monitorAlerts'

type TauriInvoke = <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>

interface TauriChannel<T = unknown> {
  onmessage: ((event: T) => void) | null
}

interface TauriCore {
  invoke: TauriInvoke
  Channel: new <T = unknown>() => TauriChannel<T>
}

interface TauriGlobal {
  core?: TauriCore
}

interface RustTerminalEvent {
  kind: 'data' | 'stateChanged' | 'exitStatus' | 'closed'
  sessionId: string
  dataB64?: string
  code?: number
  reason?: string
}

interface RustTransferEvent {
  kind: 'progress' | 'completed' | 'cancelled' | 'failed'
  transferId: string
  transferredBytes?: number
  totalBytes?: number
  bytesPerSec?: number
  elapsedMs?: number
  message?: string
}

interface RustAiStreamEvent {
  kind: 'delta' | 'reasoning' | 'usage' | 'done' | 'error'
  requestId: string
  text?: string
  usage?: { inputTokens?: number; outputTokens?: number; totalTokens?: number }
  finishReason?: string
  message?: string
}

interface RustMcpStatus {
  running: boolean
  url: string
  port: number
  token: string
}

function buildMcpHttpStatus(
  raw: RustMcpStatus,
  approvalMode: 'auto' | 'ask-destructive' | 'deny-destructive',
) {
  const port = raw.port || 18921
  const url = raw.url || `http://127.0.0.1:${port}/mcp`
  const token = raw.token || ''
  const authHeader = token ? `Bearer ${token}` : 'Bearer <token>'
  const genericJson = JSON.stringify(
    {
      mcpServers: {
        liteconnect: {
          url,
          headers: { Authorization: authHeader },
        },
      },
    },
    null,
    2,
  )
  return {
    enabled: raw.running,
    listening: raw.running,
    host: '127.0.0.1',
    port,
    url,
    token,
    lastError: null,
    approvalMode,
    snippets: {
      claudeCode: `claude mcp add --transport http liteconnect ${url} --header "Authorization: ${authHeader}"`,
      codex: `[mcp_servers.liteconnect]\nurl = "${url}"\nbearer_token = "${token}"`,
      cursor: genericJson,
      geminiCli: genericJson,
      copilot: genericJson,
      openCode: genericJson,
      generic: genericJson,
    },
  }
}

function createDefaultSettings(): Record<string, unknown> {
  return {
    sshWorkspaceLayout: defaultWorkspaceLayout(),
    theme: 'dark',
    customColors: null,
    uiDensity: 'standard',
    uiFontSize: 'standard',
    titlebarResourcesVisible: false,
    titlebarShortcutsVisible: true,
    downloadPath: '',
    configuredDownloadPath: '',
    defaultDownloadPath: '',
    terminalFontSize: 14,
    terminalFontFamily: 'Cascadia Code, Fira Code, Consolas, Courier New, monospace',
    terminalPalette: 'auto',
    terminalScrollback: 5000,
    terminalPasteConfirmEnabled: true,
    terminalPasteConfirmMaxChars: 4000,
    terminalCommandSuggestEnabled: false,
    terminalLocalEchoEnabled: false,
    terminalHighlightEnabled: true,
    terminalHighlightRules: cloneDefaultTerminalHighlightRules(),
    terminalCommandHistoryExcludePatterns: [],
    downloadConflictStrategy: 'rename',
    dirTransferConcurrency: 3,
    dirTransferFailPolicy: 'stop',
    sftpFontSize: 12,
    dbFontFamily: 'Cascadia Code, Consolas, monospace',
    dbFontSize: 13,
    dbPageSize: 100,
    dbConfirmDangerousSql: true,
    dbDefaultMaxRows: 1000,
    dbDefaultQueryTimeoutSec: 30,
    dbDefaultRunScope: 'smart',
    dbOpenMode: 'tab',
    latencyEnabled: true,
    latencyIntervalMs: 5000,
    connectionUsageStatsEnabled: true,
    connectionSortMode: 'custom',
    fancyCursorEnabled: false,
    fancyCursorStyle: 'ring',
    appBackground: { fileName: '', fit: 'cover', overlay: 0.72, imageUrl: '' },
    monitorEnabled: false,
    monitorIntervalMs: 3000,
    autoReconnectEnabled: true,
    autoReconnectMaxRetries: 3,
    workspaceRestoreEnabled: false,
    closeToTrayEnabled: false,
    globalHotkeyEnabled: false,
    globalHotkey: 'Alt+Shift+L',
    sessionLogEnabled: false,
    x11AutoStartEnabled: false,
    x11ServerPath: '',
    recentDownloadPaths: [],
    locale: 'zh-CN',
    localePreference: 'zh-CN',
    localeConfigured: true,
  }
}

function createDefaultAiSettings(): Record<string, unknown> {
  return {
    providers: [],
    activeProviderId: null,
    activeModel: '',
    systemPrompt: '',
    toolPermission: 'ask',
  }
}

const textEncoder = new TextEncoder()

function encodeBase64(text: string): string {
  const bytes = textEncoder.encode(text)
  let binary = ''
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i])
  return btoa(binary)
}

function decodeBase64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i)
  return bytes
}

export function isTauriRuntime(): boolean {
  const g = window as unknown as { __TAURI__?: TauriGlobal }
  return Boolean(g.__TAURI__?.core?.invoke)
}

/** Methods intentionally absent so Vue feature-detection (`typeof api.x === 'function'`) takes safe fallbacks. */
const FEATURE_DETECTED_UNIMPLEMENTED = new Set([
  'sshReconnect',
  'onSshReconnected',
  'syncSystemLocale',
])

export function installTauriBridgeIfNeeded(): boolean {
  if (typeof window === 'undefined') return false
  if ((window as unknown as { LiteConnect?: unknown }).LiteConnect) return false

  const core = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__?.core
  if (!core?.invoke || !core.Channel) return false

  const { invoke, Channel } = core

  // Per-session & global listener registries matching Electron preload semantics
  const sshDataListeners = new Map<string, Set<(data: string) => void>>()
  const pendingSshBuffers = new Map<string, string[]>()
  const sshClosedListeners = new Map<string, Set<() => void>>()
  const sshErrorListeners = new Map<string, Set<(err: string) => void>>()
  const hostKeyMismatchListeners = new Set<(payload: Record<string, unknown>) => void>()
  const pendingHostKeys = new Map<string, { host: string; port: number; fingerprint: string }>()
  const aiStreamListeners = new Map<string, Set<(payload: Record<string, unknown>) => void>>()
  const settingsChangedListeners = new Set<(change: { settings: Record<string, unknown>; changed: string[] }) => void>()

  const transferStartListeners = new Set<(...args: unknown[]) => void>()
  const transferProgressListeners = new Set<(...args: unknown[]) => void>()
  const transferCompleteListeners = new Set<(...args: unknown[]) => void>()
  const transferErrorListeners = new Set<(...args: unknown[]) => void>()

  const dockerLogDataListeners = new Set<(payload: Record<string, unknown>) => void>()
  const dockerLogStateListeners = new Set<(payload: Record<string, unknown>) => void>()
  const dockerExecDataListeners = new Set<(payload: Record<string, unknown>) => void>()
  const dockerExecStateListeners = new Set<(payload: Record<string, unknown>) => void>()
  const monitorDataListeners = new Map<string, Set<(data: Record<string, unknown>) => void>>()
  const sshLatencyListeners = new Map<string, Set<(ms: number) => void>>()
  const latencyTimers = new Map<string, ReturnType<typeof setInterval>>()

  let cachedSettings: Record<string, unknown> = createDefaultSettings()
  let cachedAiSettings: Record<string, unknown> = createDefaultAiSettings()
  let cachedSnippets: unknown[] = []
  let mcpApprovalMode: 'auto' | 'ask-destructive' | 'deny-destructive' = 'ask-destructive'
  let recentConnectionIds: string[] = []
  const monitorAlertRules = new Map<string, Record<string, unknown>>()
  const aiSessionStores = new Map<string, { version: 1; activeThreadId: string; threads: Array<Record<string, unknown>>; defaultContextFiles: unknown[] }>()

  function getOrCreateAiStore(sessionId: string) {
    let store = aiSessionStores.get(sessionId)
    if (!store) {
      store = { version: 1, activeThreadId: '', threads: [], defaultContextFiles: [] }
      aiSessionStores.set(sessionId, store)
    }
    return store
  }

  function addMapListener<T>(map: Map<string, Set<T>>, key: string, cb: T): () => void {
    let set = map.get(key)
    if (!set) {
      set = new Set()
      map.set(key, set)
    }
    set.add(cb)
    return () => {
      set?.delete(cb)
      if (set && set.size === 0) map.delete(key)
    }
  }

  function addSetListener<T>(set: Set<T>, cb: T): () => void {
    set.add(cb)
    return () => {
      set.delete(cb)
    }
  }

  async function loadMergedSettings(): Promise<Record<string, unknown>> {
    try {
      const stored = await invoke<Record<string, unknown> | null>('get_settings_json')
      cachedSettings = { ...createDefaultSettings(), ...(stored || {}) }
    } catch {
      cachedSettings = createDefaultSettings()
    }
    return cachedSettings
  }

  async function persistSettingsPatch(patch: Record<string, unknown>): Promise<Record<string, unknown>> {
    const nextPatch = { ...patch }
    if ('localePreference' in nextPatch) {
      const pref = sanitizeLocalePreference(nextPatch.localePreference)
      nextPatch.localePreference = pref
      nextPatch.locale = resolveAppLocale(pref, navigator.languages ? [...navigator.languages] : [navigator.language])
      nextPatch.localeConfigured = true
    }
    cachedSettings = { ...cachedSettings, ...nextPatch }
    await invoke('set_settings_json', { settings: cachedSettings })
    const changed = Object.keys(nextPatch)
    settingsChangedListeners.forEach((cb) => cb({ settings: cachedSettings, changed }))
    return cachedSettings
  }

  function settingValue<T>(key: string, fallback: T): Promise<T> {
    const val = cachedSettings[key]
    return Promise.resolve((val !== undefined && val !== null ? val : fallback) as T)
  }

  function setSingleSetting(key: string, value: unknown): Promise<void> {
    return persistSettingsPatch({ [key]: value }).then(() => undefined)
  }

  const impl: Record<string, unknown> = {
    async getAppBootstrap() {
      const [encryptionAvailable, settings, connections, groups] = await Promise.all([
        invoke<boolean>('is_encryption_available').catch(() => false),
        loadMergedSettings(),
        invoke<Array<Record<string, unknown>>>('list_connections').catch(() => []),
        invoke<unknown[]>('list_groups').catch(() => []),
      ])
      const recentConnections = recentConnectionIds
        .map((id) => connections.find((c) => c.id === id))
        .filter((c): c is Record<string, unknown> => Boolean(c))
      return {
        encryptionAvailable,
        settings,
        connections,
        groups,
        recentConnections,
        latencyEnabled: Boolean(settings.latencyEnabled),
        latencyIntervalMs: Number(settings.latencyIntervalMs || 5000),
        monitorEnabled: Boolean(settings.monitorEnabled),
        monitorIntervalMs: Number(settings.monitorIntervalMs || 3000),
        fancyCursorEnabled: Boolean(settings.fancyCursorEnabled),
        fancyCursorStyle: String(settings.fancyCursorStyle || 'ring'),
        appBackground: settings.appBackground || createDefaultSettings().appBackground,
        uiDensity: settings.uiDensity || 'standard',
        uiFontSize: settings.uiFontSize || 'standard',
      }
    },

    getAppInfo: () =>
      Promise.resolve({
        version: '0.1.0-rust',
        electron: 'Tauri v2',
        platform: navigator.platform || 'win32',
      }),
    getAppResourceStats: async () => {
      const health = await invoke<{
        activeSessionCount: number
        sftpSessionCount: number
        dbSessionCount: number
      }>('app_health').catch(() => ({
        activeSessionCount: 0,
        sftpSessionCount: 0,
        dbSessionCount: 0,
      }))
      return {
        collectedAt: Date.now(),
        processes: [],
        totalWorkingSetBytes: 0,
        features: [
          { id: 'electron', count: 0, estimatedBytes: 0 },
          { id: 'ssh', count: health.activeSessionCount, estimatedBytes: null },
          { id: 'sftp', count: health.sftpSessionCount, estimatedBytes: null },
          { id: 'database', count: health.dbSessionCount, estimatedBytes: null },
          { id: 'ai', count: 0, estimatedBytes: null },
        ],
        sshSessionCount: health.activeSessionCount,
        sftpChannelCount: health.sftpSessionCount,
        dbSessionCount: health.dbSessionCount,
        windows: { main: true, database: false, detached: 0 },
      }
    },
    getAutoUpdateEnabled: () => Promise.resolve(false),
    getUpdateStatus: () => Promise.resolve({ status: 'not-available' }),
    checkForUpdates: () => Promise.resolve({ ok: false, error: 'Updater disabled in Tauri experiment' }),
    downloadUpdate: () => Promise.resolve({ ok: false, error: 'Updater disabled in Tauri experiment' }),
    cancelUpdateDownload: () => Promise.resolve({ ok: false }),

    isEncryptionAvailable: () => invoke<boolean>('is_encryption_available'),
    getConnections: () => invoke<unknown[]>('list_connections'),
    getConnectionSecrets: (id: string) => invoke('get_connection_secrets', { id }),
    getConnectionPassword: (id: string) =>
      invoke<{ password: string }>('get_connection_secrets', { id }).then((res) => res.password),
    async saveConnection(conn: Record<string, unknown>) {
      const now = Date.now()
      const cleanId = typeof conn.id === 'string' && conn.id.trim() ? conn.id.trim() : crypto.randomUUID()
      const payload: Record<string, unknown> = {}
      for (const [k, v] of Object.entries(conn)) {
        if (v !== undefined && v !== null) payload[k] = v
      }
      payload.id = cleanId
      payload.name = String(conn.name ?? '').trim()
      payload.host = String(conn.host ?? '').trim()
      payload.port = Number(conn.port) || 22
      payload.username = String(conn.username ?? '').trim()
      payload.password = typeof conn.password === 'string' ? conn.password : ''
      payload.createdAt = typeof conn.createdAt === 'number' && Number.isFinite(conn.createdAt) ? conn.createdAt : now
      payload.updatedAt = now
      if (payload.x11Mode !== 'auto' && payload.x11Mode !== 'off' && payload.x11Mode !== 'custom') {
        delete payload.x11Mode
      }
      try {
        return await invoke('save_connection', { connection: payload })
      } catch (err: unknown) {
        const msg = (err as { message?: string })?.message || String(err)
        throw new Error(msg)
      }
    },
    deleteConnection: (id: string) => invoke<boolean>('delete_connection', { id }),
    async setConnectionPinned(id: string, pinned: boolean) {
      const list = await invoke<Array<Record<string, unknown>>>('list_connections')
      const target = list.find((c) => c.id === id)
      if (!target) throw new Error('Connection not found')
      return invoke('save_connection', {
        connection: { ...target, password: '', pinned, updatedAt: Date.now() },
      })
    },
    async updateConnectionGroup(id: string, groupId: string | undefined) {
      const list = await invoke<Array<Record<string, unknown>>>('list_connections')
      const target = list.find((c) => c.id === id)
      if (!target) throw new Error('Connection not found')
      const next: Record<string, unknown> = { ...target, password: '', updatedAt: Date.now() }
      if (groupId) next.group = groupId
      else delete next.group
      return invoke('save_connection', { connection: next })
    },

    getSavedCredentials: () => Promise.resolve([]),
    getSavedCredentialPassword: () => Promise.resolve(''),
    saveSavedCredential: () => Promise.reject(new Error('Saved credentials are not yet migrated to Rust')),

    getGroups: () => invoke<unknown[]>('list_groups'),
    saveGroup: (group: Record<string, unknown>) => {
      const payload: Record<string, unknown> = {}
      for (const [k, v] of Object.entries(group)) {
        if (v !== undefined) payload[k] = v
      }
      payload.id = typeof group.id === 'string' && group.id.trim() ? group.id.trim() : crypto.randomUUID()
      payload.order = Number(group.order ?? 0)
      payload.isDefault = Boolean(group.isDefault)
      return invoke('save_group', { group: payload })
    },
    deleteGroup: (id: string) => invoke<boolean>('delete_group', { id }),

    getAllSettings: () => loadMergedSettings(),
    setManySettings: (patch: Record<string, unknown>) => persistSettingsPatch(patch),
    onSettingsChanged: (cb: (change: { settings: Record<string, unknown>; changed: string[] }) => void) =>
      addSetListener(settingsChangedListeners, cb),
    getRendererState: (key: string) => invoke<string | null>('get_renderer_state', { key }),
    setRendererState: (key: string, value: string | null) =>
      invoke<void>('set_renderer_state', { key, value }),

    // --- Typed settings getters/setters ---
    getTerminalFontSize: () => settingValue<number>('terminalFontSize', 14),
    setTerminalFontSize: (size: number) => setSingleSetting('terminalFontSize', size),
    getTerminalFontFamily: () =>
      settingValue<string>('terminalFontFamily', 'Cascadia Code, Fira Code, Consolas, Courier New, monospace'),
    setTerminalFontFamily: (family: string) => setSingleSetting('terminalFontFamily', family),
    getTerminalPalette: () => settingValue<string>('terminalPalette', 'auto'),
    setTerminalPalette: (palette: string) => setSingleSetting('terminalPalette', palette),
    getTerminalScrollback: () => settingValue<number>('terminalScrollback', 5000),
    setTerminalScrollback: (n: number) => setSingleSetting('terminalScrollback', n),
    getTerminalPasteConfirmEnabled: () => settingValue<boolean>('terminalPasteConfirmEnabled', true),
    setTerminalPasteConfirmEnabled: (enabled: boolean) => setSingleSetting('terminalPasteConfirmEnabled', enabled),
    getTerminalPasteConfirmMaxChars: () => settingValue<number>('terminalPasteConfirmMaxChars', 4000),
    setTerminalPasteConfirmMaxChars: (n: number) => setSingleSetting('terminalPasteConfirmMaxChars', n),
    getTerminalCommandSuggestEnabled: () => settingValue<boolean>('terminalCommandSuggestEnabled', false),
    setTerminalCommandSuggestEnabled: (enabled: boolean) => setSingleSetting('terminalCommandSuggestEnabled', enabled),
    getDbFontFamily: () => settingValue<string>('dbFontFamily', 'Cascadia Code, Consolas, monospace'),
    setDbFontFamily: (family: string) => setSingleSetting('dbFontFamily', family),
    getDbFontSize: () => settingValue<number>('dbFontSize', 13),
    setDbFontSize: (size: number) => setSingleSetting('dbFontSize', size),
    getDbPageSize: () => settingValue<number>('dbPageSize', 100),
    setDbPageSize: (size: number) => setSingleSetting('dbPageSize', size),
    getDbConfirmDangerousSql: () => settingValue<boolean>('dbConfirmDangerousSql', true),
    setDbConfirmDangerousSql: (enabled: boolean) => setSingleSetting('dbConfirmDangerousSql', enabled),
    getDbDefaultMaxRows: () => settingValue<number>('dbDefaultMaxRows', 1000),
    setDbDefaultMaxRows: (n: number) => setSingleSetting('dbDefaultMaxRows', n),
    getDbDefaultQueryTimeoutSec: () => settingValue<number>('dbDefaultQueryTimeoutSec', 30),
    setDbDefaultQueryTimeoutSec: (sec: number) => setSingleSetting('dbDefaultQueryTimeoutSec', sec),
    getDbDefaultRunScope: () => settingValue<string>('dbDefaultRunScope', 'smart'),
    setDbDefaultRunScope: (scope: string) => setSingleSetting('dbDefaultRunScope', scope),
    getLatencyEnabled: () => settingValue<boolean>('latencyEnabled', true),
    setLatencyEnabled: (enabled: boolean) => setSingleSetting('latencyEnabled', enabled),
    getLatencyIntervalMs: () => settingValue<number>('latencyIntervalMs', 5000),
    setLatencyIntervalMs: (ms: number) => setSingleSetting('latencyIntervalMs', ms),
    getMonitorEnabled: () => settingValue<boolean>('monitorEnabled', false),
    setMonitorEnabled: (enabled: boolean) => setSingleSetting('monitorEnabled', enabled),
    getMonitorIntervalMs: () => settingValue<number>('monitorIntervalMs', 3000),
    setMonitorIntervalMs: (ms: number) => setSingleSetting('monitorIntervalMs', ms),
    getAutoReconnectEnabled: () => settingValue<boolean>('autoReconnectEnabled', true),
    setAutoReconnectEnabled: (enabled: boolean) => setSingleSetting('autoReconnectEnabled', enabled),
    getAutoReconnectMaxRetries: () => settingValue<number>('autoReconnectMaxRetries', 3),
    setAutoReconnectMaxRetries: (n: number) => setSingleSetting('autoReconnectMaxRetries', n),
    getConnectionUsageStatsEnabled: () => settingValue<boolean>('connectionUsageStatsEnabled', true),
    setConnectionUsageStatsEnabled: (enabled: boolean) => setSingleSetting('connectionUsageStatsEnabled', enabled),
    getWorkspaceRestoreEnabled: () => settingValue<boolean>('workspaceRestoreEnabled', false),
    setWorkspaceRestoreEnabled: (enabled: boolean) => setSingleSetting('workspaceRestoreEnabled', enabled),
    getWorkspaceTabs: () => Promise.resolve(null),
    getDownloadConflictStrategy: () => settingValue<string>('downloadConflictStrategy', 'rename'),
    setDownloadConflictStrategy: (s: string) => setSingleSetting('downloadConflictStrategy', s),
    getDirTransferConcurrency: () => settingValue<number>('dirTransferConcurrency', 3),
    setDirTransferConcurrency: (n: number) => setSingleSetting('dirTransferConcurrency', n),
    getDirTransferFailPolicy: () => settingValue<string>('dirTransferFailPolicy', 'stop'),
    setDirTransferFailPolicy: (p: string) => setSingleSetting('dirTransferFailPolicy', p),
    getDownloadPath: () => settingValue<string>('downloadPath', ''),
    getDefaultDownloadPath: () => settingValue<string>('defaultDownloadPath', ''),
    getConfiguredDownloadPath: () => settingValue<string>('configuredDownloadPath', ''),
    getAppBackground: () => settingValue('appBackground', createDefaultSettings().appBackground),
    getFancyCursorEnabled: () => settingValue<boolean>('fancyCursorEnabled', false),
    getFancyCursorStyle: () => settingValue<string>('fancyCursorStyle', 'ring'),
    getX11AutoStartEnabled: () => Promise.resolve(false),
    getX11ServerPath: () => Promise.resolve(''),
    getX11ServerStatus: () =>
      Promise.resolve({
        autoStart: false,
        executablePath: '',
        resolvedExecutablePath: null,
        platform: 'win32',
        supported: false,
        bundled: false,
      }),
    testX11Server: () =>
      Promise.resolve({
        ready: false,
        started: false,
        host: '127.0.0.1',
        port: 6000,
        display: 0,
        message: 'X11 is not configured in Tauri mode',
      }),
    killResidualX11Process: () => Promise.resolve({ ok: false, process: '', pid: 0 }),
    getBundledX11InstallerStatus: () => Promise.resolve({ available: false }),

    // --- Command snippets & shell command history ---
    getCommandSnippets: () => Promise.resolve(cachedSnippets),
    setCommandSnippets: (snippets: unknown[]) => {
      cachedSnippets = Array.isArray(snippets) ? snippets : []
      return Promise.resolve(cachedSnippets)
    },
    listShellCommandHistory: () => Promise.resolve([]),
    pushShellCommandHistory: () => Promise.resolve([]),
    removeShellCommandHistory: () => Promise.resolve([]),
    clearShellCommandHistory: () => Promise.resolve(true),

    // --- Monitor (`lc-ssh` MonitorService) ---
    monitorStart(connectionId: string, sessionId: string) {
      const channel = new Channel<Record<string, unknown>>()
      channel.onmessage = (data) => {
        if (!data) return
        monitorDataListeners.get(connectionId)?.forEach((cb) => cb(data))
      }
      const intervalMs = Number(cachedSettings.monitorIntervalMs || 3000)
      return invoke<void>('monitor_start', {
        connectionId,
        sessionId,
        intervalMs,
        onData: channel,
      })
    },
    monitorStop: (connectionId: string) => invoke<void>('monitor_stop', { connectionId }),
    onMonitorData: (connectionId: string, cb: (data: Record<string, unknown>) => void) =>
      addMapListener(monitorDataListeners, connectionId, cb),
    monitorGetAlertRule: (connectionId: string) =>
      Promise.resolve(monitorAlertRules.get(connectionId) ?? { ...DEFAULT_MONITOR_ALERT_RULE }),
    monitorSetAlertRule: (connectionId: string, rule: Record<string, unknown>) => {
      const merged = { ...DEFAULT_MONITOR_ALERT_RULE, ...rule }
      monitorAlertRules.set(connectionId, merged)
      return Promise.resolve(merged)
    },
    monitorGetBackgroundStatus: () => Promise.resolve({ state: 'off' }),

    // --- Docker over SSH (`lc-docker`) ---
    dockerProbe: (sessionId: string) => invoke('docker_probe', { sessionId }),
    dockerListContainers: (sessionId: string) => invoke('docker_list_containers', { sessionId }),
    dockerInspectContainer: (sessionId: string, containerId: string) =>
      invoke('docker_inspect_container', { sessionId, containerId }),
    dockerContainerAction: (sessionId: string, containerId: string, action: string) =>
      invoke('docker_container_action', { sessionId, containerId, action }),
    dockerStartContainerLogs(
      sessionId: string,
      containerId: string,
      options: { tail: number; follow: boolean; requestId: string },
    ) {
      const channel = new Channel<Record<string, unknown>>()
      channel.onmessage = (ev) => {
        if (!ev) return
        if (ev.kind === 'data') {
          dockerLogDataListeners.forEach((cb) => cb(ev))
        } else if (ev.kind === 'state') {
          dockerLogStateListeners.forEach((cb) => cb(ev))
        }
      }
      return invoke('docker_start_container_logs', {
        sessionId,
        containerId,
        tail: options.tail,
        follow: options.follow,
        requestId: options.requestId,
        onEvent: channel,
      })
    },
    dockerStopContainerLogs: (streamId: string) => invoke('docker_stop_container_logs', { streamId }),
    onDockerContainerLogData: (cb: (payload: Record<string, unknown>) => void) =>
      addSetListener(dockerLogDataListeners, cb),
    onDockerContainerLogState: (cb: (payload: Record<string, unknown>) => void) =>
      addSetListener(dockerLogStateListeners, cb),
    dockerStartContainerExec(
      sessionId: string,
      containerId: string,
      options: { shell: string; requestId: string; cols: number; rows: number },
    ) {
      const channel = new Channel<Record<string, unknown>>()
      channel.onmessage = (ev) => {
        if (!ev) return
        if (ev.kind === 'data' && typeof ev.dataB64 === 'string') {
          const bytes = decodeBase64ToBytes(ev.dataB64)
          const buf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength)
          dockerExecDataListeners.forEach((cb) =>
            cb({
              requestId: ev.requestId,
              terminalId: ev.terminalId,
              sequence: ev.sequence,
              data: buf,
            }),
          )
        } else if (ev.kind === 'state') {
          dockerExecStateListeners.forEach((cb) => cb(ev))
        }
      }
      return invoke('docker_start_container_exec', {
        sessionId,
        containerId,
        shell: options.shell,
        requestId: options.requestId,
        cols: options.cols,
        rows: options.rows,
        onEvent: channel,
      })
    },
    dockerWriteContainerExec: (terminalId: string, data: string) =>
      invoke('docker_write_container_exec', { terminalId, dataB64: encodeBase64(data) }),
    dockerResizeContainerExec: (terminalId: string, cols: number, rows: number) =>
      invoke('docker_resize_container_exec', { terminalId, cols, rows }),
    dockerStopContainerExec: (terminalId: string) => invoke('docker_stop_container_exec', { terminalId }),
    onDockerContainerExecData: (cb: (payload: Record<string, unknown>) => void) =>
      addSetListener(dockerExecDataListeners, cb),
    onDockerContainerExecState: (cb: (payload: Record<string, unknown>) => void) =>
      addSetListener(dockerExecStateListeners, cb),

    sshExec: (sessionId: string, command: string, timeoutMs?: number) =>
      invoke<string>('ssh_exec', { sessionId, command, timeoutMs: timeoutMs ?? null }),

    // --- SSH lifecycle backed by `lc-ssh` + Tauri `ipc::Channel` ---
    async sshConnect(connectionId: string): Promise<string> {
      const channel = new Channel<RustTerminalEvent>()
      // Dedicated UTF-8 stream decoder per SSH session prevents cross-session garbling.
      const sessionDecoder = new TextDecoder('utf-8', { fatal: false })

      channel.onmessage = (ev) => {
        if (!ev) return
        if (ev.kind === 'data' && ev.dataB64) {
          const text = sessionDecoder.decode(decodeBase64ToBytes(ev.dataB64), { stream: true })
          const listeners = sshDataListeners.get(ev.sessionId)
          if (listeners && listeners.size > 0) {
            listeners.forEach((cb) => cb(text))
          } else {
            // Buffer until async `SshWorkspace` / `TerminalTab` mounts and calls `onSshData`.
            let buf = pendingSshBuffers.get(ev.sessionId)
            if (!buf) {
              buf = []
              pendingSshBuffers.set(ev.sessionId, buf)
            }
            buf.push(text)
          }
        } else if (ev.kind === 'closed') {
          pendingSshBuffers.delete(ev.sessionId)
          sshClosedListeners.get(ev.sessionId)?.forEach((cb) => cb())
        }
      }

      try {
        const snapshot = await invoke<{ sessionId: string }>('connect_saved_connection', {
          connectionId,
          cols: 120,
          rows: 36,
          onEvent: channel,
        })
        return snapshot.sessionId
      } catch (err: unknown) {
        const wire = err as {
          code?: string
          message?: string
          details?: { host?: string; port?: number; fingerprint?: string; existingFingerprint?: string }
        }
        if (
          (wire?.code === 'HOST_KEY_UNKNOWN' || wire?.code === 'HOST_KEY_MISMATCH') &&
          wire.details?.host &&
          wire.details?.fingerprint
        ) {
          pendingHostKeys.set(connectionId, {
            host: wire.details.host,
            port: wire.details.port || 22,
            fingerprint: wire.details.fingerprint,
          })
          hostKeyMismatchListeners.forEach((cb) =>
            cb({
              connectionId,
              host: wire.details?.host,
              port: wire.details?.port || 22,
              existingFingerprint: wire.details?.existingFingerprint || '',
              newFingerprint: wire.details?.fingerprint || '',
              role: 'target',
            }),
          )
        }
        throw new Error(wire?.message || String(err))
      }
    },

    sshTakeStartupNotices: () => Promise.resolve([]),
    sshMeasureLatency: (sessionId: string) =>
      invoke<number>('ssh_measure_latency', { sessionId }).catch(() => -1),
    sshStartLatencyMonitor(sessionId: string) {
      const prev = latencyTimers.get(sessionId)
      if (prev) clearInterval(prev)
      const poll = () => {
        void invoke<number>('ssh_measure_latency', { sessionId })
          .then((ms) => {
            sshLatencyListeners.get(sessionId)?.forEach((cb) => cb(ms))
          })
          .catch(() => {})
      }
      poll()
      const intervalMs = Math.max(2000, Number(cachedSettings.latencyIntervalMs || 5000))
      latencyTimers.set(sessionId, setInterval(poll, intervalMs))
      return Promise.resolve()
    },
    sshStopLatencyMonitor(sessionId: string) {
      const prev = latencyTimers.get(sessionId)
      if (prev) {
        clearInterval(prev)
        latencyTimers.delete(sessionId)
      }
      return Promise.resolve()
    },
    onSshLatency: (sessionId: string, cb: (ms: number) => void) =>
      addMapListener(sshLatencyListeners, sessionId, cb),

    async sshConfirmHostKey(connectionId: string): Promise<string> {
      const pending = pendingHostKeys.get(connectionId)
      if (!pending) throw new Error('No pending host key verification for connection')
      pendingHostKeys.delete(connectionId)
      await invoke('trust_host_key', pending)
      return pending.fingerprint
    },

    sshRejectHostKey(connectionId: string) {
      pendingHostKeys.delete(connectionId)
      return Promise.resolve()
    },

    sshListHostKeys: () => invoke<unknown[]>('list_known_hosts'),
    sshTrustHostKey: (host: string, port: number, fingerprintOrKey: string) =>
      invoke<{ fingerprint: string }>('trust_host_key', {
        host,
        port,
        fingerprint: fingerprintOrKey,
      }).then((res) => res.fingerprint),
    sshRemoveHostKey: (host: string, port: number) =>
      invoke('remove_known_host', { host, port }).then(() => undefined),
    sshDiagnoseConnectionParams: (params: Record<string, unknown>) =>
      invoke('ssh_diagnose_connection', {
        request: {
          connectionId: typeof params.connectionId === 'string' ? params.connectionId : null,
          host: String(params.host ?? '').trim(),
          port: Number(params.port) || 22,
          username: String(params.username ?? '').trim(),
          password: typeof params.password === 'string' && params.password ? params.password : null,
          privateKey: typeof params.privateKey === 'string' && params.privateKey.trim() ? params.privateKey : null,
          passphrase: null,
          cols: 80,
          rows: 24,
          keepaliveIntervalSecs: 0,
          connectTimeoutSecs: 15,
        },
      }),
    sshTestConnectionParams: (params: Record<string, unknown>) =>
      invoke('ssh_diagnose_connection', {
        request: {
          connectionId: typeof params.connectionId === 'string' ? params.connectionId : null,
          host: String(params.host ?? '').trim(),
          port: Number(params.port) || 22,
          username: String(params.username ?? '').trim(),
          password: typeof params.password === 'string' && params.password ? params.password : null,
          privateKey: typeof params.privateKey === 'string' && params.privateKey.trim() ? params.privateKey : null,
          passphrase: null,
          cols: 80,
          rows: 24,
          keepaliveIntervalSecs: 0,
          connectTimeoutSecs: 15,
        },
      }),
    sshTestConnection: (connectionId: string) =>
      invoke('ssh_diagnose_connection', {
        request: {
          connectionId,
          host: '',
          port: 22,
          username: '',
          password: null,
          privateKey: null,
          passphrase: null,
          cols: 80,
          rows: 24,
          keepaliveIntervalSecs: 0,
          connectTimeoutSecs: 15,
        },
      }),
    sshDisconnect: (sessionId: string) => {
      pendingSshBuffers.delete(sessionId)
      const timer = latencyTimers.get(sessionId)
      if (timer) {
        clearInterval(timer)
        latencyTimers.delete(sessionId)
      }
      return invoke('ssh_close', { sessionId }).then(() => undefined)
    },
    sshWrite: (sessionId: string, data: string) => {
      void invoke('ssh_write', { sessionId, dataB64: encodeBase64(data) }).catch((err) => {
        sshErrorListeners.get(sessionId)?.forEach((cb) => cb(String(err)))
      })
    },
    sshResize: (sessionId: string, cols: number, rows: number) => {
      void invoke('ssh_resize', { sessionId, cols, rows }).catch(() => {})
    },
    onSshData: (sessionId: string, cb: (data: string) => void) => {
      const unsub = addMapListener(sshDataListeners, sessionId, cb)
      const buffered = pendingSshBuffers.get(sessionId)
      if (buffered && buffered.length > 0) {
        pendingSshBuffers.delete(sessionId)
        const payload = buffered.join('')
        queueMicrotask(() => cb(payload))
      }
      return unsub
    },
    onSshClosed: (sessionId: string, cb: () => void) =>
      addMapListener(sshClosedListeners, sessionId, cb),
    onSshError: (sessionId: string, cb: (err: string) => void) =>
      addMapListener(sshErrorListeners, sessionId, cb),
    onSshHostKeyMismatch: (cb: (payload: Record<string, unknown>) => void) =>
      addSetListener(hostKeyMismatchListeners, cb),

    // --- SFTP backed by multiplexed `russh-sftp` pipeline & full CRUD/editor ---
    getPathForFile: (_file: File) => '',
    sftpInit: (sessionId: string) =>
      invoke('sftp_realpath', { sessionId, path: '.' }).then(() => undefined),
    sftpRealpath: (sessionId: string, remotePath: string) =>
      invoke<string>('sftp_realpath', { sessionId, path: remotePath }),
    sftpExecHome: (sessionId: string) =>
      invoke<string>('sftp_realpath', { sessionId, path: '.' }),
    sftpExists: (sessionId: string, remotePath: string, directoryOnly?: boolean) =>
      invoke<boolean>('sftp_exists', { sessionId, path: remotePath, directoryOnly: Boolean(directoryOnly) }).catch(() => false),
    sftpExtractArchive: () => Promise.resolve({ ok: false }),
    sftpStat: (sessionId: string, remotePath: string) =>
      invoke('sftp_stat', { sessionId, path: remotePath }),
    sftpMkdir: (sessionId: string, remotePath: string) =>
      invoke<void>('sftp_mkdir', { sessionId, path: remotePath }),
    sftpRename: (sessionId: string, oldPath: string, newPath: string) =>
      invoke<void>('sftp_rename', { sessionId, oldPath, newPath }),
    sftpDelete: (sessionId: string, remotePath: string, isDirectory?: boolean) =>
      invoke<void>('sftp_delete', { sessionId, path: remotePath, isDirectory: Boolean(isDirectory) }),
    sftpChmod: (sessionId: string, remotePath: string, mode: string) =>
      invoke<void>('sftp_chmod', { sessionId, path: remotePath, mode }),
    sftpReadFile: (sessionId: string, remotePath: string) =>
      invoke<string>('sftp_read_file', { sessionId, path: remotePath }),
    sftpWriteFile: (sessionId: string, remotePath: string, content: string) =>
      invoke<void>('sftp_write_file', { sessionId, path: remotePath, content }),
    sftpEditorSnapshot: (sessionId: string, remotePath: string) =>
      invoke('sftp_editor_snapshot', { sessionId, path: remotePath }),
    sftpEditorSave: (sessionId: string, remotePath: string, content: string, options: { revision: string }) =>
      invoke('sftp_editor_save', { sessionId, path: remotePath, content, revision: options?.revision || '' }),
    sftpDirectoryPreview: (_sessionId: string, localPath: string, remotePath: string) =>
      Promise.resolve({ localPath, remotePath, entries: [], skipped: 0 }),
    async sftpReaddir(sessionId: string, remotePath: string) {
      const entries = await invoke<
        Array<{
          name: string
          path: string
          isDir: boolean
          isSymlink: boolean
          size: number
          modifiedMs?: number
          permissions?: number
        }>
      >('sftp_list_dir', { sessionId, path: remotePath })
      return entries.map((item) => ({
        name: item.name,
        path: item.path,
        isDirectory: item.isDir,
        isSymlink: item.isSymlink,
        size: item.size,
        modifyTime: item.modifiedMs || 0,
        permissions: item.permissions ? item.permissions.toString(8) : '',
      }))
    },
    sftpDownload(
      sessionId: string,
      remotePath: string,
      fileName: string,
      transferId: string,
      options?: { localPath?: string },
    ) {
      const channel = new Channel<RustTransferEvent>()
      transferStartListeners.forEach((cb) =>
        cb(sessionId, transferId, fileName, options?.localPath || '', 'download', remotePath, 'file'),
      )
      channel.onmessage = (ev) => {
        if (!ev) return
        if (ev.kind === 'progress') {
          transferProgressListeners.forEach((cb) =>
            cb(sessionId, transferId, ev.transferredBytes || 0, ev.totalBytes || 0),
          )
        } else if (ev.kind === 'completed') {
          transferCompleteListeners.forEach((cb) => cb(sessionId, transferId, options?.localPath || ''))
        } else if (ev.kind === 'cancelled') {
          transferErrorListeners.forEach((cb) => cb(sessionId, transferId, 'Cancelled', 'cancelled'))
        } else if (ev.kind === 'failed') {
          transferErrorListeners.forEach((cb) => cb(sessionId, transferId, ev.message || 'Transfer failed'))
        }
      }
      void invoke('sftp_download', {
        sessionId,
        transferId,
        remotePath,
        localPath: options?.localPath || null,
        onEvent: channel,
      }).catch((err: unknown) => {
        const msg = (err as { message?: string })?.message || String(err)
        transferErrorListeners.forEach((cb) => cb(sessionId, transferId, msg))
      })
    },
    sftpCancelTransfer: (transferId: string) => {
      void invoke('sftp_cancel_transfer', { transferId }).catch(() => {})
    },
    onTransferStart: (cb: (...args: unknown[]) => void) => addSetListener(transferStartListeners, cb),
    onTransferProgress: (cb: (...args: unknown[]) => void) => addSetListener(transferProgressListeners, cb),
    onTransferComplete: (cb: (...args: unknown[]) => void) => addSetListener(transferCompleteListeners, cb),
    onTransferError: (cb: (...args: unknown[]) => void) => addSetListener(transferErrorListeners, cb),

    // --- Embedded Rust MCP HTTP Server (`lc-mcp`) ---
    mcpGetHttpStatus: async () => {
      const s = await invoke<RustMcpStatus>('mcp_get_status')
      return buildMcpHttpStatus(s, mcpApprovalMode)
    },
    mcpSetHttpEnabled: async (enabled: boolean) => {
      const s = await invoke<RustMcpStatus>('mcp_set_enabled', { enabled, port: null })
      return buildMcpHttpStatus(s, mcpApprovalMode)
    },
    mcpSetHttpPort: async (port: number) => {
      await invoke<RustMcpStatus>('mcp_set_enabled', { enabled: false, port: null })
      const s = await invoke<RustMcpStatus>('mcp_set_enabled', { enabled: true, port })
      return buildMcpHttpStatus(s, mcpApprovalMode)
    },
    mcpSetApprovalMode: async (mode: 'auto' | 'ask-destructive' | 'deny-destructive') => {
      mcpApprovalMode = mode
      const s = await invoke<RustMcpStatus>('mcp_get_status')
      return buildMcpHttpStatus(s, mcpApprovalMode)
    },
    mcpRotateHttpToken: async () => {
      const current = await invoke<RustMcpStatus>('mcp_get_status')
      if (!current.running) return buildMcpHttpStatus(current, mcpApprovalMode)
      await invoke<RustMcpStatus>('mcp_set_enabled', { enabled: false, port: null })
      const restarted = await invoke<RustMcpStatus>('mcp_set_enabled', {
        enabled: true,
        port: current.port || 18921,
      })
      return buildMcpHttpStatus(restarted, mcpApprovalMode)
    },
    mcpListTools: () => invoke<unknown[]>('mcp_list_tools').catch(() => []),
    mcpListJobs: () => Promise.resolve([]),
    mcpListDirectoryApprovals: () => Promise.resolve([]),
    mcpCallTool: (name: string, args?: Record<string, unknown>) =>
      invoke('mcp_call_tool', { name, args: args || {} }),

    // --- Rust Multi-Protocol AI Streaming (`lc-ai`) + DPAPI SQLite Persistence ---
    async getAiSettings() {
      const stored = await invoke<Record<string, unknown> | null>('ai_get_settings').catch(() => null)
      cachedAiSettings = { ...createDefaultAiSettings(), ...(stored || {}) }
      return structuredClone(cachedAiSettings)
    },
    async setAiSettings(settings: Record<string, unknown>) {
      cachedAiSettings = { ...createDefaultAiSettings(), ...settings }
      await invoke('ai_set_settings', { settings: cachedAiSettings })
    },
    async switchAiModel(providerId: string, model: string) {
      cachedAiSettings = { ...cachedAiSettings, activeProviderId: providerId, activeModel: model }
      await invoke('ai_set_settings', { settings: cachedAiSettings }).catch(() => {})
      return structuredClone(cachedAiSettings)
    },
    listAiModels: (provider: { baseUrl: string; apiKey: string; protocol?: string }) =>
      invoke('ai_list_models', {
        baseUrl: provider.baseUrl,
        apiKey: provider.apiKey,
        protocol: provider.protocol || 'openai',
      }),
    testAiProvider: (provider: { baseUrl: string; apiKey: string; protocol?: string; model?: string }) =>
      invoke('ai_test_provider', {
        baseUrl: provider.baseUrl,
        apiKey: provider.apiKey,
        protocol: provider.protocol || 'openai',
        model: provider.model || null,
      }),
    async getAiSessionStore(sessionId: string) {
      const stored = await invoke<{ version: 1; activeThreadId: string; threads: Array<Record<string, unknown>>; defaultContextFiles: unknown[] } | null>(
        'ai_get_session_store',
        { scopeId: sessionId },
      ).catch(() => null)
      if (stored && Array.isArray(stored.threads)) {
        aiSessionStores.set(sessionId, stored)
        return structuredClone(stored)
      }
      return structuredClone(getOrCreateAiStore(sessionId))
    },
    async setAiSessionStore(
      sessionId: string,
      store: { version: 1; activeThreadId: string; threads: Array<Record<string, unknown>>; defaultContextFiles: unknown[] },
    ) {
      const copy = structuredClone(store)
      aiSessionStores.set(sessionId, copy)
      await invoke('ai_set_session_store', { scopeId: sessionId, store: copy }).catch(() => {})
    },
    async getAiConversationSummaries(sessionId: string) {
      const store = await (impl.getAiSessionStore as (id: string) => Promise<{ activeThreadId: string; threads: Array<Record<string, unknown>> }>)(sessionId)
      return store.threads.map((th) => ({
        id: th.id,
        title: th.title || '',
        customTitle: th.customTitle,
        pinned: Boolean(th.pinned),
        archived: Boolean(th.archived),
        createdAt: th.createdAt || Date.now(),
        updatedAt: th.updatedAt || Date.now(),
        messageCount: Array.isArray(th.messages) ? th.messages.length : 0,
        active: th.id === store.activeThreadId,
      }))
    },
    async aiCreateConversation(sessionId: string, payload?: { threadId?: string; title?: string; messages?: unknown[] }) {
      const store = getOrCreateAiStore(sessionId)
      const now = Date.now()
      const id = payload?.threadId || crypto.randomUUID()
      const thread = {
        id,
        title: payload?.title || '',
        createdAt: now,
        updatedAt: now,
        messages: payload?.messages || [],
        contextFiles: [],
      }
      store.threads = [thread, ...store.threads.filter((th) => th.id !== id)]
      store.activeThreadId = id
      await invoke('ai_set_session_store', { scopeId: sessionId, store }).catch(() => {})
      return structuredClone(store)
    },
    async aiSaveConversation(sessionId: string, threadId: string, payload?: Record<string, unknown>) {
      const store = getOrCreateAiStore(sessionId)
      const now = Date.now()
      const existing = store.threads.find((th) => th.id === threadId)
      if (existing) {
        Object.assign(existing, payload, { updatedAt: now })
      } else {
        store.threads.unshift({ id: threadId, title: '', createdAt: now, updatedAt: now, messages: [], contextFiles: [], ...payload })
      }
      store.activeThreadId = typeof payload?.selectThreadId === 'string' ? payload.selectThreadId : threadId
      await invoke('ai_set_session_store', { scopeId: sessionId, store }).catch(() => {})
      const selected = store.threads.find((th) => th.id === store.activeThreadId)
      return {
        activeThreadId: store.activeThreadId,
        defaultContextFiles: store.defaultContextFiles,
        threads: store.threads.map((th) => ({
          id: th.id,
          title: th.title || '',
          customTitle: th.customTitle,
          pinned: Boolean(th.pinned),
          archived: Boolean(th.archived),
          createdAt: th.createdAt || now,
          updatedAt: th.updatedAt || now,
          messageCount: Array.isArray(th.messages) ? th.messages.length : 0,
          active: th.id === store.activeThreadId,
        })),
        thread: selected ? structuredClone(selected) : undefined,
      }
    },
    async aiUpdateConversation(sessionId: string, threadId: string, patch?: Record<string, unknown>) {
      const store = getOrCreateAiStore(sessionId)
      const target = store.threads.find((th) => th.id === threadId)
      if (target && patch) Object.assign(target, patch, { updatedAt: Date.now() })
      await invoke('ai_set_session_store', { scopeId: sessionId, store }).catch(() => {})
      return structuredClone(store)
    },
    aiChangeConversationHistory: (_target: unknown, threadId: string) =>
      Promise.resolve({ activeThreadId: threadId, defaultContextFiles: [], threads: [] }),
    aiListWorkspaceConversations: () => Promise.resolve([]),
    aiListSchedules: () => Promise.resolve({ plans: [], runs: [] }),
    aiGetNotificationSettings: () =>
      Promise.resolve({ enabled: false, url: '', mode: 'issues', hasToken: false }),
    aiSaveNotificationSettings: (input: Record<string, unknown>) =>
      Promise.resolve({ enabled: false, url: '', mode: 'issues', hasToken: false, ...input }),
    async aiChatStream(requestId: string, messages: Array<{ role: string; content: string }>, opts?: Record<string, unknown>) {
      const settings = await (impl.getAiSettings as () => Promise<{
        providers: Array<{ id: string; baseUrl: string; apiKey: string; protocol?: string; models: Array<{ id: string; maxOutputTokens?: number; reasoningEffort?: string }> }>
        activeProviderId: string | null
        activeModel: string
        systemPrompt: string
      }>)()
      const provider = settings.providers.find((p) => p.id === settings.activeProviderId) || settings.providers[0]
      if (!provider) {
        return {
          content: '',
          error: true,
          failure: { kind: 'request', detail: 'No AI provider configured' },
        }
      }
      const modelId = settings.activeModel || provider.models[0]?.id || ''
      const modelCfg = provider.models.find((m) => m.id === modelId)

      const channel = new Channel<RustAiStreamEvent>()
      const emitPayload = (payload: Record<string, unknown>) => {
        aiStreamListeners.get(requestId)?.forEach((cb) => cb(payload))
      }

      emitPayload({ type: 'model-status', value: 'requesting' })
      channel.onmessage = (ev) => {
        if (!ev) return
        if (ev.kind === 'delta' && ev.text) {
          emitPayload({ type: 'content', value: ev.text })
        } else if (ev.kind === 'reasoning' && ev.text) {
          emitPayload({ type: 'reasoning', value: ev.text })
        } else if (ev.kind === 'usage' && ev.usage) {
          emitPayload({
            type: 'usage',
            value: {
              promptTokens: ev.usage.inputTokens,
              completionTokens: ev.usage.outputTokens,
              totalTokens: ev.usage.totalTokens,
            },
          })
        } else if (ev.kind === 'done') {
          emitPayload({ type: 'done' })
        }
      }

      const cleanMessages = messages
        .filter((m) => m.role === 'user' || m.role === 'assistant' || m.role === 'system')
        .map((m) => ({ role: m.role, content: m.content || '' }))

      try {
        const summary = await invoke<{
          content: string
          reasoning?: string
          usage?: { inputTokens?: number; outputTokens?: number; totalTokens?: number }
        }>('ai_stream_chat', {
          request: {
            requestId,
            protocol: provider.protocol || 'openai',
            baseUrl: provider.baseUrl,
            apiKey: provider.apiKey,
            model: modelId,
            messages: cleanMessages,
            systemPrompt: settings.systemPrompt || (typeof opts?.systemPrompt === 'string' ? opts.systemPrompt : null),
            maxOutputTokens: modelCfg?.maxOutputTokens ?? null,
            reasoningEffort: modelCfg?.reasoningEffort ?? null,
          },
          onEvent: channel,
        })
        return {
          content: summary.content,
          reasoningContent: summary.reasoning,
          completedAt: Date.now(),
          usage: summary.usage
            ? {
                promptTokens: summary.usage.inputTokens,
                completionTokens: summary.usage.outputTokens,
                totalTokens: summary.usage.totalTokens,
              }
            : undefined,
        }
      } catch (err: unknown) {
        const wire = err as { code?: string; message?: string }
        if (wire?.code === 'TRANSFER_CANCELLED') {
          return { content: '', aborted: true, completedAt: Date.now() }
        }
        return {
          content: '',
          error: true,
          completedAt: Date.now(),
          failure: { kind: 'request', detail: wire?.message || String(err) },
        }
      }
    },
    aiAbortChatStream: (requestId: string) => invoke<boolean>('ai_abort_chat', { requestId }),
    onAiChatStream: (requestId: string, cb: (payload: Record<string, unknown>) => void) =>
      addMapListener(aiStreamListeners, requestId, cb),

    // --- Database workbench (`lc-db`: MySQL + PostgreSQL + SSH Tunnel) ---
    dbListConnections: () => invoke<unknown[]>('db_list_connections'),
    dbListGroups: async () => {
      const list = await invoke<Array<{ group?: string }>>('db_list_connections').catch(() => [])
      return Array.from(new Set(list.map((c) => c.group).filter((g): g is string => Boolean(g && g.trim()))))
    },
    dbGetConnectionPassword: (id: string) => invoke<string>('db_get_connection_password', { id }),
    async dbSaveConnection(conn: Record<string, unknown>) {
      const now = Date.now()
      const cleanId = typeof conn.id === 'string' && conn.id.trim() ? conn.id.trim() : crypto.randomUUID()
      const engine = (conn.engine as string) || 'mysql'
      const defaultPort = engine === 'postgres' ? 5432 : engine === 'oracle' ? 1521 : 3306
      const payload: Record<string, unknown> = {}
      for (const [k, v] of Object.entries(conn)) {
        if (v !== undefined && v !== null) payload[k] = v
      }
      payload.id = cleanId
      payload.engine = engine
      payload.name = String(conn.name ?? '').trim()
      payload.host = String(conn.host ?? '').trim()
      payload.port = Number(conn.port) || defaultPort
      payload.username = String(conn.username ?? '').trim()
      payload.password = typeof conn.password === 'string' ? conn.password : ''
      payload.createdAt = typeof conn.createdAt === 'number' ? conn.createdAt : now
      payload.updatedAt = now
      return invoke('db_save_connection', { connection: payload })
    },
    dbDeleteConnection: (id: string) => invoke<boolean>('db_delete_connection', { id }),
    dbListSshConnections: () => invoke<unknown[]>('list_connections').catch(() => []),
    dbTestConnection: (params: Record<string, unknown>) =>
      invoke('db_test_connection', {
        config: {
          id: typeof params.connectionId === 'string' ? params.connectionId : '',
          name: '',
          engine: (params.engine as string) || 'mysql',
          host: String(params.host ?? '').trim(),
          port: params.port ? Number(params.port) : null,
          username: String(params.username ?? '').trim(),
          password: typeof params.password === 'string' ? params.password : '',
          database: typeof params.database === 'string' ? params.database : null,
          ssl: Boolean(params.ssl || (params.sslOptions as { enabled?: boolean } | undefined)?.enabled),
          sshConnectionId: typeof params.sshConnectionId === 'string' ? params.sshConnectionId : null,
        },
      }),
    dbConnect: (connectionId: string) => invoke('db_connect', { connectionId }),
    dbDisconnect: (sessionId: string) => invoke<void>('db_disconnect', { sessionId }),
    dbDisconnectByConnectionId: (connectionId: string) =>
      invoke<void>('db_disconnect_by_connection_id', { connectionId }),
    dbGetSession: (sessionId: string) => invoke('db_get_session', { sessionId }),
    dbListDatabases: (sessionId: string) => invoke<string[]>('db_list_databases', { sessionId }),
    dbListTableInfos: (sessionId: string, database?: string) =>
      invoke('db_list_table_infos', { sessionId, database: database ?? null }),
    dbListTables: async (sessionId: string, database?: string) => {
      const infos = await invoke<Array<{ name: string }>>('db_list_table_infos', {
        sessionId,
        database: database ?? null,
      })
      return infos.map((t) => t.name)
    },
    dbGetTableColumns: (sessionId: string, database: string, table: string) =>
      invoke('db_get_table_columns', { sessionId, database, table }),
    dbGetTableIndexes: (sessionId: string, database: string, table: string) =>
      invoke('db_get_table_indexes', { sessionId, database, table }),
    dbGetCreateTable: (sessionId: string, database: string, table: string) =>
      invoke<string>('db_get_create_table', { sessionId, database, table }),
    dbBrowseTable: (
      sessionId: string,
      database: string,
      table: string,
      page?: number,
      pageSize?: number,
      options?: { orderBy?: string; orderDir?: string; where?: string; filters?: unknown[] },
    ) =>
      invoke('db_browse_table', {
        sessionId,
        database,
        table,
        page: page ?? 1,
        pageSize: pageSize ?? 100,
        options: options
          ? {
              orderBy: options.orderBy ?? null,
              orderDir: options.orderDir ?? null,
              whereClause: options.where ?? null,
              filters: options.filters ?? [],
            }
          : null,
      }),
    dbUseDatabase: () => Promise.resolve(),
    dbQuery: (
      sessionId: string,
      sql: string,
      options?: { maxRows?: number; timeoutMs?: number; queryId?: string; database?: string },
    ) =>
      invoke('db_query', {
        sessionId,
        sql,
        options: options
          ? {
              maxRows: options.maxRows ?? null,
              timeoutMs: options.timeoutMs ?? null,
              queryId: options.queryId ?? null,
              database: options.database ?? null,
            }
          : null,
      }),
    dbExplain: (sessionId: string, sql: string, database?: string) =>
      invoke('db_query', {
        sessionId,
        sql: `EXPLAIN ${sql}`,
        options: { maxRows: 500, timeoutMs: 15000, queryId: null, database: database ?? null },
      }),
    dbCancelQuery: (_sessionId: string, queryId: string) =>
      invoke('db_cancel_query', { queryId }),
    dbCreateDatabase: (sessionId: string, name: string) =>
      invoke<void>('db_create_database', { sessionId, name }),
    dbDropObject: (sessionId: string, target: Record<string, unknown>) =>
      invoke('db_drop_object', { sessionId, target }),
    dbListQueryHistory: () => invoke<unknown[]>('db_list_query_history').catch(() => []),
    dbPushQueryHistory: (entry: Record<string, unknown>) => {
      const id = typeof entry.id === 'string' && entry.id ? entry.id : crypto.randomUUID()
      return invoke<void>('db_push_query_history', { id, entry: { id, at: Date.now(), ...entry } })
    },
    dbTakePendingSessionLost: () => Promise.resolve(null),

    // --- Recent connections & utility helpers ---
    async getRecentConnections() {
      const list = await invoke<Array<Record<string, unknown>>>('list_connections').catch(() => [])
      return recentConnectionIds
        .map((id) => list.find((c) => c.id === id))
        .filter((c): c is Record<string, unknown> => Boolean(c))
    },
    recordRecentConnection(connectionId: string) {
      recentConnectionIds = [connectionId, ...recentConnectionIds.filter((id) => id !== connectionId)].slice(0, 12)
      return Promise.resolve()
    },
    getTempDir: () => Promise.resolve(''),
    updateTitleBar: () => {},
    clipboardReadText: () => navigator.clipboard?.readText?.().catch(() => '') ?? Promise.resolve(''),
    clipboardWriteText: (text: string) =>
      navigator.clipboard?.writeText?.(text).catch(() => {}) ?? Promise.resolve(),
  }

  // Safe fallback proxy: never synthesizes functions for feature-detected optional methods,
  // and never guesses `[]` for singular objects ending in `s` (e.g. `getAiSettings`, `getX11ServerStatus`).
  const bridge = new Proxy(impl, {
    get(target, prop: string) {
      if (prop in target) return target[prop]
      if (FEATURE_DETECTED_UNIMPLEMENTED.has(prop)) return undefined
      if (prop.startsWith('on')) return () => () => {}
      if (/^(list|get.*List|.*List[A-Z])/.test(prop)) return () => Promise.resolve([])
      if (prop.startsWith('get') && prop.includes('Enabled')) return () => Promise.resolve(false)
      if (prop.startsWith('get')) return () => Promise.resolve(null)
      return () => Promise.resolve(undefined)
    },
  })

  ;(window as unknown as { LiteConnect: unknown }).LiteConnect = bridge
  console.info('[LiteConnect] Installed Rust + Tauri v2 runtime bridge on window.LiteConnect')
  return true
}
