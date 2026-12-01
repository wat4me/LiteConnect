import { AiExecutionService } from '../ai/execution/executionService'
import { readAiSessionStore, upsertAiHistoryRecord, writeAiContextCheckpoint } from '../ai/history/historyStore'
import { hydrateAiImages } from '../ai/history/imageStore'
import { workspaceScopes } from '../ai/workspace/workspaceScopes'
import { getSessionOwner } from '../window/windowRegistry'
import type { SshMcpRuntime } from '../mcp/runtime'
import type { SettingsStore } from '../store/settingsStore'
import type { AiKnowledgeService } from '../ai/knowledge/knowledgeService'

export function createAiExecutionService(settings: SettingsStore, runtime?: SshMcpRuntime, knowledge?: AiKnowledgeService): AiExecutionService {
  return new AiExecutionService({
    settings: {
      ready: () => settings.init().then(() => settings.initMigrations()),
      config: () => settings.getAiResolvedConfig(),
      toolPermission: () => settings.getAiPreferences().toolPermission,
      limits: () => {
        const value = settings.getAiPreferences()
        return { maxThreads: value.historyMaxThreads, maxMessages: value.historyMaxMessages }
      },
    },
    history: { read: readAiSessionStore, save: upsertAiHistoryRecord, checkpoint: writeAiContextCheckpoint, hydrate: hydrateAiImages },
    runtime,
    knowledge: knowledge ? (sessionId, owner, options) => knowledge.access(sessionId, owner, options) : undefined,
    knowledgeGroups: knowledge ? input => knowledge.groups.manage(input) : undefined,
    groupKnowledge: knowledge ? (groupId, input) => knowledge.groupAccess(groupId).manage(input) : undefined,
    workspaceOwned: (id, owner) => {
      if (!id.startsWith('workspace:')) return false
      try { workspaceScopes.owned(id, owner); return true } catch { return false }
    },
    workspaceTargets: (id, owner) => workspaceScopes.targets(id, owner),
    sessionOwner: id => getSessionOwner(id),
    onError: error => console.warn('Could not deliver AI background results', error),
  })
}
