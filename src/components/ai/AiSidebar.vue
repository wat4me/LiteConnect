<script setup lang="ts">
import { knowledgeGroupConnectionId } from '@shared/aiKnowledgeGroups'
import { useAiNewConversation } from '@/composables/ai/useAiNewConversation'
import { useAiClearConversation } from '@/composables/ai/useAiClearConversation'
import { useAiSidebarSession } from '@/composables/ai/useAiSidebarSession'
import { useAiMessageActions } from '@/composables/ai/useAiMessageActions'
import { useAiSidebarModelMenu } from '@/composables/ai/useAiSidebarModelMenu'
import { computed, inject, nextTick, onActivated, onBeforeUnmount, onDeactivated, onMounted, reactive, ref, useId, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus/es/components/message/index'
import type { AiToolRun } from '../../env.d.ts'
import { useAiChat } from '../../composables/ai/useAiChat'
import { appConfirm } from '@/composables/app/useAppDialog'
import {
  buildAiTerminalConfirmCopy,
  normalizeTerminalText,
  terminalFillPayload,
} from '@/utils/terminal/terminalPaste'
import { synchronizedInputKey } from '@/composables/terminal/useSynchronizedInput'
import AppIcon from '../icons/AppIcon.vue'
import AiImageStrip from './AiImageStrip.vue'
import AiToolApprovals from './AiToolApprovals.vue'
import AiConversationMenu, { type AiConversationMenuItem } from './AiConversationMenu.vue'
import AiBackgroundTasks from './AiBackgroundTasks.vue'
import AiUserQuestion from './AiUserQuestion.vue'
import { useAiComposerImages } from '@/composables/ai/useAiComposerImages'
import AiSettingsPanel from './AiSettingsPanel.vue'
import AiComposerSelector from './AiComposerSelector.vue'
import AiModelMenuItems from './AiModelMenuItems.vue'
import AiContextMeter from './AiContextMeter.vue'
import type { AiToolPermissionMode } from '@shared/aiToolPolicy'
import AiChatView from './AiChatView.vue'
import AiRecentConversations from './AiRecentConversations.vue'
import AiExecutionHistory from './AiExecutionHistory.vue'
import AiKnowledge from './AiKnowledge.vue'
import { formatTokenCount, modelContextSource } from '@shared/aiContext'
import { aiToolSchemaTokens } from '@shared/aiContextPressure'
import { aiToolGroupsFromHistory, normalizeAiToolGroups } from '@shared/aiToolCatalog'
import { flattenConversationForApi } from '@shared/aiMessages'
import { projectAiHistoryForContext, AI_COMPACTION_NEW_THREAD_AT } from '@shared/aiCompaction'
import type { AiWorkspaceTarget } from '@shared/aiWorkspace'
import { workspaceToolsForChat, workspaceToolSystemAddendum } from '@shared/aiWorkspacePrompt'
import { estimateSidebarAiRequest } from '@shared/aiSidebarPrompt'
import { useAiSidebarHistory } from '@/composables/ai/useAiSidebarHistory'
import { threadTitleTooltip } from '@/utils/ai/threadTitle'
import { sftpListedCwdState } from '@/utils/sftp/sftpListedCwd'
import type { AiOpenAiProtocol } from '@shared/types/ai'
import type { AiComposerSelectionRequest } from '@/domain/ai/chat'

const { t } = useI18n()
const terminalRegistry = inject(synchronizedInputKey, null)

const props = withDefaults(defineProps<{
  sessionId: string
  terminalSessionId?: string | null
  workspace?: boolean
  disconnectAvailable?: boolean
  connectionBusy?: boolean
  workspaceTargets?: AiWorkspaceTarget[]
  executionAvailable?: boolean
  active?: boolean
  taskFloatTarget?: HTMLElement
  taskFloatActive?: boolean
  /** Increments only when a previously closed AI panel opens for this SSH session. */
  openGeneration?: number
  selectionRequest?: AiComposerSelectionRequest | null
}>(), { active: true, openGeneration: 0, executionAvailable: true })

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'selectionConsumed', id: number): void
  (e: 'request-other-host-chat'): void
  (e: 'disconnect-ssh'): void
  (e: 'conversation-cleared'): void
  (e: 'history-changed'): void
}>()

const cwd = computed(() => {
  const paths = sftpListedCwdState()
  return paths[props.terminalSessionId || props.sessionId] || paths[props.sessionId]
})
const chat = useAiChat({ cwd: sessionId => sessionId === props.sessionId ? cwd.value : undefined })
const {
  settings,
  refreshSettings,
  replaceSettings,
  activeProvider,
  displayModelName,
  activeContextWindowTokens,
  compactContext,
  getSessionState,
  startNewConversation,
  updateConversation,
  switchConversation,
  deleteConversation,
  changeConversationHistory,
  clearAllConversations,
  clearMessages,
  regenerateMessage,
  retryMessage,
  editUserMessageAndResend,
  deleteMessage,
  answerQuestion,
  getQuestionDraft,
} = chat

const knowledgeRef = ref<InstanceType<typeof AiKnowledge> | null>(null)
const undoneKnowledgeRuns = ref<Set<string>>(new Set())
const undoingKnowledgeRuns = ref<Set<string>>(new Set())
watch(() => props.sessionId, () => {
  undoneKnowledgeRuns.value = new Set()
  undoingKnowledgeRuns.value = new Set()
})
function openKnowledge(run: AiToolRun) {
  try {
    const result = JSON.parse(run.content)
    void knowledgeRef.value?.show(result.groupId ? knowledgeGroupConnectionId(result.groupId) : result.connectionId, result.documentId)
  } catch { void knowledgeRef.value?.show() }
}
async function undoKnowledge(run: AiToolRun) {
  if (undoneKnowledgeRuns.value.has(run.id) || undoingKnowledgeRuns.value.has(run.id)) return
  let parsed: { connectionId?: string; groupId?: string; documentId?: string; revision?: number; created?: boolean; previousRevision?: number }
  try { parsed = JSON.parse(run.content) } catch { return }
  if (!parsed.documentId || typeof parsed.revision !== 'number') return
  const nextUndoing = new Set(undoingKnowledgeRuns.value)
  nextUndoing.add(run.id)
  undoingKnowledgeRuns.value = nextUndoing
  try {
    const overview = parsed.groupId
      ? await window.LiteConnect.aiGroupKnowledge(parsed.groupId, { action: 'overview' })
      : await window.LiteConnect.aiKnowledge(props.sessionId, { action: 'overview' })
    const scope = parsed.groupId
      ? overview.groups?.find(item => item.groupId === parsed.groupId)
      : overview.targets.find(item => item.connectionId === parsed.connectionId)
    if (!scope) throw new Error('KNOWLEDGE_NOT_FOUND')
    const request = parsed.created
      ? { action: 'delete' as const, connectionId: scope.connectionId, groupId: scope.groupId, binding: scope.binding, documentId: parsed.documentId, expectedRevision: parsed.revision }
      : { action: 'restore' as const, connectionId: scope.connectionId, groupId: scope.groupId, binding: scope.binding, documentId: parsed.documentId, revision: parsed.previousRevision, expectedRevision: parsed.revision }
    if (parsed.groupId) await window.LiteConnect.aiGroupKnowledge(parsed.groupId, request)
    else await window.LiteConnect.aiKnowledge(props.sessionId, request)
    const nextUndone = new Set(undoneKnowledgeRuns.value)
    nextUndone.add(run.id)
    undoneKnowledgeRuns.value = nextUndone
    ElMessage.success(t('ai.knowledge.undone'))
    void knowledgeRef.value?.refreshOverview()
  } catch (error) {
    const code = String(error instanceof Error ? error.message : error).match(/KNOWLEDGE_([A-Z_]+)/)?.[1]
    if (code === 'CONFLICT' || code === 'NOT_FOUND') ElMessage.warning(t('ai.knowledge.undoConflict'))
    else ElMessage.error(t('ai.knowledge.errors.UNAVAILABLE'))
  } finally {
    const cleared = new Set(undoingKnowledgeRuns.value)
    cleared.delete(run.id)
    undoingKnowledgeRuns.value = cleared
  }
}
function triggerKnowledgePrompt(payload: { prompt: string; writeOnce: boolean }) {
  if (!props.executionAvailable || !hasApiConfigured.value || loading.value || savingComposer.value || newConversationBusy.value || clearingConversation.value) return
  void handleSendText(payload.prompt, undefined, payload.writeOnce ? { knowledgeWriteOnce: true } : undefined)
}
const compactionCount = computed(() => getSessionState(props.sessionId).compactionCount)
const reminderKey = computed(() => `${props.sessionId}:${getSessionState(props.sessionId).activeThreadId}`)
const showExecutionHistory = ref(false)
const executionRecordKey = ref('')
function openExecutionHistory(key = '') {
  executionRecordKey.value = key
  showExecutionHistory.value = true
}
watch([reminderKey, () => props.active], () => { showExecutionHistory.value = false })
const dismissedCompactionCounts = reactive<Record<string, number>>({})
const showLongSessionReminder = computed(() => messages.value.length > 0 && compactionCount.value >= AI_COMPACTION_NEW_THREAD_AT && compactionCount.value > (dismissedCompactionCounts[reminderKey.value] || 0))
function continueLongSession() { dismissedCompactionCounts[reminderKey.value] = compactionCount.value }
const supportsImages = computed(() => activeProvider.value?.models.find(model => model.id === displayModelName.value)?.supportsImages === true)
const settingsPanelRef = ref<InstanceType<typeof AiSettingsPanel> | null>(null)
const sidebarRef = ref<HTMLElement | null>(null)
const chatViewRef = ref<InstanceType<typeof AiChatView> | null>(null)
const composerAreaRef = ref<HTMLElement | null>(null)
const composerInputRef = ref<HTMLTextAreaElement | null>(null)
const modelMenuId = useId()
const { messages, input, loading, threadSummaries, syncMessages, syncFromState,
  ensureInitialLoad, handleSendText, sendMessage, handleStop, onSettingsSaved,
} = useAiSidebarSession({
  chat, sessionId: () => props.sessionId, active: () => props.active,
  openGeneration: () => props.openGeneration, selectionRequest: () => props.selectionRequest,
  selectionConsumed: id => emit('selectionConsumed', id), canSend: () => canSend.value,
  sendBlocked: () => savingComposer.value || newConversationBusy.value || clearingConversation.value || !props.executionAvailable,
  canCompact: () => !loading.value && !savingComposer.value && !newConversationBusy.value && !clearingConversation.value && props.executionAvailable,
  compact: handleCompactContext, applySettings: () => settingsPanelRef.value?.applyExternal(settings.value),
  t: key => t(key),
})

let composerObserver: ResizeObserver | undefined
let composerLayoutRaf = 0
let composerOverlayInset = 0
let documentKeydownActive = false
let sidebarDisposed = false

function attachSidebarDomListeners() {
  if (!documentKeydownActive) {
    document.addEventListener('keydown', closePopoverOnEscape)
    documentKeydownActive = true
  }
  if (sidebarRef.value) composerObserver?.observe(sidebarRef.value)
  const body = sidebarRef.value?.querySelector('.ai-body')
  if (body) composerObserver?.observe(body)
  if (composerAreaRef.value) composerObserver?.observe(composerAreaRef.value)
}

function detachSidebarDomListeners() {
  composerObserver?.disconnect()
  if (documentKeydownActive) {
    document.removeEventListener('keydown', closePopoverOnEscape)
    documentKeydownActive = false
  }
}
function resizeComposer() {
  const el = composerInputRef.value
  const panel = sidebarRef.value
  if (!panel) return
  if (!el || !el.getClientRects().length) { updateComposerOverlayInset(); return }
  const lineHeight = parseFloat(getComputedStyle(el).lineHeight) || 19.5
  const form = el.closest('form')!
  const formStyle = getComputedStyle(form)
  const toolbarHeight = form.querySelector('.composer-actions')?.getBoundingClientRect().height || 30
  const statusHeight = panel.querySelector('.composer-context-warning')?.getBoundingClientRect().height || 0
  const filesHeight = form.querySelector('.composer-context-files')?.getBoundingClientRect().height || 0
  const imagesHeight = form.querySelector('.composer-images')?.getBoundingClientRect().height || 0
  const reminderHeight = form.querySelector('.composer-long-session')?.getBoundingClientRect().height || 0
  const chromeHeight = statusHeight + filesHeight + imagesHeight + reminderHeight + 4 + toolbarHeight + parseFloat(formStyle.paddingTop) + parseFloat(formStyle.paddingBottom) + parseFloat(formStyle.rowGap) + 2
  const maxHeight = Math.max(lineHeight * 2, Math.min(lineHeight * 8, panel.clientHeight * 0.3 - chromeHeight))
  el.style.height = '0px'
  el.style.height = `${Math.min(Math.max(el.scrollHeight, lineHeight * 2), maxHeight)}px`
  if (composerLayoutRaf) cancelAnimationFrame(composerLayoutRaf)
  composerLayoutRaf = requestAnimationFrame(() => {
    composerLayoutRaf = 0
    updateComposerOverlayInset()
  })
}

function updateComposerOverlayInset() {
  const panel = sidebarRef.value
  const area = composerAreaRef.value
  if (!panel || !area || !area.getClientRects().length) return
  const body = panel.querySelector('.ai-body')
  if (body?.getClientRects().length) {
    // The workspace toolbar can wrap onto two rows. Bound questions by the
    // actual chat viewport rather than a fixed header-height assumption.
    const available = panel.getBoundingClientRect().bottom - body.getBoundingClientRect().top - (parseFloat(getComputedStyle(area).bottom) || 0) - 8
    panel.style.setProperty('--ai-question-max-height', `${Math.max(0, Math.floor(available))}px`)
  }
  // Composer floats over the full-height chat scroller. Reserve its measured
  // height plus the visual bottom/gap so the latest message remains visible.
  const inset = Math.ceil(area.getBoundingClientRect().height + 20)
  if (inset === composerOverlayInset) return
  composerOverlayInset = inset
  panel.style.setProperty('--ai-composer-overlay-inset', `${inset}px`)
  chatViewRef.value?.handleViewportInsetChange()
}
function onComposerKeydown(event: KeyboardEvent) {
  if (event.key !== 'Enter' || event.isComposing || event.keyCode === 229 || event.shiftKey) return
  event.preventDefault()
  void sendMessage()
}
const composerModelLabel = computed(() => activeProvider.value?.models.find(m => m.id === displayModelName.value)?.displayName || displayModelName.value)
const permissionLabel = computed(() => t(`ai.permissionShort${settings.value.toolPermission === 'auto' ? 'Auto' : settings.value.toolPermission === 'readonly' ? 'Readonly' : 'Ask'}`))
const savingComposer = ref(false)
const conversationApi = computed(() => getSessionState(props.sessionId).openAiProtocol)
const providerApi = computed(() => activeProvider.value && activeProvider.value.protocol !== 'anthropic' ? activeProvider.value.protocol || 'openai' : undefined)
const conversationApiLabel = computed(() => providerApi.value ? t((conversationApi.value ?? providerApi.value) === 'openai-responses' ? 'ai.protocolResponses' : 'ai.protocolOpenai') : '')
const conversationApiBusy = computed(() => {
  const state = getSessionState(props.sessionId)
  return !state.activeThreadId || state.loading || state.persisting || state.threadChangePending || savingComposer.value
})

const {
  showSettings, showModelSwitcher, modelSwitcherButtonRef, modelSwitcherDropdownRef,
  modelSwitcherStyle, modelSwitcherGroups, switchModel, openSettingsPanel, closeSettingsPanel,
  openModelSwitcher, closeModelSwitcher, toggleModelSwitcher, onModelMenuKeydown,
} = useAiSidebarModelMenu({
  settings, loading: () => loading.value, saving: () => savingComposer.value, active: () => props.active,
  refreshSettings, replaceSettings, applyExternal: next => settingsPanelRef.value?.applyExternal(next),
  closeHistory: () => closeHistoryPanel(), t: key => t(key),
})

async function switchConversationApi(protocol: AiOpenAiProtocol | null) {
  if (!providerApi.value || conversationApiBusy.value) return
  closeModelSwitcher(true)
  if (protocol === (conversationApi.value ?? null)) return
  const sessionId = props.sessionId
  const threadId = getSessionState(sessionId).activeThreadId
  savingComposer.value = true
  try {
    await updateConversation(sessionId, threadId, { openAiProtocol: protocol })
  } finally {
    savingComposer.value = false
  }
}

const { handleRegenerate, handleRetry, handleEditResend, handleDeleteMessage } = useAiMessageActions({
  sessionId: () => props.sessionId, threadId: () => getSessionState(props.sessionId).activeThreadId,
  blocked: () => clearingConversation.value || !props.executionAvailable,
  loading, sessionLoading: id => getSessionState(id).loading, syncMessages,
  regenerate: regenerateMessage, retry: retryMessage, edit: editUserMessageAndResend, remove: deleteMessage,
  t: key => t(key),
})

const permissionOptions = computed(() => ['ask', 'auto', 'readonly'].map(value => ({ value, label: t(`ai.permission_${value}`), description: t(`ai.permissionDesc_${value}`) })))
async function savePermission(value: string) {
  if (loading.value || savingComposer.value) return
  savingComposer.value = true
  try {
    // Read the latest shared settings so another SSH panel's changes are preserved.
    const next = await window.LiteConnect.getAiSettings()
    next.toolPermission = value as AiToolPermissionMode
    await window.LiteConnect.setAiSettings(next)
    replaceSettings(await window.LiteConnect.getAiSettings())
  } catch (err: any) { ElMessage.warning(err?.message || t('ai.saveSettingsFailed')) }
  finally { savingComposer.value = false }
}
const {
  showHistory, historyArchived, savedHistory, historyQuery, historyItems, filteredHistoryItems, historyBusy, recentConversations,
  openHistoryPanel, closeHistoryPanel, handleSwitchConversation,
  handleDeleteConversation, handleRenameConversation, handleTogglePin, handleToggleArchive,
  handleClearAllHistory, formatHistoryTime,
} = useAiSidebarHistory({
  sessionId: () => props.sessionId,
  threadSummaries,
  activeThreadId: () => getSessionState(props.sessionId).activeThreadId,
  loading,
  recentVisible: () => props.active && !showSettings.value && !messages.value.length && getSessionState(props.sessionId).loaded,
  syncMessages,
  syncFromState,
  switchConversation,
  deleteConversation,
  changeArchive: (sessionId, threadId, archived, sync) => changeConversationHistory({ sessionId }, threadId, archived ? 'archive' : 'restore', sessionId, sync),
  historyChanged: () => emit('history-changed'),
  clearAllConversations,
  updateConversation,
  t: (key, params) => t(key, params ?? {}),
  closeModelSwitcher: () => { showModelSwitcher.value = false },
  closeSettings: closeSettingsPanel,
})
const {
  draftImages, imageBusy, imageDragOver,
  onImagePaste, onImageDragOver, onImageDrop, onImageDragLeave,
} = useAiComposerImages({
  sessionId: () => props.sessionId,
  draft: () => getSessionState(props.sessionId),
  loading: () => loading.value,
  supportsImages: () => supportsImages.value,
  blocked: () => showSettings.value || showHistory.value,
  containsTarget: target => target instanceof Node && !!sidebarRef.value?.contains(target),
  ensureLoaded: () => ensureInitialLoad(false),
  t: key => t(key),
})
watch([input, showSettings, showHistory, showLongSessionReminder, () => draftImages.value.length], () => { void nextTick(resizeComposer) })

const hasApiConfigured = computed(() => {
  const list = settings.value.providers || []
  return list.some((p) => (p.apiKey || '').trim().length > 0 && (p.baseUrl || '').trim().length > 0)
})

const toolGroups = computed(() => normalizeAiToolGroups([
  ...normalizeAiToolGroups(getSessionState(props.sessionId).toolGroups), ...aiToolGroupsFromHistory(messages.value),
]))
const toolContext = computed(() => props.workspaceTargets ? {
  system: workspaceToolSystemAddendum(props.workspaceTargets, t),
  schemaTokens: aiToolSchemaTokens(workspaceToolsForChat(toolGroups.value)),
} : undefined)
const workspaceJobIds = computed(() => props.workspaceTargets ? messages.value.flatMap(message => (message.toolRuns || []).flatMap(run => run.jobIds || [])) : undefined)
const workspaceJobTargets = computed(() => Object.fromEntries(messages.value.flatMap(message => (message.toolRuns || []).flatMap(run => (run.jobIds || []).map(id => [id, run.target || ''])))))
const targetSessionIds = computed(() => props.workspaceTargets?.map(target => target.sessionId).filter(Boolean) || [props.sessionId])
const { newConversationBusy, handleNewConversation } = useAiNewConversation({
  sessionId: () => props.sessionId, threadId: () => getSessionState(props.sessionId).activeThreadId,
  blocked: () => loading.value || clearingConversation.value || !!props.connectionBusy,
  sessionLoading: id => getSessionState(id).loading,
  targetSessionIds: () => targetSessionIds.value, jobIds: () => workspaceJobIds.value,
  start: startNewConversation, syncMessages, syncFromState,
  t: (key, params) => t(key, params ?? {}),
})
const { clearingConversation, handleClearConversation } = useAiClearConversation({
  sessionId: () => props.sessionId, threadId: () => getSessionState(props.sessionId).activeThreadId,
  blocked: () => loading.value || newConversationBusy.value || imageBusy.value || savingComposer.value || historyBusy.value || !!props.connectionBusy,
  hasMessages: () => messages.value.length > 0,
  targetSessionIds: () => targetSessionIds.value, jobIds: () => workspaceJobIds.value,
  clear: clearMessages, syncMessages,
  cleared: () => { syncFromState(); emit('conversation-cleared') }, t: key => t(key),
})
const canSend = computed(() => props.executionAvailable && (input.value.trim().length > 0 || draftImages.value.length > 0) && (!draftImages.value.length || supportsImages.value) && !imageBusy.value && !loading.value && !savingComposer.value && !newConversationBusy.value && !clearingConversation.value)

/** Tool calls awaiting user approval — confirmed from the bar above the composer. */
const stopping = computed(() => !!getSessionState(props.sessionId).stoppingRequestId)
const pendingApprovals = computed(() => {
  if (stopping.value) return []
  const runs: AiToolRun[] = []
  for (const message of messages.value) {
    if (!message.streaming) continue
    for (const run of message.toolRuns || []) {
      if (run.status === 'ask') runs.push(run)
    }
  }
  return runs
})
const pendingQuestions = computed(() => stopping.value ? [] : messages.value
  .filter(message => message.streaming)
  .flatMap(message => (message.toolRuns || []).filter(run => run.status === 'question')))

watch(() => props.openGeneration, () => {
  if (!pendingApprovals.value.length && !pendingQuestions.value.length) return
  closeSettingsPanel()
  closeHistoryPanel()
  closeModelSwitcher()
})

const currentThreadTitle = computed(() => {
  const active = threadSummaries.value.find((t) => t.active)
  const title = (active?.title || '').trim()
  return title || t('ai.newConversationTitle')
})

/** Titles are the raw first user message; the tooltip carries all of it. */
const currentThreadTitleTip = computed(() => threadTitleTooltip(currentThreadTitle.value))

const contextDroppedCount = computed(() => {
  if (loading.value || messages.value.some((m) => m.streaming)) return 0
  const checkpoint = getSessionState(props.sessionId).contextCheckpoint
  const conv = checkpoint
    ? projectAiHistoryForContext(messages.value, checkpoint, t)
    : flattenConversationForApi(messages.value)
  if (!conv.length) return 0
  return estimateSidebarAiRequest({
    translate: t,
    systemPrompt: settings.value.systemPrompt,
    messages: conv,
    toolContext: toolContext.value,
    toolGroups: toolGroups.value,
    toolPermission: settings.value.toolPermission,
    sessionId: props.sessionId,
    cwd: cwd.value,
    model: settings.value.activeModel || displayModelName.value,
    contextWindowTokens: activeContextWindowTokens.value,
  }).droppedCount
})

const contextModelConfig = computed(() => activeProvider.value?.models.find(model => model.id === displayModelName.value))
const contextPressure = computed(() => {
  const state = getSessionState(props.sessionId)
  if (loading.value && state.contextPressure) return state.contextPressure
  const projected = projectAiHistoryForContext(messages.value, state.contextCheckpoint, t)
  if (input.value.trim() || draftImages.value.length) projected.push({ role: 'user', content: input.value, images: draftImages.value })
  return estimateSidebarAiRequest({
    translate: t,
    ...contextModelConfig.value, model: displayModelName.value, contextWindowTokens: activeContextWindowTokens.value,
    systemPrompt: settings.value.systemPrompt, messages: projected,
    toolContext: toolContext.value, sessionId: props.sessionId, cwd: cwd.value,
    toolGroups: toolGroups.value, toolPermission: settings.value.toolPermission,
  }).pressure
})
const contextUsedTokens = computed(() => contextPressure.value.usedTokens)
const contextBudgetTokens = computed(() => contextPressure.value.windowTokens)

const contextRatio = computed(() => {
  const budget = contextBudgetTokens.value
  if (budget <= 0) return 0
  return Math.min(1, Math.max(0, contextUsedTokens.value / budget))
})

const contextTone = computed<'ok' | 'warn' | 'danger'>(() => {
  if (contextRatio.value >= 0.95) return 'danger'
  if (contextRatio.value >= 0.8) return 'warn'
  return 'ok'
})

/** Show the same next-request estimate the backend uses, including the draft. */
const showContextMeter = computed(() => props.workspace && contextRatio.value >= 0.7)

const contextMeterTitle = computed(() =>
  t('ai.contextUsage', {
    used: formatTokenCount(contextUsedTokens.value),
    budget: formatTokenCount(contextBudgetTokens.value),
  }),
)
const contextSourceLabel = computed(() => {
  const info = modelContextSource({
    ...contextModelConfig.value, id: displayModelName.value,
    contextWindowTokens: contextModelConfig.value?.contextWindowTokens ?? settings.value.contextWindowTokens,
  })
  return t(`ai.contextSource${info.source[0].toUpperCase()}${info.source.slice(1)}`, { tokens: info.tokens })
})

async function handleCompactContext() {
  if (loading.value || clearingConversation.value || savingComposer.value || newConversationBusy.value || !props.executionAvailable) return
  await compactContext(props.sessionId)
}

onMounted(() => {
  composerObserver = new ResizeObserver(resizeComposer)
  if (props.active) attachSidebarDomListeners()
  void nextTick(resizeComposer)
})

onActivated(() => {
  if (!props.active) return
  attachSidebarDomListeners()
  void nextTick(resizeComposer)
  void refreshSettings().catch(() => {})
})

onDeactivated(() => {
  showExecutionHistory.value = false
  showModelSwitcher.value = false
  detachSidebarDomListeners()
})

watch(
  () => props.active,
  (active) => {
    if (active) {
      attachSidebarDomListeners()
      void nextTick(resizeComposer)
      void refreshSettings().catch(() => {})
      return
    }
    showModelSwitcher.value = false
    detachSidebarDomListeners()
  },
)

onBeforeUnmount(() => {
  sidebarDisposed = true
  detachSidebarDomListeners()
  if (composerLayoutRaf) cancelAnimationFrame(composerLayoutRaf)
})

const conversationMenuItems = computed<AiConversationMenuItem[]>(() => [
  { id: 'new-current', icon: 'plus', label: t(props.workspaceTargets ? 'ai.workspace.newInScope' : 'ai.workspace.newOnCurrent'), disabled: loading.value || clearingConversation.value || newConversationBusy.value || props.connectionBusy },
  { id: 'new-scope', icon: 'server', label: t('ai.workspace.newScope'), disabled: loading.value || clearingConversation.value || newConversationBusy.value || props.connectionBusy },
  { id: 'history', icon: 'history', label: t('ai.history'), separator: true, disabled: clearingConversation.value },
  { id: 'settings', icon: 'settings', label: t('ai.settings'), disabled: clearingConversation.value },
  { id: 'disconnect', icon: 'unplug', label: t('ai.workspace.disconnectSsh'), danger: true, separator: true, disabled: clearingConversation.value || !props.disconnectAvailable || props.connectionBusy },
])
function selectConversationAction(action: string) {
  if (action === 'new-current') void handleNewConversation()
  else if (action === 'new-scope') requestOtherHostChat()
  else if (action === 'history') void openHistoryPanel()
  else if (action === 'settings') void openSettingsPanel()
  else if (action === 'disconnect' && props.disconnectAvailable && !props.connectionBusy) emit('disconnect-ssh')
}

function requestOtherHostChat() {
  emit('request-other-host-chat')
}

async function openSettingsCta() {
  await openSettingsPanel()
}

function closePopoverOnEscape(event: KeyboardEvent) {
  if (event.key !== 'Escape') return
  showModelSwitcher.value = false
  closeSettingsPanel()
  closeHistoryPanel()
}

async function confirmAiTerminalAction(action: 'fill' | 'run', code: string): Promise<string | null> {
  const text = normalizeTerminalText(code)
  if (!text.trim()) return null
  const copy = buildAiTerminalConfirmCopy(action, text)
  try {
    await appConfirm({
      title: copy.title,
      message: copy.message,
      detail: copy.detail,
      confirmText: copy.confirmText,
      cancelText: t('common.cancel'),
      danger: copy.danger,
      tone: copy.tone,
    })
  } catch {
    return null
  }
  return text
}

const terminalActionSessionId = computed(() => {
  if (!props.active) return undefined
  const id = !props.workspace && props.terminalSessionId === undefined ? props.sessionId : props.terminalSessionId
  return id && (!terminalRegistry || terminalRegistry.available(id)) ? id : undefined
})
let terminalActionRevision = 0
watch([terminalActionSessionId, reminderKey], () => { terminalActionRevision++ }, { flush: 'sync' })

async function writeCodeToTerminal(action: 'fill' | 'run', code: string) {
  const sessionId = terminalActionSessionId.value
  if (!sessionId) return
  const fillPayload = (text: string) => terminalFillPayload(text, terminalRegistry?.supportsBracketedPaste(sessionId) === true)
  if (action === 'fill' && !fillPayload(code)) {
    ElMessage.warning(t('ai.fillNeedsSafePaste'))
    return
  }
  const revision = terminalActionRevision
  const text = await confirmAiTerminalAction(action, code)
  if (!text || sidebarDisposed || revision !== terminalActionRevision) return
  const run = action === 'run'
  const payload = run ? (text.endsWith('\n') ? text : `${text}\n`) : fillPayload(text)
  if (!payload) {
    ElMessage.warning(t('ai.fillNeedsSafePaste'))
    return
  }
  try {
    window.LiteConnect.sshWrite(sessionId, payload)
    ElMessage.success(t(run ? 'ai.sentTerminal' : 'ai.filledTerminal'))
  } catch (err: any) {
    ElMessage.warning(err?.message || t(run ? 'ai.sendFailed' : 'ai.fillFailed'))
  }
}

</script>

<template>
  <div ref="sidebarRef" class="ai-sidebar" :class="{ 'is-workspace': workspace }" @dragover="onImageDragOver" @dragleave="onImageDragLeave" @drop="onImageDrop">
    <div v-show="!showSettings && !showHistory" class="ai-header">
      <slot name="header-leading" />
      <div class="ai-header-title-area">
        <div class="ai-title" :title="currentThreadTitleTip">{{ currentThreadTitle }}</div>
      </div>
      <div v-if="$slots['workspace-toolbar']" class="ai-header-context"><slot name="workspace-toolbar" /></div>
      <div class="ai-header-actions">
        <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm ai-execution-history-trigger" :title="t('ai.execution.title')" :aria-label="t('ai.execution.title')" aria-haspopup="dialog" @click="openExecutionHistory()"><AppIcon name="terminal-history" size="sm" /></button>
        <button v-if="workspace" type="button" class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-close workspace-clear-chat"
          :disabled="!messages.length || loading || clearingConversation || newConversationBusy || imageBusy || savingComposer || historyBusy || connectionBusy"
          :title="t('ai.clearConversationTitle')" :aria-label="t('ai.clearConversationTitle')" :aria-busy="clearingConversation"
          @click="handleClearConversation"><AppIcon name="delete" size="sm" /></button>
        <AiConversationMenu v-if="workspace" :items="conversationMenuItems" :active="active" @select="selectConversationAction" />
        <button
          v-else
          type="button"
          class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm"
          :disabled="loading || newConversationBusy"
          :title="t('ai.newConversationHint')"
          @click="handleNewConversation"
        >
          <AppIcon name="plus" size="sm" />
        </button>
        <button v-if="!workspace" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm" :class="{ active: showHistory }" @click="openHistoryPanel" :title="t('ai.history')">
          <AppIcon name="history" size="sm" />
        </button>
        <button v-if="!workspace" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm header-settings-action" :class="{ active: showSettings }" @click="openSettingsPanel" :title="t('ai.settings')">
          <AppIcon name="settings" size="sm" />
        </button>
        <button v-if="!workspace" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm ui-icon-btn-close" @click="emit('close')" :title="t('ai.closePanel')">
          <AppIcon name="close" size="sm" />
        </button>
      </div>
      <slot name="header-trailing" />
    </div>

    <AiExecutionHistory v-if="showExecutionHistory && active" :messages="messages" :initial-record-key="executionRecordKey" :fallback-target="workspaceTargets?.length === 1 ? workspaceTargets[0].name : undefined" @close="showExecutionHistory = false" />
    <div v-show="!showSettings && !showHistory" class="ai-body">
      <AiBackgroundTasks
        :key="taskFloatTarget ? sessionId : reminderKey"
        :thread-id="getSessionState(sessionId).activeThreadId"
        :active="taskFloatTarget ? taskFloatActive : active && !showSettings && !showHistory"
        :layout="taskFloatTarget ? 'ssh' : workspace ? 'workspace' : 'sidebar'"
        :teleport-target="taskFloatTarget"
        :session-id="sessionId"
        :targets="workspaceTargets"
        :job-ids="workspaceJobIds"
        :job-targets="workspaceJobTargets"
      />
      <AiChatView
        @view-execution="openExecutionHistory"
        @view-knowledge="openKnowledge"
        @undo-knowledge="undoKnowledge"
        :undone-knowledge-runs="undoneKnowledgeRuns"
        :undoing-knowledge-runs="undoingKnowledgeRuns"
        :conversation-key="reminderKey"
        :terminal-actions="!!terminalActionSessionId"
        :workspace-host-count="workspaceTargets?.length"
        :workspace-targets="workspaceTargets"
        ref="chatViewRef"
        :messages="messages"
        :has-api-configured="hasApiConfigured"
        :loading="loading"
        :stopping="stopping"
        :context-dropped-count="contextDroppedCount"
        @open-settings="openSettingsCta"
        @fill-code="writeCodeToTerminal('fill', $event)"
        @run-code="writeCodeToTerminal('run', $event)"
        @regenerate="handleRegenerate"
        @retry="handleRetry"
        @edit-resend="handleEditResend"
        @delete-message="handleDeleteMessage"
        @use-example="(text) => { input = text }"
      >
        <template #empty-extra>
          <AiRecentConversations :items="recentConversations" :disabled="historyBusy || loading || connectionBusy" @select="handleSwitchConversation" />
        </template>
      </AiChatView>
    </div>

    <AiToolApprovals v-if="!showSettings && !showHistory" :key="sessionId" :session-id="sessionId" :runs="pendingApprovals" />

    <div ref="composerAreaRef" v-show="!showSettings && !showHistory" class="composer-area" :class="{ 'has-question': pendingQuestions.length }">
    <AiUserQuestion v-for="run in pendingQuestions" :key="JSON.stringify([reminderKey, getSessionState(sessionId).activeRequestId, run.id, run.args])" :run="run" :draft="getQuestionDraft(sessionId, run)" :submit="answer => answerQuestion(sessionId, run.id, answer)" allow-stop @stop="handleStop" />
    <form v-show="!pendingQuestions.length" class="composer" :class="{ 'image-drag-over': imageDragOver }" @submit.prevent="sendMessage">
      <div v-if="showLongSessionReminder" class="composer-long-session" role="status">
        <p>{{ t('ai.longSessionReminder', { n: compactionCount }) }}</p>
        <div class="long-session-actions">
          <button type="button" class="ui-btn ui-btn-xs" :disabled="loading || imageBusy || newConversationBusy" @click="handleNewConversation">{{ t('ai.newConversationTitle') }}</button>
          <button type="button" class="ui-btn ui-btn-xs ui-btn-ghost" @click="continueLongSession">{{ t('ai.continueCurrentConversation') }}</button>
        </div>
      </div>
      <div class="composer-context-files">
        <div class="composer-context-strip">
          <AiKnowledge
            ref="knowledgeRef"
            :session-id="sessionId"
            :active="active"
            :busy="loading"
            :can-prompt="executionAvailable && hasApiConfigured && !loading && !savingComposer && !newConversationBusy && !clearingConversation"
            :has-messages="messages.length > 0"
            @trigger-prompt="triggerKnowledgePrompt"
          />
        </div>
      </div>
      <AiImageStrip v-if="draftImages.length" class="composer-images" :images="draftImages" removable :disabled="loading || imageBusy" @remove="draftImages.splice($event, 1)" />
      <span v-if="imageBusy" class="composer-context-warning" role="status">{{ t('ai.imageProcessing') }}</span>
      <span v-if="draftImages.length && !supportsImages" class="composer-context-warning danger" role="alert">{{ t('ai.imagesNotEnabled') }}</span>
      <textarea
        ref="composerInputRef"
        v-model="input"
        class="composer-input"
        :aria-label="t('ai.inputPlaceholder')"
        rows="2"
        :placeholder="t('ai.inputPlaceholder')"
        :title="t('ai.inputHint')"
        @keydown="onComposerKeydown"
        @paste="onImagePaste"
      />
      <div class="composer-actions">
        <div class="composer-actions-right">
          <div class="model-switcher-wrap">
            <button
              v-if="displayModelName"
              ref="modelSwitcherButtonRef"
              type="button"
              class="ui-btn ui-btn-ghost ui-btn-sm ai-model-switcher"
              :disabled="loading || savingComposer"
              :aria-expanded="showModelSwitcher"
              aria-haspopup="menu"
              :class="{ active: showModelSwitcher }"
              :aria-controls="showModelSwitcher ? modelMenuId : undefined"
              @click="toggleModelSwitcher"
              @keydown.down.prevent="openModelSwitcher('first')"
              @keydown.up.prevent="openModelSwitcher('last')"
              @keydown.esc.stop.prevent="closeModelSwitcher(true)"
              :title="[activeProvider?.name, displayModelName, conversationApiLabel].filter(Boolean).join(' · ')"
            >
              <span class="ai-model-switcher-name">{{ composerModelLabel }}</span>
              <AppIcon name="chevron-down" size="xs" />
            </button>
            <AiContextMeter
              v-if="workspace && displayModelName" :key="reminderKey"
              :pressure="contextPressure" :source-label="contextSourceLabel" :compaction-count="compactionCount"
              :can-compact="!loading && !savingComposer && !newConversationBusy && !!messages.length && props.executionAvailable"
              @compact="handleCompactContext"
            />
          </div>
          <div class="composer-permission-selector"><AiComposerSelector icon="shield" :title="t('ai.permissionTitle')" :label="permissionLabel" :value="settings.toolPermission || 'ask'" :options="permissionOptions" :active="active" :disabled="loading || savingComposer" @change="savePermission($event)" /></div>
          <button
            v-if="loading"
            type="button"
            class="stop-btn"
            :aria-label="t(stopping ? 'ai.stopping' : 'ai.stopGenerate')"
            :title="t(stopping ? 'ai.stopping' : 'ai.stopGenerate')"
            :disabled="stopping"
            @click="handleStop"
          >
            <AppIcon name="stop" size="sm" />
          </button>
          <button v-else type="submit" class="send-btn" :aria-label="t('ai.sendMessage')" :disabled="!canSend">
            <AppIcon name="send" size="sm" />
          </button>
        </div>
      </div>
      <span v-if="showContextMeter" class="composer-context-warning" :class="contextTone" :title="contextMeterTitle" role="status">{{ t('ai.contextPercent', { n: Math.round(contextRatio * 100) }) }}</span>
    </form>
    </div>

    <Teleport to="body">
      <div
        v-if="showModelSwitcher && modelSwitcherGroups.length > 0"
        ref="modelSwitcherDropdownRef"
        class="model-switcher-dropdown"
        :id="modelMenuId"
        role="menu"
        :aria-label="t('ai.manageModels')"
        :style="modelSwitcherStyle"
        @keydown="onModelMenuKeydown"
      >
        <div v-if="workspace" class="model-context-info">{{ contextMeterTitle }} · {{ Math.round(contextRatio * 100) }}%</div>
        <AiModelMenuItems
          :groups="modelSwitcherGroups" :provider-api="providerApi" :conversation-api="conversationApi"
          :api-busy="conversationApiBusy" @model="switchModel" @api="switchConversationApi"
        />
      </div>
      <div
        v-if="showModelSwitcher"
        class="model-switcher-overlay"
        @click="closeModelSwitcher(true)"
      ></div>
    </Teleport>

    <Teleport to="body" :disabled="!workspace">
      <div
        v-if="showSettings"
        :class="workspace ? 'ai-settings-modal-overlay' : 'ai-page ai-settings-page'"
        :role="workspace ? 'dialog' : 'region'"
        :aria-modal="workspace ? 'true' : undefined"
        :aria-label="t('ai.settings')"
        @click.self="workspace && (settingsPanelRef ? void settingsPanelRef.goBack() : closeSettingsPanel())"
        @keydown.esc.stop.prevent="workspace && (settingsPanelRef ? void settingsPanelRef.goBack() : closeSettingsPanel())"
      >
        <div :class="{ 'ai-settings-modal': workspace }">
          <AiSettingsPanel
            ref="settingsPanelRef"
            :model-value="settings"
            :layout="workspace ? 'modal' : 'panel'"
            @saved="onSettingsSaved"
            @close="closeSettingsPanel"
          />
        </div>
      </div>
    </Teleport>

    <section
      v-if="showHistory"
      class="ai-page ai-history-page"
      role="region"
      :aria-label="t('ai.history')"
    >
      <div class="ai-layer-header">
        <div class="ai-layer-heading">
          <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm" :aria-label="t('common.back')" @click="closeHistoryPanel"><AppIcon name="chevron-left" size="sm" /></button>
          <span class="ai-layer-title">{{ t('ai.history') }}</span>
          <span class="ai-layer-subtitle">{{ historyItems.length || '' }}</span>
        </div>
        <div class="ai-layer-actions">
          <button
            type="button"
            class="ui-btn ui-btn-xs ui-btn-ghost"
            v-if="savedHistory.length > 0"
            :disabled="historyBusy || loading"
            @click="handleClearAllHistory"
          >
            <AppIcon name="delete" size="sm" />
            {{ t('ai.clearAllHistory') }}
          </button>
          <button type="button" class="ui-icon-btn ui-icon-btn-ghost ui-icon-btn-sm ui-icon-btn-close" :title="t('ai.closeHistory')" @click="closeHistoryPanel">
            <AppIcon name="close" size="sm" />
          </button>
        </div>
      </div>
      <div class="ui-btn-group ai-history-tabs" role="group" :aria-label="t('ai.history')">
        <button type="button" class="ui-btn ui-btn-ghost ui-btn-xs" :aria-pressed="!historyArchived" @click="historyArchived = false">{{ t('ai.unarchivedHistory') }}</button>
        <button type="button" class="ui-btn ui-btn-ghost ui-btn-xs" :aria-pressed="historyArchived" @click="historyArchived = true">{{ t('ai.archivedHistory') }}</button>
      </div>
      <label v-if="historyItems.length" class="ai-history-search"><AppIcon name="search" size="sm" /><input v-model="historyQuery" :placeholder="t('ai.searchHistory')" :aria-label="t('ai.searchHistory')" /></label>
      <div v-if="!filteredHistoryItems.length" class="ai-history-empty"><AppIcon name="history" size="2xl" /><span>{{ t(historyItems.length ? 'ai.noMatchingHistory' : historyArchived ? 'ai.emptyArchivedHistory' : 'ai.emptyHistory') }}</span></div>
      <div v-else class="ai-history-list" :aria-busy="historyBusy">
        <div
          v-for="item in filteredHistoryItems"
          :key="item.id"
          class="ai-history-item"
          :class="{ active: item.active }"
        >
          <button
            type="button"
            class="ai-history-item-main"
            :disabled="historyBusy || loading || historyArchived"
            :title="item.tip || item.title"
            @click="handleSwitchConversation(item.id)"
          >
            <span class="ai-history-item-title"><AppIcon v-if="item.pinned" name="pin-fill" size="xs" />{{ item.title }}</span>
            <span v-if="item.match" class="ai-history-item-match">{{ item.match }}</span>
            <span v-if="item.active" class="ai-history-current"><AppIcon name="check" size="xs" />{{ t('common.current') }}</span>
            <span class="ai-history-item-meta">
              {{ t('ai.messageCount', { count: item.messageCount, time: formatHistoryTime(item.createdAt) }) }}
            </span>
          </button>
          <div class="ai-history-item-actions">
            <button v-if="!historyArchived" type="button" class="ui-icon-btn ui-icon-btn-sm ai-history-item-action" :title="t('ai.renameConversation')" :aria-label="t('ai.renameConversation')" @click="handleRenameConversation(item.id, item.customTitle || item.title, $event)"><AppIcon name="edit" size="xs" /></button>
            <button v-if="!historyArchived" type="button" class="ui-icon-btn ui-icon-btn-sm ai-history-item-action" :title="t(item.pinned ? 'ai.unpinConversation' : 'ai.pinConversation')" :aria-label="t(item.pinned ? 'ai.unpinConversation' : 'ai.pinConversation')" @click="handleTogglePin(item.id, item.pinned, $event)"><AppIcon :name="item.pinned ? 'pin-fill' : 'pin'" size="xs" /></button>
            <button type="button" class="ui-icon-btn ui-icon-btn-sm ai-history-item-action" :disabled="historyBusy || loading" :title="t(historyArchived ? 'ai.restoreConversation' : 'ai.archiveConversation')" :aria-label="t(historyArchived ? 'ai.restoreConversation' : 'ai.archiveConversation')" @click="handleToggleArchive(item.id)"><AppIcon :name="historyArchived ? 'refresh' : 'file-archive'" size="xs" /></button>
            <button type="button" class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-danger ai-history-item-action danger" :disabled="historyBusy || loading" :title="t('ai.deleteHistoryItem')" :aria-label="t('ai.deleteHistoryItem')" @click="handleDeleteConversation(item.id, $event)"><AppIcon name="delete" size="xs" /></button>
          </div>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped src="./AiSidebar.css"></style>
