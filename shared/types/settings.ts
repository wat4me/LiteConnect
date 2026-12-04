import type { Connection, Group } from './connection'
import type { ConnectionSortMode } from '../connectionSort'
import type { DbOpenMode } from '../dbOpenMode'
import type { AppLocale, LocalePreference } from '../appLocale'
import type { SshWorkspaceLayout } from '../workspaceLayout'
import type { UiDensity } from '../uiDensity'
import type { TerminalHighlightRule } from '../terminalHighlight'

export type AppBackgroundFit = 'cover' | 'contain' | 'fill'
export const TERMINAL_LABEL_MAX_LENGTH = 48

export type AppBackgroundState = {
  fileName: string
  fit: AppBackgroundFit
  overlay: number
  imageUrl: string
}

export interface WorkspaceTabsState {
  version: 1
  homeActive: boolean
  activeConnectionId: string | null
  groups: Array<{
    connectionId: string
    sessionCount: number
    activeIndex: number
    /** Stable terminal identities let restored tabs reconnect in place. */
    sessionIds?: string[]
    sessionLabels?: Record<string, string>
  }>
}

export type AppSettingsAll = {
  sshWorkspaceLayout: SshWorkspaceLayout
  theme: string
  /** Size of interface icons, buttons and toolbars. */
  uiDensity?: UiDensity
  /** Size of interface labels and menu text. */
  uiFontSize?: UiDensity
  titlebarResourcesVisible?: boolean
  titlebarShortcutsVisible?: boolean
  customColors: { fontColor: string; bgColor: string } | null
  downloadPath: string
  configuredDownloadPath: string
  defaultDownloadPath: string
  terminalFontSize: number
  terminalFontFamily: string
  terminalPalette: string
  terminalScrollback: number
  terminalPasteConfirmEnabled: boolean
  terminalPasteConfirmMaxChars: number
  terminalCommandSuggestEnabled: boolean
  terminalLocalEchoEnabled: boolean
  terminalHighlightEnabled: boolean
  terminalHighlightRules: TerminalHighlightRule[]
  /** Case-insensitive shell globs; matching commands never enter local history. */
  terminalCommandHistoryExcludePatterns: string[]
  downloadConflictStrategy: 'overwrite' | 'skip' | 'rename'
  dirTransferConcurrency: number
  dirTransferFailPolicy: 'continue' | 'stop'
  sftpFontSize: number
  dbFontFamily: string
  dbFontSize: number
  dbPageSize: number
  dbConfirmDangerousSql: boolean
  dbDefaultMaxRows: number
  dbDefaultQueryTimeoutSec: number
  dbDefaultRunScope: string
  /** Detached SSH window → DB; main-window module entry always stays in place. */
  dbOpenMode: DbOpenMode
  latencyEnabled: boolean
  latencyIntervalMs: number
  connectionUsageStatsEnabled: boolean
  connectionSortMode: ConnectionSortMode
  fancyCursorEnabled: boolean
  fancyCursorStyle: string
  appBackground: AppBackgroundState
  monitorEnabled: boolean
  monitorIntervalMs: number
  autoReconnectEnabled: boolean
  workspaceRestoreEnabled: boolean
  closeToTrayEnabled: boolean
  globalHotkeyEnabled: boolean
  /** Electron accelerator, e.g. `Alt+Shift+L`; falls back to the default when invalid. */
  globalHotkey: string
  sessionLogEnabled: boolean
  autoReconnectMaxRetries: number
  x11AutoStartEnabled: boolean
  x11ServerPath: string
  recentDownloadPaths: string[]
  locale: AppLocale
  /** Selected language preference (`system` tracks the OS language dynamically). */
  localePreference?: LocalePreference
  /** False until a locale has been written. Not a stored field. */
  localeConfigured: boolean
}

export type AppRuntimeSettings = Pick<AppSettingsAll,
  'monitorEnabled' | 'autoReconnectEnabled' | 'autoReconnectMaxRetries'>

export type AppSettingsChange = { settings: AppSettingsAll; changed: Array<keyof AppSettingsAllPatch> }

export type AppSettingsAllPatch = Partial<
  Omit<AppSettingsAll, 'appBackground' | 'configuredDownloadPath' | 'defaultDownloadPath' | 'recentDownloadPaths' | 'localeConfigured'>
> & {
  appBackground?: {
    token?: string
    clear?: boolean
    fileName?: string
    fit?: AppBackgroundFit
    overlay?: number
  }
  downloadPath?: string
}

export interface AppBootstrapData {
  encryptionAvailable: boolean
  settings: AppSettingsAll
  connections: Connection[]
  groups: Group[]
  recentConnections: Connection[]
  latencyEnabled: boolean
  latencyIntervalMs: number
  monitorEnabled: boolean
  monitorIntervalMs: number
  fancyCursorEnabled: boolean
  fancyCursorStyle: string
  appBackground: AppBackgroundState
  uiDensity?: UiDensity
  uiFontSize?: UiDensity
}
