import { app, BrowserWindow, Menu, session, shell } from 'electron'
import { join } from 'path'
import { pathToFileURL } from 'url'
import { registerWindow } from './windowRegistry'
import { resolveAppIcon, windowAppId } from './appIcon'
import { isAppTheme, type PresetAppTheme } from '../../shared/appTheme'

const titleBarThemes: Record<PresetAppTheme, { color: string; symbolColor: string }> = {
  dark: { color: '#1b1917', symbolColor: '#d8cfc5' },
  light: { color: '#edf2f3', symbolColor: '#4e6268' },
  eyecare: { color: '#ebe6d7', symbolColor: '#605849' },
  nord: { color: '#272d38', symbolColor: '#d8dee9' },
  'catppuccin-mocha': { color: '#181825', symbolColor: '#bac2de' },
  'solarized-light': { color: '#eee8d5', symbolColor: '#4c646c' },
  'mist-blue': { color: '#e8effa', symbolColor: '#445774' },
  pine: { color: '#111815', symbolColor: '#a8beb0' },
  'dusk-plum': { color: '#1b1621', symbolColor: '#c4aec5' },
}

export { titleBarThemes }

export type CreateWindowOptions = {
  theme?: string
  customColors?: { fontColor: string; bgColor: string } | null
  /** Mark as primary app shell window */
  primary?: boolean
  /** Open a focused SSH connection workspace */
  connectionId?: string
  /** Boot the renderer straight into the database module (dedicated DB window) */
  dbMode?: boolean
  title?: string
  width?: number
  height?: number
  parent?: BrowserWindow | null
}

function isSafeExternalUrl(url: string): boolean {
  try {
    const parsed = new URL(url)
    return parsed.protocol === 'http:' || parsed.protocol === 'https:'
  } catch {
    return false
  }
}

function isAppNavigation(url: string): boolean {
  if (process.env.VITE_DEV_SERVER_URL) {
    try {
      return new URL(url).origin === new URL(process.env.VITE_DEV_SERVER_URL).origin
    } catch {
      return false
    }
  }
  return url.startsWith('file://')
}

function resolveTitleBarColors(
  theme: string,
  customColors: { fontColor: string; bgColor: string } | null,
): { color: string; symbolColor: string } {
  if (isAppTheme(theme) && theme !== 'custom') return titleBarThemes[theme]
  if (theme === 'custom' && customColors) {
    return { color: customColors.bgColor, symbolColor: customColors.fontColor }
  }
  return titleBarThemes.dark
}

/** Content-Security-Policy for the app window. Dev allows Vite HMR; prod is stricter. */
export function buildContentSecurityPolicy(): string {
  const isDev = !!process.env.VITE_DEV_SERVER_URL
  if (isDev) {
    let devOrigin = 'http://localhost:*'
    try {
      devOrigin = new URL(process.env.VITE_DEV_SERVER_URL!).origin
    } catch {
      // keep fallback
    }
    return [
      "default-src 'self'",
      `script-src 'self' 'unsafe-inline' 'unsafe-eval' ${devOrigin}`,
      `style-src 'self' 'unsafe-inline' ${devOrigin}`,
      `img-src 'self' data: blob: liteconnect-bg: ${devOrigin}`,
      `font-src 'self' data: ${devOrigin}`,
      `connect-src 'self' ws: wss: ${devOrigin}`,
      "object-src 'none'",
      "base-uri 'self'",
      "form-action 'self'",
      "frame-ancestors 'none'",
    ].join('; ')
  }
  return [
    "default-src 'self'",
    "script-src 'self'",
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob: liteconnect-bg:",
    "font-src 'self' data:",
    "connect-src 'self'",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join('; ')
}

let cspFilterInstalled = false

function installContentSecurityPolicy(): void {
  if (cspFilterInstalled) return
  cspFilterInstalled = true
  const csp = buildContentSecurityPolicy()
  session.defaultSession.webRequest.onHeadersReceived((details, callback) => {
    const headers = { ...(details.responseHeaders || {}) }
    // Override any existing CSP from the server/page
    delete headers['content-security-policy']
    delete headers['Content-Security-Policy']
    headers['Content-Security-Policy'] = [csp]
    callback({ responseHeaders: headers })
  })
}

function buildLoadTarget(connectionId?: string, dbMode?: boolean): { type: 'url'; url: string } | { type: 'file'; file: string; search: string } {
  const params = new URLSearchParams()
  if (connectionId) {
    params.set('detached', '1')
    params.set('connectionId', connectionId)
  }
  if (dbMode) {
    params.set('mode', 'db')
  }
  const qs = params.toString()
  if (process.env.VITE_DEV_SERVER_URL) {
    const u = new URL(process.env.VITE_DEV_SERVER_URL)
    if (qs) {
      for (const [k, v] of params) u.searchParams.set(k, v)
    }
    return { type: 'url', url: u.toString() }
  }
  const file = join(__dirname, '../dist/index.html')
  if (qs) {
    // loadFile supports query via loadURL(file://...)
    return { type: 'url', url: `${pathToFileURL(file).href}?${qs}` }
  }
  return { type: 'file', file, search: '' }
}

/** Keep layout CSS pixels at 1x. Terminal font zoom is in-renderer, not Chromium zoom. */
function lockRendererPageZoom(win: BrowserWindow): void {
  const contents = win.webContents
  const reset = () => {
    if (win.isDestroyed() || contents.isDestroyed()) return
    try {
      if (contents.getZoomFactor() !== 1) contents.setZoomFactor(1)
      if (contents.getZoomLevel() !== 0) contents.setZoomLevel(0)
    } catch {
      // ignore
    }
  }
  void contents.setVisualZoomLevelLimits(1, 1).catch(() => {})
  contents.on('did-finish-load', () => {
    void contents.setVisualZoomLevelLimits(1, 1).catch(() => {})
    reset()
  })
  contents.on('zoom-changed', reset)
}

export function createWindow(
  themeOrOptions: string | CreateWindowOptions = 'dark',
  customColorsLegacy: { fontColor: string; bgColor: string } | null = null,
): BrowserWindow {
  const opts: CreateWindowOptions =
    typeof themeOrOptions === 'string'
      ? { theme: themeOrOptions, customColors: customColorsLegacy, primary: true }
      : themeOrOptions

  const theme = opts.theme || 'dark'
  const customColors = opts.customColors ?? null

  Menu.setApplicationMenu(null)
  installContentSecurityPolicy()

  const titleBarColors = resolveTitleBarColors(theme, customColors)
  const isDetached = !!opts.connectionId
  const icon = resolveAppIcon(app.getAppPath(), process.resourcesPath, app.isPackaged)

  const mainWindow = new BrowserWindow({
    width: opts.width ?? (isDetached ? 1100 : 1200),
    height: opts.height ?? (isDetached ? 720 : 800),
    minWidth: isDetached ? 640 : 800,
    minHeight: isDetached ? 480 : 600,
    show: false,
    title: opts.title || 'LiteConnect',
    backgroundColor: titleBarColors.color,
    titleBarStyle: 'hidden',
    titleBarOverlay: {
      color: titleBarColors.color,
      symbolColor: titleBarColors.symbolColor,
      height: 36,
    },
    icon,
    webPreferences: {
      preload: join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
      spellcheck: false,
      v8CacheOptions: 'code',
    },
  })

  if (process.platform === 'win32' && !app.isPackaged && icon) {
    mainWindow.setAppDetails({ appId: windowAppId(false), appIconPath: icon, appIconIndex: 0,
      relaunchCommand: `"${process.execPath}" "${app.getAppPath()}"`, relaunchDisplayName: 'LiteConnect Dev' })
  }

  registerWindow(mainWindow, {
    primary: opts.primary !== false && !isDetached && !opts.dbMode,
    db: !!opts.dbMode,
  })

  lockRendererPageZoom(mainWindow)

  mainWindow.once('ready-to-show', () => {
    if (!mainWindow.isDestroyed()) mainWindow.show()
  })

  const target = buildLoadTarget(opts.connectionId, opts.dbMode)
  if (target.type === 'url') {
    void mainWindow.loadURL(target.url)
  } else {
    void mainWindow.loadFile(target.file)
  }

  if (process.env.VITE_DEV_SERVER_URL) {
    mainWindow.webContents.on('before-input-event', (event, input) => {
      if (input.type !== 'keyDown') return
      const shortcut = input.key === 'F12'
        || (input.control && input.shift && input.key.toLowerCase() === 'i')
      if (!shortcut) return
      event.preventDefault()
      mainWindow.webContents.toggleDevTools()
    })
    if (process.env.LITECONNECT_OPEN_DEVTOOLS === '1') {
      mainWindow.webContents.openDevTools({ mode: 'detach' })
    }
  }

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    if (isSafeExternalUrl(url)) {
      void shell.openExternal(url)
    }
    return { action: 'deny' }
  })

  mainWindow.webContents.on('will-navigate', (event, url) => {
    if (isAppNavigation(url)) return
    event.preventDefault()
    if (isSafeExternalUrl(url)) {
      void shell.openExternal(url)
    }
  })

  return mainWindow
}
