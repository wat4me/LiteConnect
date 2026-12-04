import { contextBridge, ipcRenderer, webUtils } from 'electron'
import type { AiApprovalRemember, AiChatStreamOptions, AiProviderProtocol } from '../shared/types/ai'
import type { AiUserAnswer } from '../shared/aiQuestions'
import type { AppRuntimeSettings, AppSettingsChange } from '../shared/types/settings'
import type { DbDropTarget } from '../shared/types/database'
import { createSftpApi } from './preload/sftpApi'

contextBridge.exposeInMainWorld('LiteConnect', {
  getAppBootstrap: () => ipcRenderer.invoke('app:getBootstrap'),
  getConnections: () => ipcRenderer.invoke('store:getConnections'),
  saveConnection: (conn: any) => ipcRenderer.invoke('store:saveConnection', conn),
  deleteConnection: (id: string) => ipcRenderer.invoke('store:deleteConnection', id),
  updateConnectionGroup: (id: string, groupId: string | undefined) => ipcRenderer.invoke('store:updateConnectionGroup', id, groupId),
  setConnectionPinned: (id: string, pinned: boolean) =>
    ipcRenderer.invoke('store:setConnectionPinned', id, pinned),
  reorderConnections: (orderedIds: string[]) => ipcRenderer.invoke('store:reorderConnections', orderedIds),
  openConnectionWindow: (connectionId: string) =>
    ipcRenderer.invoke('window:openConnection', connectionId),
  openDatabaseWindow: () => ipcRenderer.invoke('window:openDatabase'),
  focusMainWindow: () => ipcRenderer.invoke('window:focusMain'),
  isEncryptionAvailable: () => ipcRenderer.invoke('store:isEncryptionAvailable'),
  getConnectionPassword: (id: string) => ipcRenderer.invoke('store:getConnectionPassword', id),
  getConnectionSecrets: (id: string) => ipcRenderer.invoke('store:getConnectionSecrets', id),
  getSavedCredentials: () => ipcRenderer.invoke('store:getSavedCredentials'),
  getSavedCredentialPassword: (id: string) => ipcRenderer.invoke('store:getSavedCredentialPassword', id),
  saveSavedCredential: (credential: any) => ipcRenderer.invoke('store:saveSavedCredential', credential),
  deleteSavedCredential: (id: string) => ipcRenderer.invoke('store:deleteSavedCredential', id),
  getRendererState: (key: string) => ipcRenderer.invoke('store:getRendererState', key),
  setRendererState: (key: string, value: string | null) =>
    ipcRenderer.invoke('store:setRendererState', key, value),
  onSftpPathBookmarksChanged: (callback: (connectionId: string) => void) => {
    const listener = (_event: unknown, connectionId: string) => callback(connectionId)
    ipcRenderer.on('store:sftpPathBookmarksChanged', listener)
    return () => ipcRenderer.removeListener('store:sftpPathBookmarksChanged', listener)
  },
  migrateRendererState: (entries: Record<string, string>) =>
    ipcRenderer.invoke('store:migrateRendererState', entries),

  getGroups: () => ipcRenderer.invoke('store:getGroups'),
  saveGroup: (group: any) => ipcRenderer.invoke('store:saveGroup', group),
  deleteGroup: (id: string) => ipcRenderer.invoke('store:deleteGroup', id),
  reorderGroups: (ids: string[]) => ipcRenderer.invoke('store:reorderGroups', ids),
  setDefaultGroup: (id: string | null) => ipcRenderer.invoke('store:setDefaultGroup', id),

  getDownloadPath: () => ipcRenderer.invoke('settings:getDownloadPath'),
  getDefaultDownloadPath: () => ipcRenderer.invoke('settings:getDefaultDownloadPath'),
  getConfiguredDownloadPath: () => ipcRenderer.invoke('settings:getConfiguredDownloadPath'),
  setDownloadPath: (dirPath: string) => ipcRenderer.invoke('settings:setDownloadPath', dirPath),
  getAutoReconnectEnabled: () => ipcRenderer.invoke('settings:getAutoReconnectEnabled'),
  setAutoReconnectEnabled: (enabled: boolean) => ipcRenderer.invoke('settings:setAutoReconnectEnabled', enabled),
  getAutoReconnectMaxRetries: () => ipcRenderer.invoke('settings:getAutoReconnectMaxRetries'),
  setAutoReconnectMaxRetries: (n: number) => ipcRenderer.invoke('settings:setAutoReconnectMaxRetries', n),
  getX11AutoStartEnabled: () => ipcRenderer.invoke('settings:getX11AutoStartEnabled'),
  setX11AutoStartEnabled: (enabled: boolean) => ipcRenderer.invoke('settings:setX11AutoStartEnabled', enabled),
  getX11ServerPath: () => ipcRenderer.invoke('settings:getX11ServerPath'),
  setX11ServerPath: (path: string) => ipcRenderer.invoke('settings:setX11ServerPath', path),
  getX11ServerStatus: (draftExecutablePath?: string) =>
    ipcRenderer.invoke('settings:getX11ServerStatus', draftExecutablePath),
  testX11Server: (opts?: { executablePath?: string; host?: string; display?: number; automatic?: boolean }) =>
    ipcRenderer.invoke('settings:testX11Server', opts),
  openX11SetupGuide: () => ipcRenderer.invoke('settings:openX11SetupGuide'),
  killResidualX11Process: (opts?: { pid?: number; port?: number }) =>
    ipcRenderer.invoke('settings:killResidualX11Process', opts),
  getBundledX11InstallerStatus: () => ipcRenderer.invoke('settings:getBundledX11InstallerStatus'),
  installBundledX11Server: () => ipcRenderer.invoke('settings:installBundledX11Server'),
  selectX11ServerExecutable: () => ipcRenderer.invoke('settings:selectX11ServerExecutable'),

  getRecentConnections: () => ipcRenderer.invoke('settings:getRecentConnections'),
  recordRecentConnection: (connectionId: string) => ipcRenderer.invoke('settings:recordRecentConnection', connectionId),
  selectDirectory: () => ipcRenderer.invoke('settings:selectDirectory'),
  isLocalDirectory: (dirPath: string) => ipcRenderer.invoke('fs:isLocalDirectory', dirPath),

  getTerminalFontSize: () => ipcRenderer.invoke('settings:getTerminalFontSize'),
  setTerminalFontSize: (size: number) => ipcRenderer.invoke('settings:setTerminalFontSize', size),
  getTerminalFontFamily: () => ipcRenderer.invoke('settings:getTerminalFontFamily'),
  setTerminalFontFamily: (family: string) => ipcRenderer.invoke('settings:setTerminalFontFamily', family),
  getDbFontFamily: () => ipcRenderer.invoke('settings:getDbFontFamily'),
  setDbFontFamily: (family: string) => ipcRenderer.invoke('settings:setDbFontFamily', family),
  getDbFontSize: () => ipcRenderer.invoke('settings:getDbFontSize'),
  setDbFontSize: (size: number) => ipcRenderer.invoke('settings:setDbFontSize', size),
  getDbPageSize: () => ipcRenderer.invoke('settings:getDbPageSize'),
  setDbPageSize: (size: number) => ipcRenderer.invoke('settings:setDbPageSize', size),
  getDbConfirmDangerousSql: () => ipcRenderer.invoke('settings:getDbConfirmDangerousSql'),
  setDbConfirmDangerousSql: (enabled: boolean) =>
    ipcRenderer.invoke('settings:setDbConfirmDangerousSql', enabled),
  getDbDefaultMaxRows: () => ipcRenderer.invoke('settings:getDbDefaultMaxRows'),
  setDbDefaultMaxRows: (n: number) => ipcRenderer.invoke('settings:setDbDefaultMaxRows', n),
  getDbDefaultQueryTimeoutSec: () => ipcRenderer.invoke('settings:getDbDefaultQueryTimeoutSec'),
  setDbDefaultQueryTimeoutSec: (sec: number) =>
    ipcRenderer.invoke('settings:setDbDefaultQueryTimeoutSec', sec),
  getDbDefaultRunScope: () => ipcRenderer.invoke('settings:getDbDefaultRunScope'),
  setDbDefaultRunScope: (scope: string) => ipcRenderer.invoke('settings:setDbDefaultRunScope', scope),
  getTerminalPalette: () => ipcRenderer.invoke('settings:getTerminalPalette'),
  setTerminalPalette: (palette: string) => ipcRenderer.invoke('settings:setTerminalPalette', palette),
  getTerminalScrollback: () => ipcRenderer.invoke('settings:getTerminalScrollback'),
  setTerminalScrollback: (n: number) => ipcRenderer.invoke('settings:setTerminalScrollback', n),
  getTerminalPasteConfirmEnabled: () => ipcRenderer.invoke('settings:getTerminalPasteConfirmEnabled'),
  setTerminalPasteConfirmEnabled: (enabled: boolean) =>
    ipcRenderer.invoke('settings:setTerminalPasteConfirmEnabled', enabled),
  getTerminalPasteConfirmMaxChars: () => ipcRenderer.invoke('settings:getTerminalPasteConfirmMaxChars'),
  setTerminalPasteConfirmMaxChars: (n: number) =>
    ipcRenderer.invoke('settings:setTerminalPasteConfirmMaxChars', n),
  getTerminalCommandSuggestEnabled: () => ipcRenderer.invoke('settings:getTerminalCommandSuggestEnabled'),
  setTerminalCommandSuggestEnabled: (enabled: boolean) =>
    ipcRenderer.invoke('settings:setTerminalCommandSuggestEnabled', enabled),
  getDownloadConflictStrategy: () => ipcRenderer.invoke('settings:getDownloadConflictStrategy'),
  setDownloadConflictStrategy: (strategy: 'overwrite' | 'skip' | 'rename') =>
    ipcRenderer.invoke('settings:setDownloadConflictStrategy', strategy),
  getDirTransferConcurrency: () => ipcRenderer.invoke('settings:getDirTransferConcurrency'),
  setDirTransferConcurrency: (n: number) => ipcRenderer.invoke('settings:setDirTransferConcurrency', n),
  getDirTransferFailPolicy: () => ipcRenderer.invoke('settings:getDirTransferFailPolicy'),
  setDirTransferFailPolicy: (policy: 'continue' | 'stop') =>
    ipcRenderer.invoke('settings:setDirTransferFailPolicy', policy),
  getCommandSnippets: () => ipcRenderer.invoke('settings:getCommandSnippets'),
  setCommandSnippets: (snippets: any) => ipcRenderer.invoke('settings:setCommandSnippets', snippets),
  exportCommandSnippets: () => ipcRenderer.invoke('settings:exportCommandSnippets'),
  importCommandSnippets: (mode?: 'append' | 'replace') =>
    ipcRenderer.invoke('settings:importCommandSnippets', mode ?? 'append'),
  listShellCommandHistory: (connectionId: string) =>
    ipcRenderer.invoke('shellHistory:list', connectionId),
  pushShellCommandHistory: (connectionId: string, command: string) =>
    ipcRenderer.invoke('shellHistory:push', connectionId, command),
  removeShellCommandHistory: (connectionId: string, command: string) =>
    ipcRenderer.invoke('shellHistory:remove', connectionId, command),
  clearShellCommandHistory: (connectionId?: string) =>
    ipcRenderer.invoke('shellHistory:clear', connectionId),
  getRecentDownloadPaths: () => ipcRenderer.invoke('settings:getRecentDownloadPaths'),
  addRecentDownloadPath: (dirPath: string) => ipcRenderer.invoke('settings:addRecentDownloadPath', dirPath),
  getAiSettings: () => ipcRenderer.invoke('settings:getAiSettings'),
  setAiSettings: (settings: any) => ipcRenderer.invoke('settings:setAiSettings', settings),
  previewAiHistoryPrune: (limits: { maxThreads: number; maxMessages: number }) => ipcRenderer.invoke('ai:previewHistoryPrune', limits),
  switchAiModel: (providerId: string, model: string) => ipcRenderer.invoke('settings:switchAiModel', providerId, model),
  listAiModels: (provider: { baseUrl: string; apiKey: string; protocol?: AiProviderProtocol }) => ipcRenderer.invoke('ai:listModels', provider),
  testAiProvider: (provider: { baseUrl: string; apiKey: string; model: string; protocol?: AiProviderProtocol }) => ipcRenderer.invoke('ai:testProvider', provider),
  aiChat: (messages: any[]) => ipcRenderer.invoke('ai:chat', messages),
  aiChatStream: (requestId: string, messages: any[], opts: AiChatStreamOptions) =>
    ipcRenderer.invoke('ai:chatStream', requestId, messages, opts),
  aiAbortChatStream: (requestId: string) => ipcRenderer.invoke('ai:abortChatStream', requestId),
  aiResolveToolApproval: (requestId: string, callId: string, approved: boolean, remember?: AiApprovalRemember) =>
    ipcRenderer.invoke('ai:resolveToolApproval', requestId, callId, approved, remember),
  aiAnswerQuestion: (requestId: string, callId: string, answer: AiUserAnswer) =>
    ipcRenderer.invoke('ai:answerQuestion', requestId, callId, answer),
  getAiSessionHistory: (sessionId: string) => ipcRenderer.invoke('ai:getSessionHistory', sessionId),
  getAiSessionStore: (sessionId: string) => ipcRenderer.invoke('ai:getSessionStore', sessionId),
  getAiConversationSummaries: (sessionId: string) => ipcRenderer.invoke('ai:getConversationSummaries', sessionId),
  aiSuppressBackgroundReplies: (sessionId: string, threadId: string) => ipcRenderer.invoke('ai:suppressBackgroundReplies', sessionId, threadId),
  onAiBackgroundReply: (callback: (event: import('../shared/types/ai').AiBackgroundReplyEvent) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, event: import('../shared/types/ai').AiBackgroundReplyEvent) => callback(event)
    ipcRenderer.on('ai:backgroundReply', listener)
    return () => ipcRenderer.removeListener('ai:backgroundReply', listener)
  },
  aiImportKnowledgeFile: () => ipcRenderer.invoke('ai:importKnowledgeFile'),
  aiKnowledge: (sessionId: string, input: import('../shared/aiKnowledge').KnowledgeRequest) => ipcRenderer.invoke('ai:knowledge', sessionId, input),
  aiKnowledgeGroups: (input: import('../shared/aiKnowledgeGroups').KnowledgeGroupRequest) => ipcRenderer.invoke('ai:knowledgeGroups', input),
  aiGroupKnowledge: (groupId: string, input: import('../shared/aiKnowledge').KnowledgeRequest) => ipcRenderer.invoke('ai:groupKnowledge', groupId, input),
  aiExportGroupKnowledge: (groupId: string, documentId: string) => ipcRenderer.invoke('ai:exportGroupKnowledge', groupId, documentId),
  aiExportKnowledge: (sessionId: string, connectionId: string, documentId: string) => ipcRenderer.invoke('ai:exportKnowledge', sessionId, connectionId, documentId),
  aiUpdateConversation: (sessionId: string, threadId: string, patch: import('../shared/types/ai').AiConversationMetadataPatch) => ipcRenderer.invoke('ai:updateConversation', sessionId, threadId, patch),
  aiChangeConversationHistory: (target: import('../shared/types/ai').AiConversationHistoryTarget, threadId: string, action: import('../shared/types/ai').AiConversationHistoryAction) =>
    ipcRenderer.invoke('ai:changeConversationHistory', target, threadId, action),
  setAiSessionStore: (sessionId: string, store: any) => ipcRenderer.invoke('ai:setSessionStore', sessionId, store),
  aiSaveConversation: (sessionId: string, threadId: string, payload: import('../shared/types/ai').AiSaveConversationPayload) =>
    ipcRenderer.invoke('ai:saveConversation', sessionId, threadId, payload),
  aiCreateConversation: (
    sessionId: string,
    payload: {
      threadId?: string
      messages?: any[]
      title?: string
    },
  ) => ipcRenderer.invoke('ai:createConversation', sessionId, payload),
  appendAiSessionHistory: (sessionId: string, record: any, threadId?: string, draftOpenAiProtocol?: import('../shared/types/ai').AiOpenAiProtocol) =>
    ipcRenderer.invoke('ai:appendSessionHistory', sessionId, record, threadId, draftOpenAiProtocol),
  clearAiSessionHistory: (sessionId: string) => ipcRenderer.invoke('ai:clearSessionHistory', sessionId),
  onAiChatStream: (requestId: string, callback: (payload: any) => void) => {
    const channel = `ai:chatStream:${requestId}`
    const listener = (_event: any, payload: any) => callback(payload)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onAiApprovalNotificationClick: (callback: (sessionId: string) => void) => {
    const listener = (_event: any, sessionId: string) => callback(sessionId)
    ipcRenderer.on('ai:approvalNotificationClick', listener)
    return () => ipcRenderer.removeListener('ai:approvalNotificationClick', listener)
  },

  getLatencyEnabled: () => ipcRenderer.invoke('settings:getLatencyEnabled'),
  setLatencyEnabled: (enabled: boolean) => ipcRenderer.invoke('settings:setLatencyEnabled', enabled),
  getConnectionUsageStatsEnabled: () => ipcRenderer.invoke('settings:getConnectionUsageStatsEnabled'),
  setConnectionUsageStatsEnabled: (enabled: boolean) =>
    ipcRenderer.invoke('settings:setConnectionUsageStatsEnabled', enabled),
  getFancyCursorEnabled: () => ipcRenderer.invoke('settings:getFancyCursorEnabled'),
  setFancyCursorEnabled: (enabled: boolean) => ipcRenderer.invoke('settings:setFancyCursorEnabled', enabled),
  getFancyCursorStyle: () => ipcRenderer.invoke('settings:getFancyCursorStyle'),
  setFancyCursorStyle: (style: string) => ipcRenderer.invoke('settings:setFancyCursorStyle', style),
  getWorkspaceRestoreEnabled: () => ipcRenderer.invoke('settings:getWorkspaceRestoreEnabled'),
  setWorkspaceRestoreEnabled: (enabled: boolean) =>
    ipcRenderer.invoke('settings:setWorkspaceRestoreEnabled', enabled),
  getWorkspaceTabs: () => ipcRenderer.invoke('settings:getWorkspaceTabs'),
  setWorkspaceTabs: (state: any) => ipcRenderer.invoke('settings:setWorkspaceTabs', state),
  getAllSettings: () => ipcRenderer.invoke('settings:getAll'),
  onSettingsChanged: (callback: (change: AppSettingsChange) => void) => {
    const listener = (_event: unknown, change: AppSettingsChange) => callback(change)
    ipcRenderer.on('settings:changed', listener)
    return () => ipcRenderer.removeListener('settings:changed', listener)
  },
  onRuntimeSettingsChanged: (callback: (settings: AppRuntimeSettings) => void) => {
    const listener = (_event: unknown, settings: AppRuntimeSettings) => callback(settings)
    ipcRenderer.on('settings:runtimeChanged', listener)
    return () => ipcRenderer.removeListener('settings:runtimeChanged', listener)
  },
  setManySettings: (patch: any) => ipcRenderer.invoke('settings:setMany', patch),
  getAppBackground: () => ipcRenderer.invoke('settings:getAppBackground'),
  selectAppBackgroundImage: () => ipcRenderer.invoke('settings:selectAppBackgroundImage'),
  setAppBackgroundImage: (payload: {
    token?: string
    fit?: 'cover' | 'contain' | 'fill'
    overlay?: number
    clear?: boolean
  }) => ipcRenderer.invoke('settings:setAppBackgroundImage', payload),
  getLatencyIntervalMs: () => ipcRenderer.invoke('settings:getLatencyIntervalMs'),
  setLatencyIntervalMs: (intervalMs: number) => ipcRenderer.invoke('settings:setLatencyIntervalMs', intervalMs),

  exportConnections: (includeSecrets = false) =>
    ipcRenderer.invoke('store:exportConnections', includeSecrets),
  importConnections: () => ipcRenderer.invoke('store:importConnections'),
  importSshConfig: () => ipcRenderer.invoke('store:importSshConfig'),

  sshConnect: (connectionId: string, reuseWorkspaceConnection?: boolean) =>
    ipcRenderer.invoke('ssh:connect', connectionId, reuseWorkspaceConnection),
  aiOpenWorkspaceScope: (input: { connectionIds?: string[]; id?: string }) => ipcRenderer.invoke('ai:openWorkspaceScope', input),
  aiOpenWorkspaceConnection: (connectionId: string) => ipcRenderer.invoke('ai:openWorkspaceConnection', connectionId),
  aiListWorkspaceConversations: (hosts: { id: string; name: string; host: string; port?: number }[], limit?: number, archived?: boolean) =>
    ipcRenderer.invoke('ai:listWorkspaceConversations', hosts, limit, archived),
  aiListSchedules: () => ipcRenderer.invoke('ai:listSchedules'),
  aiGetNotificationSettings: () => ipcRenderer.invoke('ai:getNotificationSettings'),
  aiSaveNotificationSettings: (input: import('../shared/aiNotifications').AiNotificationInput) => ipcRenderer.invoke('ai:saveNotificationSettings', input),
  aiTestNotification: () => ipcRenderer.invoke('ai:testNotification'),
  aiSaveSchedule: (input: import('../shared/aiSchedules').AiScheduleInput) => ipcRenderer.invoke('ai:saveSchedule', input),
  aiRemoveSchedule: (id: string) => ipcRenderer.invoke('ai:removeSchedule', id),
  aiRunSchedule: (id: string) => ipcRenderer.invoke('ai:runSchedule', id),
  aiStopScheduleRun: (id: string) => ipcRenderer.invoke('ai:stopScheduleRun', id),
  onAiSchedulesChanged: (callback: (state: import('../shared/aiSchedules').AiScheduleSnapshot) => void) => {
    const listener = (_event: unknown, state: import('../shared/aiSchedules').AiScheduleSnapshot) => callback(state)
    ipcRenderer.on('ai:schedulesChanged', listener)
    return () => ipcRenderer.removeListener('ai:schedulesChanged', listener)
  },
  aiCancelWorkspaceConnection: (connectionId: string) => ipcRenderer.invoke('ai:cancelWorkspaceConnection', connectionId),
  aiCloseWorkspaceConnection: (sessionId: string) => ipcRenderer.invoke('ai:closeWorkspaceConnection', sessionId),
  onAiWorkspaceConnection: (callback: (event: import('../shared/aiWorkspace').AiWorkspaceConnectionEvent) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, event: import('../shared/aiWorkspace').AiWorkspaceConnectionEvent) => callback(event)
    ipcRenderer.on('ai:workspaceConnection', listener)
    return () => ipcRenderer.removeListener('ai:workspaceConnection', listener)
  },
  sshCancelConnect: (connectionId: string) => ipcRenderer.invoke('ssh:cancelConnect', connectionId),
  onSshConnectionProgress: (callback: (data: import('../shared/sshConnectionProgress').SshConnectionProgress) => void) => {
    const handler = (_event: Electron.IpcRendererEvent, data: import('../shared/sshConnectionProgress').SshConnectionProgress) => callback(data)
    ipcRenderer.on('ssh:connectionProgress', handler)
    return () => ipcRenderer.removeListener('ssh:connectionProgress', handler)
  },
  onSshKeyboardInteractiveClosed: (callback: (requestId: string) => void) => {
    const handler = (_event: Electron.IpcRendererEvent, requestId: string) => callback(requestId)
    ipcRenderer.on('ssh:keyboardInteractiveClosed', handler)
    return () => ipcRenderer.removeListener('ssh:keyboardInteractiveClosed', handler)
  },
  /** Reuse sessionId: tear down old transport and open a new shell in place */
  sshReconnect: (sessionId: string, connectionId: string) =>
    ipcRenderer.invoke('ssh:reconnect', sessionId, connectionId),
  sshTakeStartupNotices: (sessionId: string) => ipcRenderer.invoke('ssh:takeStartupNotices', sessionId),
  sshDisconnect: (sessionId: string) => ipcRenderer.invoke('ssh:disconnect', sessionId),
  sshWrite: (sessionId: string, data: string) => ipcRenderer.send('ssh:write', sessionId, data),
  sshSetOutputPaused: (sessionId: string, paused: boolean) => ipcRenderer.send('ssh:outputFlowControl', sessionId, paused),
  sshResize: (sessionId: string, cols: number, rows: number) => ipcRenderer.send('ssh:resize', sessionId, cols, rows),
  sshTestConnection: (connectionId: string) => ipcRenderer.invoke('ssh:testConnection', connectionId),
  sshTestConnectionParams: (params: {
    host: string
    port: number
    username: string
    password?: string
    privateKey?: string
    connectionId?: string
    savedCredentialId?: string
    jumpHost?: string
    jumpPort?: number
    jumpUsername?: string
    jumpPassword?: string
    jumpPrivateKey?: string
    useAgent?: boolean
  }) => ipcRenderer.invoke('ssh:testConnectionParams', params),
  sshDiagnoseConnectionParams: (params: {
    host: string
    port: number
    username: string
    password?: string
    privateKey?: string
    connectionId?: string
    savedCredentialId?: string
    jumpHost?: string
    jumpPort?: number
    jumpUsername?: string
    jumpPassword?: string
    jumpPrivateKey?: string
    useAgent?: boolean
  }) => ipcRenderer.invoke('ssh:diagnoseConnectionParams', params),

  sshRemoveHostKey: (host: string, port: number) => ipcRenderer.invoke('ssh:removeHostKey', host, port),
  sshListHostKeys: () => ipcRenderer.invoke('ssh:listHostKeys'),
  sshUpdateHostKey: (host: string, port: number, keyBuffer: Buffer) => ipcRenderer.invoke('ssh:updateHostKey', host, port, keyBuffer),
  /** Trust host key from test/diagnose result (public key base64). */
  sshTrustHostKey: (host: string, port: number, keyBase64: string) =>
    ipcRenderer.invoke('ssh:trustHostKey', host, port, keyBase64),
  sshGetHostKeyFingerprint: (host: string, port: number) => ipcRenderer.invoke('ssh:getHostKeyFingerprint', host, port),
  sshConfirmHostKey: (connectionId: string) => ipcRenderer.invoke('ssh:confirmHostKey', connectionId),
  sshRejectHostKey: (connectionId: string) => ipcRenderer.invoke('ssh:rejectHostKey', connectionId),
  sshReplyKeyboardInteractive: (requestId: string, answers: string[] | null) =>
    ipcRenderer.invoke('ssh:replyKeyboardInteractive', requestId, answers),
  onSshHostKeyMismatch: (callback: (data: {
    connectionId: string
    host: string
    port: number
    existingFingerprint: string
    newFingerprint: string
    role?: 'target' | 'jump'
  }) => void) => {
    const listener = (_event: any, data: {
      connectionId: string
      host: string
      port: number
      existingFingerprint: string
      newFingerprint: string
      role?: 'target' | 'jump'
    }) => callback(data)
    ipcRenderer.on('ssh:hostKeyMismatch', listener)
    return () => ipcRenderer.removeListener('ssh:hostKeyMismatch', listener)
  },
  onSshKeyboardInteractive: (
    callback: (data: {
      requestId: string
      sessionId: string
      name: string
      instructions: string
      prompts: Array<{ prompt: string; echo: boolean }>
      role: 'target' | 'jump'
    }) => void,
  ) => {
    const listener = (_event: any, data: any) => callback(data)
    ipcRenderer.on('ssh:keyboardInteractive', listener)
    return () => ipcRenderer.removeListener('ssh:keyboardInteractive', listener)
  },
  onSshDecryptionFailed: (callback: (data: { connectionId: string; field: 'password' | 'privateKey' | 'apiKey'; message: string }) => void) => {
    const listener = (_event: any, data: { connectionId: string; field: 'password' | 'privateKey' | 'apiKey'; message: string }) => callback(data)
    ipcRenderer.on('ssh:decryptionFailed', listener)
    return () => ipcRenderer.removeListener('ssh:decryptionFailed', listener)
  },

  sshStartLatencyMonitor: (sessionId: string) => ipcRenderer.invoke('ssh:startLatencyMonitor', sessionId),
  sshStopLatencyMonitor: (sessionId: string) => ipcRenderer.invoke('ssh:stopLatencyMonitor', sessionId),
  sshMeasureLatency: (sessionId: string) => ipcRenderer.invoke('ssh:measureLatency', sessionId),
  sshExec: (sessionId: string, command: string, timeoutMs?: number) => ipcRenderer.invoke('ssh:exec', sessionId, command, timeoutMs),
  mcpListTools: () => ipcRenderer.invoke('mcp:listTools'),
  mcpListJobs: () => ipcRenderer.invoke('mcp:listJobs'),
  onMcpJobsChanged: (callback: (jobs: import('../shared/mcp/types').SshMcpJobSummary[]) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, jobs: import('../shared/mcp/types').SshMcpJobSummary[]) => callback(jobs)
    ipcRenderer.on('mcp:jobsChanged', listener)
    return () => { ipcRenderer.removeListener('mcp:jobsChanged', listener) }
  },
  mcpCallTool: (name: string, args?: Record<string, unknown>) =>
    ipcRenderer.invoke('mcp:callTool', name, args ?? {}),
  mcpGetHttpStatus: () => ipcRenderer.invoke('mcp:getHttpStatus'),
  mcpSetHttpEnabled: (enabled: boolean) => ipcRenderer.invoke('mcp:setHttpEnabled', enabled),
  mcpSetHttpPort: (port: number) => ipcRenderer.invoke('mcp:setHttpPort', port),
  mcpSetApprovalMode: (mode: 'auto' | 'ask-destructive' | 'deny-destructive') =>
    ipcRenderer.invoke('mcp:setApprovalMode', mode),
  mcpRotateHttpToken: () => ipcRenderer.invoke('mcp:rotateHttpToken'),
  mcpListDirectoryApprovals: () => ipcRenderer.invoke('mcp:listDirectoryApprovals'),
  mcpRevokeDirectoryApproval: (id: string) => ipcRenderer.invoke('mcp:revokeDirectoryApproval', id),
  mcpReportConnectResult: (requestId: string, result: { sessionId?: string; error?: string }) =>
    ipcRenderer.invoke('mcp:connectResult', requestId, result),
  onMcpConnectRequest: (callback: (payload: { requestId: string; connectionId: string }) => void) => {
    const channel = 'mcp:connectRequest'
    const listener = (
      _event: unknown,
      payload: { requestId: string; connectionId: string },
    ) => callback(payload)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onMcpCloseSession: (callback: (sessionId: string) => void) => {
    const channel = 'mcp:closeSession'
    const listener = (_event: unknown, sessionId: string) => callback(sessionId)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onMcpConnectionsChanged: (callback: () => void) => {
    const channel = 'mcp:connectionsChanged'
    const listener = () => callback()
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },

  /** Docker availability probe for an SSH session (sessionId only; no socket/path/API). */
  dockerProbe: (sessionId: string) => ipcRenderer.invoke('docker:probe', sessionId),
  /** List containers (sessionId only; main constructs Docker API path). */
  dockerListContainers: (sessionId: string) =>
    ipcRenderer.invoke('docker:list-containers', sessionId),
  /** Inspect one container (sessionId + validated containerId only). */
  dockerInspectContainer: (sessionId: string, containerId: string) =>
    ipcRenderer.invoke('docker:inspect-container', sessionId, containerId),
  /**
   * Container lifecycle action (start | stop | restart only).
   * Main constructs method/path/query/timeout; no free-form Docker API.
   */
  dockerContainerAction: (
    sessionId: string,
    containerId: string,
    action: 'start' | 'stop' | 'restart',
  ) => ipcRenderer.invoke('docker:container-action', sessionId, containerId, action),
  /**
   * Start container log stream (sessionId + containerId + {tail, follow, requestId} only).
   * requestId must be 32 hex; events carry requestId for pre-resolve handshake.
   */
  dockerStartContainerLogs: (
    sessionId: string,
    containerId: string,
    options: { tail: 100 | 200 | 500 | 1000; follow: boolean; requestId: string },
  ) => ipcRenderer.invoke('docker:start-container-logs', sessionId, containerId, options),
  /** Stop log stream by main-issued streamId (owner-checked). Idempotent. */
  dockerStopContainerLogs: (streamId: string) =>
    ipcRenderer.invoke('docker:stop-container-logs', streamId),
  onDockerContainerLogData: (
    callback: (payload: {
      streamId: string
      requestId: string
      entries: Array<{
        sequence: number
        stream: 'stdout' | 'stderr'
        timestamp: string | null
        text: string
      }>
      droppedFromMain: number
    }) => void,
  ) => {
    const channel = 'docker:container-log-data'
    const listener = (
      _event: unknown,
      payload: {
        streamId: string
        requestId: string
        entries: Array<{
          sequence: number
          stream: 'stdout' | 'stderr'
          timestamp: string | null
          text: string
        }>
        droppedFromMain: number
      },
    ) => callback(payload)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onDockerContainerLogState: (
    callback: (payload: {
      streamId: string
      requestId: string
      state: 'connecting' | 'streaming' | 'ended' | 'disconnected' | 'error'
      code?: string
    }) => void,
  ) => {
    const channel = 'docker:container-log-state'
    const listener = (
      _event: unknown,
      payload: {
        streamId: string
        requestId: string
        state: 'connecting' | 'streaming' | 'ended' | 'disconnected' | 'error'
        code?: string
      },
    ) => callback(payload)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },

  /**
   * Start container interactive exec (shell enum + size + requestId only).
   * Main maps shell to fixed /bin/bash or /bin/sh; no arbitrary Cmd.
   */
  dockerStartContainerExec: (
    sessionId: string,
    containerId: string,
    options: {
      shell: 'bash' | 'sh'
      requestId: string
      cols: number
      rows: number
    },
  ) => ipcRenderer.invoke('docker:start-container-exec', sessionId, containerId, options),
  dockerWriteContainerExec: (terminalId: string, data: string) =>
    ipcRenderer.invoke('docker:write-container-exec', terminalId, data),
  dockerResizeContainerExec: (terminalId: string, cols: number, rows: number) =>
    ipcRenderer.invoke('docker:resize-container-exec', terminalId, cols, rows),
  dockerStopContainerExec: (terminalId: string) =>
    ipcRenderer.invoke('docker:stop-container-exec', terminalId),
  onDockerContainerExecData: (
    callback: (payload: {
      requestId: string
      terminalId: string
      sequence: number
      data: ArrayBuffer
    }) => void,
  ) => {
    const channel = 'docker:container-exec-data'
    const listener = (
      _event: unknown,
      payload: {
        requestId: string
        terminalId: string
        sequence: number
        data: ArrayBuffer
      },
    ) => callback(payload)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onDockerContainerExecState: (
    callback: (payload: {
      requestId: string
      terminalId: string | null
      state: 'connecting' | 'attached' | 'ended' | 'disconnected' | 'error'
      code?: string
      exitCode?: number | null
    }) => void,
  ) => {
    const channel = 'docker:container-exec-state'
    const listener = (
      _event: unknown,
      payload: {
        requestId: string
        terminalId: string | null
        state: 'connecting' | 'attached' | 'ended' | 'disconnected' | 'error'
        code?: string
        exitCode?: number | null
      },
    ) => callback(payload)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },

  getMonitorEnabled: () => ipcRenderer.invoke('settings:getMonitorEnabled'),
  setMonitorEnabled: (enabled: boolean) => ipcRenderer.invoke('settings:setMonitorEnabled', enabled),
  getMonitorIntervalMs: () => ipcRenderer.invoke('settings:getMonitorIntervalMs'),
  setMonitorIntervalMs: (intervalMs: number) => ipcRenderer.invoke('settings:setMonitorIntervalMs', intervalMs),
  monitorStart: (connectionId: string, sessionId: string) =>
    ipcRenderer.invoke('monitor:start', connectionId, sessionId),
  monitorStop: (connectionId: string) => ipcRenderer.invoke('monitor:stop', connectionId),
  monitorGetAlertRule: (connectionId: string) => ipcRenderer.invoke('monitor:getAlertRule', connectionId),
  monitorSetAlertRule: (connectionId: string, rule: unknown) => ipcRenderer.invoke('monitor:setAlertRule', connectionId, rule),
  monitorGetBackgroundStatus: (connectionId: string) => ipcRenderer.invoke('monitor:getBackgroundStatus', connectionId),
  monitorRetryBackground: (connectionId: string) => ipcRenderer.invoke('monitor:retryBackground', connectionId),
  onMonitorAlertClick: (callback: (connectionId: string) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, connectionId: string) => callback(connectionId)
    ipcRenderer.on('monitor:alertClick', listener)
    return () => ipcRenderer.removeListener('monitor:alertClick', listener)
  },

  ...createSftpApi(ipcRenderer),

  getPathForFile: (file: File) => webUtils.getPathForFile(file),

  /** Real scratch directory (`os.tmpdir()`), used to refuse archive-viewer drops. */
  getTempDir: (): Promise<string> => ipcRenderer.invoke('fs:getTempDir'),

  readPrivateKeyFile: () => ipcRenderer.invoke('dialog:readPrivateKey'),

  shellOpenPath: (filePath: string) => ipcRenderer.invoke('shell:openPath', filePath),
  shellShowItemInFolder: (filePath: string) => ipcRenderer.invoke('shell:showItemInFolder', filePath),
  openExternal: (url: string) => ipcRenderer.invoke('shell:openExternal', url),

  clipboardReadText: () => ipcRenderer.invoke('clipboard:readText'),
  clipboardWriteText: (text: string) => ipcRenderer.invoke('clipboard:writeText', text),

  onSshData: (sessionId: string, callback: (data: string) => void) => {
    const channel = `ssh:data:${sessionId}`
    const listener = (_event: any, data: string) => callback(data)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onSshClosed: (sessionId: string, callback: () => void) => {
    const channel = `ssh:closed:${sessionId}`
    const listener = () => callback()
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onSshReconnected: (sessionId: string, callback: () => void) => {
    const channel = `ssh:reconnected:${sessionId}`
    const listener = () => callback()
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },
  onSshError: (sessionId: string, callback: (error: string) => void) => {
    const channel = `ssh:error:${sessionId}`
    const listener = (_event: any, error: string) => callback(error)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },

  onSshLatency: (sessionId: string, callback: (latencyMs: number) => void) => {
    const channel = `ssh:latency:${sessionId}`
    const listener = (_event: any, latencyMs: number) => callback(latencyMs)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },

  onMonitorData: (connectionId: string, callback: (data: any) => void) => {
    const channel = `monitor:data:${connectionId}`
    const listener = (_event: any, data: any) => callback(data)
    ipcRenderer.on(channel, listener)
    return () => ipcRenderer.removeListener(channel, listener)
  },

  onGlobalHotkeyFailed: (callback: (accelerator: string) => void) => {
    const listener = (_event: any, accelerator: string) => callback(accelerator)
    ipcRenderer.on('app:globalHotkeyFailed', listener)
    return () => ipcRenderer.removeListener('app:globalHotkeyFailed', listener)
  },

  onLocaleChanged: (callback: (locale: string) => void) => {
    const listener = (_event: any, locale: string) => callback(locale)
    ipcRenderer.on('app:localeChanged', listener)
    return () => ipcRenderer.removeListener('app:localeChanged', listener)
  },

  syncSystemLocale: () => ipcRenderer.invoke('app:syncSystemLocale'),

  updateTitleBar: (theme: string, colors?: { color: string; symbolColor: string }) => ipcRenderer.send('titlebar:theme', theme, colors),

  // Database (MySQL / PostgreSQL; optional SSH tunnel)
  dbListConnections: () => ipcRenderer.invoke('db:listConnections'),
  dbListGroups: () => ipcRenderer.invoke('db:listGroups'),
  dbGetConnectionPassword: (id: string) => ipcRenderer.invoke('db:getConnectionPassword', id),
  dbSaveConnection: (conn: any) => ipcRenderer.invoke('db:saveConnection', conn),
  dbDeleteConnection: (id: string) => ipcRenderer.invoke('db:deleteConnection', id),
  dbReorderConnections: (orderedIds: string[]) =>
    ipcRenderer.invoke('db:reorderConnections', orderedIds),
  dbExportConnections: (includePassword?: boolean) =>
    ipcRenderer.invoke('db:exportConnections', includePassword),
  dbImportConnections: () => ipcRenderer.invoke('db:importConnections'),
  dbListSshConnections: () => ipcRenderer.invoke('db:listSshConnections'),
  dbTestConnection: (params: any) => ipcRenderer.invoke('db:testConnection', params),
  dbConnect: (connectionId: string) => ipcRenderer.invoke('db:connect', connectionId),
  dbDisconnect: (sessionId: string) => ipcRenderer.invoke('db:disconnect', sessionId),
  dbDisconnectByConnectionId: (connectionId: string) =>
    ipcRenderer.invoke('db:disconnectByConnectionId', connectionId),
  dbTakePendingSessionLost: (connectionId: string, sessionId?: string) =>
    ipcRenderer.invoke('db:takePendingSessionLost', connectionId, sessionId),
  onDbSessionLost: (
    callback: (data: {
      sessionId: string
      connectionId: string
      reason: string
      detail?: string
      message?: string
    }) => void,
  ) => {
    const listener = (
      _event: any,
      data: {
        sessionId: string
        connectionId: string
        reason: string
        detail?: string
        message?: string
      },
    ) => callback(data)
    ipcRenderer.on('db:sessionLost', listener)
    return () => ipcRenderer.removeListener('db:sessionLost', listener)
  },
  dbGetSession: (sessionId: string) => ipcRenderer.invoke('db:getSession', sessionId),
  dbListDatabases: (sessionId: string) => ipcRenderer.invoke('db:listDatabases', sessionId),
  dbListTables: (sessionId: string, database?: string) => ipcRenderer.invoke('db:listTables', sessionId, database),
  dbListTableInfos: (sessionId: string, database?: string) => ipcRenderer.invoke('db:listTableInfos', sessionId, database),
  dbGetTableColumns: (sessionId: string, database: string, table: string) =>
    ipcRenderer.invoke('db:getTableColumns', sessionId, database, table),
  dbGetTableIndexes: (sessionId: string, database: string, table: string) =>
    ipcRenderer.invoke('db:getTableIndexes', sessionId, database, table),
  dbGetCreateTable: (sessionId: string, database: string, table: string) =>
    ipcRenderer.invoke('db:getCreateTable', sessionId, database, table),
  dbBrowseTable: (
    sessionId: string,
    database: string,
    table: string,
    page?: number,
    pageSize?: number,
    options?: {
      orderBy?: string
      orderDir?: 'asc' | 'desc'
      /** Custom WHERE predicate (no leading WHERE) */
      where?: string
      filters?: Array<{ column: string; op: string; value?: string }>
    },
  ) => ipcRenderer.invoke('db:browseTable', sessionId, database, table, page, pageSize, options),
  dbUseDatabase: (sessionId: string, database: string) => ipcRenderer.invoke('db:useDatabase', sessionId, database),
  dbSetDefaultQueryDatabase: (sessionId: string, database: string | null) => ipcRenderer.invoke('db:setDefaultQueryDatabase', sessionId, database),
  dbCreateDatabase: (
    sessionId: string,
    name: string,
    options?: { charset?: string; collate?: string; encoding?: string; template?: string },
  ) => ipcRenderer.invoke('db:createDatabase', sessionId, name, options),
  dbDropObject: (sessionId: string, target: DbDropTarget) => ipcRenderer.invoke('db:dropObject', sessionId, target),
  dbQuery: (
    sessionId: string,
    sql: string,
    options?: {
      maxRows?: number
      timeoutMs?: number
      queryId?: string
      database?: string
      clientKey?: string
      readOnly?: boolean
    },
  ) => ipcRenderer.invoke('db:query', sessionId, sql, options),
  dbCancelQuery: (sessionId: string, queryId: string) =>
    ipcRenderer.invoke('db:cancelQuery', sessionId, queryId),
  dbSelectSqlScript: () => ipcRenderer.invoke('db:selectSqlScript'),
  dbRunSqlScript: (sessionId: string, token: string, database?: string) =>
    ipcRenderer.invoke('db:runSqlScript', sessionId, token, database),
  dbCancelSqlScript: (jobId: string) => ipcRenderer.invoke('db:cancelSqlScript', jobId),
  onDbScriptProgress: (callback: (data: any) => void) => {
    const listener = (_event: any, data: any) => callback(data)
    ipcRenderer.on('db:scriptProgress', listener)
    return () => ipcRenderer.removeListener('db:scriptProgress', listener)
  },
  dbExplain: (sessionId: string, sql: string, database?: string) =>
    ipcRenderer.invoke('db:explain', sessionId, sql, database),
  dbBeginTransaction: (sessionId: string, clientKey: string, database?: string) =>
    ipcRenderer.invoke('db:beginTransaction', sessionId, clientKey, database),
  dbCommitTransaction: (sessionId: string, clientKey: string) =>
    ipcRenderer.invoke('db:commitTransaction', sessionId, clientKey),
  dbRollbackTransaction: (sessionId: string, clientKey: string) =>
    ipcRenderer.invoke('db:rollbackTransaction', sessionId, clientKey),
  dbGetTransactionState: (sessionId: string, clientKey: string) =>
    ipcRenderer.invoke('db:getTransactionState', sessionId, clientKey),
  dbReleaseClient: (sessionId: string, clientKey: string) =>
    ipcRenderer.invoke('db:releaseClient', sessionId, clientKey),
  dbAssessSqlRisk: (sql: string) => ipcRenderer.invoke('db:assessSqlRisk', sql),
  dbExportTable: (input: {
    sessionId: string
    database: string
    table: string
    format?: 'csv' | 'jsonl'
    options?: {
      orderBy?: string
      orderDir?: 'asc' | 'desc'
      where?: string
      filters?: Array<{ column: string; op: string; value?: string }>
    }
    maxRows?: number
    defaultFileName?: string
  }) => ipcRenderer.invoke('db:exportTable', input),
  dbExportDatabase: (input: import('../shared/types/database').DbExportDatabaseRequest) => ipcRenderer.invoke('db:exportDatabase', input),
  dbCancelExport: (exportId: string) => ipcRenderer.invoke('db:cancelExport', exportId),
  onDbExportProgress: (
    callback: (data: import('../shared/types/database').DbExportProgress) => void,
  ) => {
    const listener = (_event: any, data: any) => callback(data)
    ipcRenderer.on('db:exportProgress', listener)
    return () => ipcRenderer.removeListener('db:exportProgress', listener)
  },
  dbListQueryHistory: (connectionId?: string) =>
    ipcRenderer.invoke('db:listQueryHistory', connectionId),
  dbPushQueryHistory: (input: {
    sql: string
    database?: string
    connectionId?: string
    status?: 'success' | 'failed' | 'cancelled'
    durationMs?: number
    rowCount?: number
    affectedRows?: number
    errorSummary?: string
    slow?: boolean
    runScope?: 'selection' | 'statement' | 'all' | 'explain'
    truncated?: boolean
  }) => ipcRenderer.invoke('db:pushQueryHistory', input),
  dbClearQueryHistory: (connectionId?: string) =>
    ipcRenderer.invoke('db:clearQueryHistory', connectionId),
  dbMergeQueryHistoryLegacy: (items: unknown[]) =>
    ipcRenderer.invoke('db:mergeQueryHistoryLegacy', items),

  // Auto-updater
  getUpdateStatus: () => ipcRenderer.invoke('updater:status'),
  checkForUpdates: () => ipcRenderer.invoke('updater:check'),
  downloadUpdate: () => ipcRenderer.invoke('updater:download'),
  cancelUpdateDownload: () => ipcRenderer.invoke('updater:cancel-download'),
  quitAndInstall: () => ipcRenderer.invoke('updater:install'),
  skipUpdateVersion: (version: string) => ipcRenderer.invoke('updater:skipVersion', version),
  getAutoUpdateEnabled: () => ipcRenderer.invoke('settings:getAutoUpdateEnabled'),
  setAutoUpdateEnabled: (enabled: boolean) => ipcRenderer.invoke('settings:setAutoUpdateEnabled', enabled),
  onUpdateStatus: (callback: (status: any) => void) => {
    const listener = (_event: any, status: any) => callback(status)
    ipcRenderer.on('updater:status', listener)
    return () => ipcRenderer.removeListener('updater:status', listener)
  },

  // App info / session logs
  getAppInfo: () => ipcRenderer.invoke('app:getInfo'),
  getAppResourceStats: () => ipcRenderer.invoke('app:getResourceStats'),
  openSessionLogDir: () => ipcRenderer.invoke('sessionLog:openDir'),
})
