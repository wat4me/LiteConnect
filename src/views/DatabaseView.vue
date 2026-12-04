<script setup lang="ts">
import { computed, defineAsyncComponent, h, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import AppIcon from '../components/icons/AppIcon.vue'
import DbNavTree from '../components/database/DbNavTree.vue'
import DbNavContextMenu from '../components/database/DbNavContextMenu.vue'
import DbConnectionDialog from '../components/database/DbConnectionDialog.vue'
import DbCreateDatabaseDialog from '../components/database/DbCreateDatabaseDialog.vue'
import DbDropStatusBar from '../components/database/DbDropStatusBar.vue'
import ToolbarDropdown from '../components/common/ToolbarDropdown.vue'
import { useI18n } from 'vue-i18n'
import { formatBytes } from '@shared/formatBytes'
import { useDbWorkspace } from '../composables/database/useDbWorkspace'
import { appConfirm } from '../composables/app/useAppDialog'
import type { DbScriptProgress } from '@shared/types/database'

const props = withDefaults(defineProps<{
  titlebarTarget?: HTMLElement | null
  toolbarVisible?: boolean
}>(), { toolbarVisible: true })

const { t } = useI18n()

// Query editing pulls in CodeMirror; table browsing has its own large UI tree.
// Load each workspace only when its tab is first opened.
const DbWorkspaceLoading = () => h('div', { class: 'bk-tab-empty' }, t('common.loading'))
const DbQueryTab = defineAsyncComponent({
  loader: () => import('../components/database/DbQueryTab.vue'),
  loadingComponent: DbWorkspaceLoading,
  delay: 100,
})
const DbTableWorkspace = defineAsyncComponent({
  loader: () => import('../components/database/DbTableWorkspace.vue'),
  loadingComponent: DbWorkspaceLoading,
  delay: 100,
})

const {
  dbRootRef,
  session,
  liveSessionCount,
  liveSessions,
  switchLiveConnection,
  engineLabel,
  openQueryTab,
  disconnectConnection,
  connections,
  loading,
  connectingId,
  isConnecting,
  selectedTableKey,
  isTreeLoading,
  isConnActive,
  isConnFocused,
  isConnExpanded,
  isDbExpanded,
  hasExpandedDatabases,
  collapseDatabases,
  databasesOf,
  tablesFor,
  treeDbKey,
  openCreate,
  toggleConnection,
  connect,
  openEdit,
  removeConnection,
  expandDatabase,
  reloadTables,
  onTableClick,
  onConnContext,
  onDbContext,
  onTableContext,
  tabs,
  activeTabId,
  tabBarTooltip,
  activateTab,
  connectionMetaOf,
  connectionNameOf,
  tabBarTitle,
  closeTab,
  activeTab,
  activeQueryTab,
  onQuerySqlChanged,
  isQueryDirty,
  renameQueryTab,
  setQueryReadOnly,
  setQueryExecOptions,
  displayedHistory,
  historyOnlyCurrent,
  historyStatusFilter,
  savedQueries,
  saveQuery,
  deleteSavedQuery,
  renameSavedQuery,
  applySavedQuery,
  getLiveSession,
  dialectOf,
  queryGetTables,
  queryEnsureTables,
  queryEnsureColumns,
  runQuerySql,
  explainQuerySql,
  retryActiveQuery,
  beginTransaction,
  commitTransaction,
  rollbackTransaction,
  cancelActiveQuery,
  onQueryChangeDatabase,
  clearQueryHistory,
  applyHistoryItem,
  copyActiveResult,
  exportActiveResultCsv,
  exportActiveResultJson,
  exportTableAllCsv,
  exportProgress,
  cancelTableExport,
  copyResultCell,
  toggleDataSort,
  applyTableCriteria,
  refreshDataPage,
  changeDataPage,
  jumpDataPage,
  changeDataPageSize,
  setTablePanel,
  startInsertRow,
  saveDirtyRows,
  discardDirty,
  deleteSelectedRows,
  toggleSelectRow,
  startEditCell,
  onEditCellKeydown,
  onEditCellBlur,
  setInsertCell,
  saveInsertRow,
  cancelInsertRow,
  loadStructure,
  footerStatus,
  navMenu,
  closeContextMenu,
  runMenuAction,
  dropPending,
  dropStatus,
  dismissDropStatus,
  createDbTarget,
  createDbCreating,
  executeCreateDatabase,
  closeCreateDatabaseDialog,
  showForm,
  form,
  editingId,
  saving,
  defaultQueryDatabaseOf,
  savingDefaultQueryDatabase,
  testing,
  testHint,
  closeForm,
  saveForm,
  testForm,
  sshConnections,
  groups,
  exportConnections,
  importConnections,
} = useDbWorkspace({ importSqlScript })

const narrowWorkspace = ref(false)
const navPreference = ref<boolean>()
const navVisible = computed(() => navPreference.value ?? (!session.value || !narrowWorkspace.value))
const showTabConnections = computed(() => new Set(tabs.value.map((tab) => tab.connectionId)).size > 1)
const onlineConnectionItems = computed(() => Object.values(liveSessions.value).map((live) => ({
  id: live.connectionId,
  label: `${live.connectionName} · ${engineLabel(live.engine)}`,
  title: connectionMetaOf(live.connectionId),
  icon: 'database' as const,
})))
let workspaceObserver: ResizeObserver | undefined

/** Query tab rename UI state (keyboard-accessible) */
const renamingTabId = ref<string | null>(null)
const renameDraft = ref('')
const scriptJobId = ref<string | null>(null)
const scriptPreparing = ref(false)
const scriptStatus = ref<{ state: DbScriptProgress['state']; text: string } | null>(null)
let stopScriptProgress: (() => void) | null = null
let pendingScriptProgress: DbScriptProgress | null = null

async function importSqlScript(target?: { connectionId: string; database: string }) {
  const live = target ? getLiveSession(target.connectionId) : session.value
  if (!live || scriptJobId.value || scriptPreparing.value) return
  const query = activeQueryTab.value
  const database = target?.database
    ?? ((query?.connectionId === live.connectionId ? query.database : '') || live.database || undefined)
  scriptPreparing.value = true
  try {
    const file = await window.LiteConnect.dbSelectSqlScript()
    if (!file) return
    await appConfirm({
      title: t('database.msg.importSqlTitle'),
      message: t('database.msg.importSqlConfirm', {
        name: file.name,
        size: formatBytes(file.size),
        connection: live.connectionName,
        database: database ?? t('database.msg.importSqlDefaultDatabase'),
      }),
      detail: t('database.msg.importSqlConfirmDetail'),
      confirmText: t('database.msg.importSqlRun'),
      danger: true,
      tone: 'danger',
    })
    const current = getLiveSession(live.connectionId)
    if (current?.sessionId !== live.sessionId || (!database && current.database)) {
      scriptStatus.value = { state: 'failed', text: t('database.query.retryTargetChanged') }
      return
    }
    const result = await window.LiteConnect.dbRunSqlScript(
      live.sessionId,
      file.token,
      database,
    )
    scriptJobId.value = result.jobId
    scriptStatus.value = { state: 'running', text: t('database.msg.importSqlRunning', { name: file.name }) }
    if (pendingScriptProgress?.jobId === result.jobId) updateScriptProgress(pendingScriptProgress)
  } catch (err: any) {
    if (err !== 'cancel') {
      scriptStatus.value = { state: 'failed', text: t('database.msg.importSqlFailed', { error: err?.message || err }) }
    }
  } finally {
    pendingScriptProgress = null
    scriptPreparing.value = false
  }
}

async function cancelSqlScript() {
  if (scriptJobId.value) await window.LiteConnect.dbCancelSqlScript(scriptJobId.value)
}

function updateScriptProgress(progress: DbScriptProgress) {
  if (progress.jobId !== scriptJobId.value) {
    if (scriptPreparing.value && !scriptJobId.value) pendingScriptProgress = progress
    return
  }
  const pct = progress.size ? Math.min(100, Math.round((progress.bytesRead / progress.size) * 100)) : 0
  let text = t('database.msg.importSqlProgress', {
    name: progress.name,
    pct,
    count: progress.statements,
  })
  if (progress.state === 'failed') {
    text += ` · ${t('database.msg.importSqlFailedDetail', {
      line: progress.line,
      error: progress.error || t('database.msg.importSqlUnknownError'),
    })}`
  } else if (progress.state === 'completed' || progress.state === 'cancelled') {
    text += progress.state === 'completed'
      ? ` · ${t('database.msg.importSqlDone')}`
      : ` · ${t('database.msg.importSqlCancelled')}`
  }
  if (progress.state !== 'running') scriptJobId.value = null
  scriptStatus.value = { state: progress.state, text }
}

onMounted(() => {
  stopScriptProgress = window.LiteConnect.onDbScriptProgress(updateScriptProgress)
  const root = dbRootRef.value
  if (root) {
    narrowWorkspace.value = root.clientWidth < 860
    workspaceObserver = new ResizeObserver(([entry]) => {
      narrowWorkspace.value = entry.contentRect.width < 860
    })
    workspaceObserver.observe(root)
  }
})

onBeforeUnmount(() => {
  stopScriptProgress?.()
  workspaceObserver?.disconnect()
})

let renameInputEl: HTMLInputElement | null = null
function setRenameInput(el: unknown) {
  renameInputEl = el as HTMLInputElement | null
}

function beginRenameQueryTab(tabId: string, currentTitle: string) {
  renamingTabId.value = tabId
  renameDraft.value = currentTitle
  void nextTick(() => {
    renameInputEl?.focus()
    renameInputEl?.select()
  })
}

function commitRenameQueryTab() {
  const id = renamingTabId.value
  if (!id) return
  renameQueryTab(id, renameDraft.value)
  renamingTabId.value = null
  renameDraft.value = ''
}

function cancelRenameQueryTab() {
  renamingTabId.value = null
  renameDraft.value = ''
}

function onQueryTabTitleKeydown(e: KeyboardEvent, tabId: string, title: string) {
  if (e.key === 'F2') {
    e.preventDefault()
    beginRenameQueryTab(tabId, title)
  }
}
</script>

<template>
  <div ref="dbRootRef" class="bk-root">
    <div class="bk-workspace">
      <Teleport :to="props.titlebarTarget" :disabled="!props.titlebarTarget">
        <div v-if="props.toolbarVisible" class="bk-topbar" :class="{ 'bk-topbar--titlebar': props.titlebarTarget }">
          <div class="bk-topbar-left">
            <button
              type="button"
              class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-ghost nav-toggle"
              :class="{ 'is-open': navVisible }"
              aria-controls="database-navigator"
              :aria-expanded="navVisible"
              :aria-label="t('database.navTitle')"
              :title="t('database.navTitle')"
              @click="navPreference = !navVisible"
            >
              <AppIcon name="split-left" size="sm" />
            </button>
            <h1>{{ t('database.title') }}</h1>
            <ToolbarDropdown
              v-if="liveSessionCount > 1"
              class="bk-connection-switcher"
              :label="session?.connectionName || t('database.nav.switchConnection')"
              :aria-label="t('database.nav.switchConnection')"
              :model-value="session?.connectionId || ''"
              :items="onlineConnectionItems"
              trigger-class="ui-btn-sm ui-btn-ghost"
              teleport
              @select="switchLiveConnection"
            />
            <span v-if="session" class="bk-engine-badge" :title="connectionMetaOf(session.connectionId)">
              <span class="bk-live-dot" aria-hidden="true" />
              {{ engineLabel(session.engine || 'mysql') }}
            </span>
          </div>
          <div class="bk-topbar-right">
            <button
              type="button"
              class="ui-btn ui-btn-ghost ui-btn-sm"
              v-if="session"
              :title="t('database.newQuery')"
              :aria-label="t('database.newQuery')"
              @click="openQueryTab()"
            >
              <AppIcon name="plus" size="sm" />
              <span class="btn-text">{{ t('database.newQuery') }}</span>
            </button>
            <button
              type="button"
              class="ui-btn ui-btn-ghost ui-btn-sm"
              v-if="session"
              :disabled="scriptPreparing || !!scriptJobId"
              :title="t('database.importSql')"
              :aria-label="t('database.importSql')"
              @click="importSqlScript()"
            >
              <AppIcon name="upload" size="sm" />
              <span class="btn-text">{{ t('database.importSql') }}</span>
            </button>
            <button
              v-if="scriptJobId"
              type="button"
              class="ui-btn ui-btn-sm ui-btn-danger"
              :title="t('database.cancelImport')"
              :aria-label="t('database.cancelImport')"
              @click="cancelSqlScript"
            >
              <AppIcon name="stop" size="sm" />
              <span class="btn-text">{{ t('database.cancelImport') }}</span>
            </button>
            <button
              v-if="session"
              type="button"
              class="ui-btn ui-btn-sm ui-btn-ghost"
              :title="t('database.disconnectCurrentTitle', { name: session.connectionName })"
              :aria-label="t('database.disconnectCurrent')"
              @click="disconnectConnection(session.connectionId)"
            >
              <AppIcon name="unplug" size="sm" />
              <span class="btn-text">{{ t('database.disconnectCurrent') }}</span>
            </button>
          </div>
        </div>
      </Teleport>
      <DbDropStatusBar v-if="dropStatus" :status="dropStatus" @dismiss="dismissDropStatus" />
      <div v-if="exportProgress" class="bk-script-status">
        <span role="status">
          {{ exportProgress.totalTables === undefined
            ? t('database.msg.exportingRows', { rows: exportProgress.rowsWritten })
            : t('database.msg.exportingDatabase', { done: exportProgress.tablesCompleted, total: exportProgress.totalTables, rows: exportProgress.rowsWritten }) }}
          <template v-if="exportProgress.currentTable"> · {{ exportProgress.currentTable }}</template>
        </span>
        <button type="button" class="ui-btn ui-btn-xs" :disabled="exportProgress.phase !== 'running'" @click="cancelTableExport">
          {{ t('common.cancel') }}
        </button>
      </div>
      <div v-if="scriptStatus" class="bk-script-status" :class="{ failed: scriptStatus.state === 'failed' }">
        <span role="status">{{ scriptStatus.text }}</span>
        <button
          v-if="scriptStatus.state !== 'running'"
          type="button"
          class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-ghost"
          :title="t('common.close')"
          :aria-label="t('common.close')"
          @click="scriptStatus = null"
        >
          <AppIcon name="close" size="xs" />
        </button>
      </div>

      <div class="bk-main">
        <DbNavTree
          v-show="navVisible"
          id="database-navigator"
          :connections="connections"
          :loading="loading"
          :connecting-id="connectingId"
          :is-connecting="isConnecting"
          :selected-table-key="selectedTableKey"
          :is-tree-loading="isTreeLoading"
          :is-conn-active="isConnActive"
          :is-conn-focused="isConnFocused"
          :is-conn-expanded="isConnExpanded"
          :is-db-expanded="isDbExpanded"
          :has-expanded-databases="hasExpandedDatabases"
          :databases-of="databasesOf"
          :tables-for="tablesFor"
          :tree-db-key="treeDbKey"
          @create="openCreate"
          @toggle-connection="toggleConnection"
          @connect="connect"
          @disconnect="disconnectConnection"
          @edit="openEdit"
          @remove="removeConnection"
          @export="exportConnections(false)"
          @import="importConnections"
          @expand-database="(id, db) => expandDatabase(id, db)"
          @collapse-databases="collapseDatabases"
          @reload-tables="reloadTables"
          @table-click="onTableClick"
          @conn-context="onConnContext"
          @db-context="onDbContext"
          @table-context="onTableContext"
        />

        <div class="bk-editor">
          <template v-if="!session">
            <div class="bk-tab-empty welcome">
              <span class="welcome-icon" aria-hidden="true"><AppIcon name="database" size="2xl" /></span>
              <template v-if="loading">
                <p class="welcome-desc" role="status">{{ t('common.loading') }}</p>
              </template>
              <template v-else-if="connections.length">
                <h2 class="welcome-title">{{ t('database.welcomeTitle') }}</h2>
                <p class="welcome-desc">{{ t('database.welcomeDesc') }}</p>
                <button v-if="!navVisible" type="button" class="ui-btn ui-btn-primary" @click="navPreference = true">
                  {{ t('database.navTitle') }}
                </button>
              </template>
              <template v-else>
                <h2 class="welcome-title">{{ t('database.emptyTitle') }}</h2>
                <p class="welcome-desc">{{ t('database.emptyDescription') }}</p>
                <button type="button" class="ui-btn ui-btn-primary" @click="openCreate">
                  <AppIcon name="plus" size="sm" />
                  {{ t('database.newConnection') }}
                </button>
              </template>
            </div>
          </template>
          <template v-else>
            <div class="bk-tabs" role="tablist">
              <div
                v-for="tab in tabs"
                :key="tab.id"
                class="bk-tab"
                :class="{ active: tab.id === activeTabId, renaming: renamingTabId === tab.id }"
                role="tab"
                :aria-selected="tab.id === activeTabId"
                :tabindex="tab.id === activeTabId ? 0 : -1"
                :title="
                  tab.kind === 'query'
                    ? `${tabBarTooltip(tab)} · ${t('database.query.renameHint')}`
                    : tabBarTooltip(tab)
                "
                @click="activateTab(tab.id)"
                @keydown="tab.kind === 'query' ? onQueryTabTitleKeydown($event, tab.id, tab.title) : undefined"
              >
                <AppIcon class="bk-tab-kind" :name="tab.kind === 'query' ? 'sql' : 'table'" size="sm" aria-hidden="true" />
                <template v-if="tab.kind === 'query' && renamingTabId === tab.id">
                  <input
                    :ref="setRenameInput"
                    v-model="renameDraft"
                    class="bk-tab-rename-input"
                    type="text"
                    :aria-label="t('database.query.renameTitle')"
                    :placeholder="t('database.query.renamePlaceholder')"
                    maxlength="120"
                    @click.stop
                    @keydown.enter.prevent="commitRenameQueryTab"
                    @keydown.escape.prevent="cancelRenameQueryTab"
                    @blur="commitRenameQueryTab"
                  />
                </template>
                <span
                  v-else
                  class="bk-tab-title"
                  @dblclick.stop="
                    tab.kind === 'query' ? beginRenameQueryTab(tab.id, tab.title) : undefined
                  "
                >{{ tabBarTitle(tab) }}</span>
                <span v-if="showTabConnections" class="bk-tab-conn" :title="connectionMetaOf(tab.connectionId)">
                  {{ connectionNameOf(tab.connectionId) }}
                </span>
                <span
                  v-if="tab.kind === 'query' && tab.inTransaction"
                  class="bk-tab-tx"
                  :title="t('database.tx.inTransaction')"
                >TX</span>
                <span
                  v-else-if="tab.kind === 'query' && isQueryDirty(tab)"
                  class="bk-tab-dirty"
                  :title="t('database.query.unsaved')"
                  aria-hidden="true"
                >•</span>
                <button
                  type="button"
                  class="ui-icon-btn ui-icon-btn-sm ui-icon-btn-close bk-tab-x"
                  :title="t('common.close')"
                  :aria-label="t('common.close')"
                  @click.stop="closeTab(tab.id)"
                ><AppIcon name="close" size="xs" /></button>
              </div>
              <button type="button" class="ui-icon-btn ui-icon-btn-sm bk-tab add" :title="t('database.newQuery')" :aria-label="t('database.newQuery')" @click="openQueryTab()">
                <AppIcon name="plus" size="sm" />
              </button>
            </div>

            <div v-if="!activeTab" class="bk-tab-empty">
              {{ t('database.emptyTabs') }}
            </div>

            <DbQueryTab
              v-else-if="activeQueryTab"
              :tab="activeQueryTab"
              :connection-name="connectionNameOf(activeQueryTab.connectionId)"
              :connection-name-of="connectionNameOf"
              :connection-meta="connectionMetaOf(activeQueryTab.connectionId)"
              :databases="databasesOf(activeQueryTab.connectionId)"
              :saved-queries="savedQueries"
              :history="displayedHistory"
              :history-only-current="historyOnlyCurrent"
              :history-status-filter="historyStatusFilter"
              :session-alive="!!getLiveSession(activeQueryTab.connectionId)"
              :dialect="dialectOf(activeQueryTab.connectionId)"
              :get-tables="queryGetTables"
              :ensure-tables="queryEnsureTables"
              :ensure-columns="queryEnsureColumns"
              @run="(sql, scope) => runQuerySql(sql, scope)"
              @explain="explainQuerySql"
              @cancel="cancelActiveQuery"
              @begin-tx="beginTransaction"
              @commit-tx="commitTransaction"
              @rollback-tx="rollbackTransaction"
              @retry="retryActiveQuery"
              @change-database="onQueryChangeDatabase"
              @copy-result="copyActiveResult"
              @export-csv="exportActiveResultCsv"
              @export-json="exportActiveResultJson"
              @copy-cell="copyResultCell"
              @sql-changed="onQuerySqlChanged(activeQueryTab.id)"
              @update:read-only="setQueryReadOnly(activeQueryTab.id, $event)"
              @update:exec-options="setQueryExecOptions(activeQueryTab.id, $event)"
              @update:history-only-current="historyOnlyCurrent = $event"
              @update:history-status-filter="historyStatusFilter = $event"
              @clear-history="clearQueryHistory"
              @apply-history="applyHistoryItem"
              @save-query="saveQuery"
              @delete-saved-query="deleteSavedQuery"
              @rename-saved-query="renameSavedQuery"
              @apply-saved-query="applySavedQuery"
            />

            <DbTableWorkspace
              v-else-if="activeTab.kind === 'data'"
              :tab="activeTab"
              :connection-name="connectionNameOf(activeTab.connectionId)"
              :connection-meta="connectionMetaOf(activeTab.connectionId)"
              @set-panel="setTablePanel"
              @sort="toggleDataSort"
              @page-delta="changeDataPage"
              @jump-page="jumpDataPage"
              @page-size="changeDataPageSize"
              @refresh="refreshDataPage"
              @refresh-structure="loadStructure(activeTab.id)"
              @start-insert="startInsertRow"
              @save-dirty="saveDirtyRows"
              @discard-dirty="discardDirty"
              @delete-selected="deleteSelectedRows"
              @copy-result="copyActiveResult"
              @export-csv="exportActiveResultCsv"
              @export-json="exportActiveResultJson"
              @export-all="exportTableAllCsv"
              @apply-criteria="applyTableCriteria"
              @toggle-select="toggleSelectRow"
              @start-edit="startEditCell"
              @edit-keydown="onEditCellKeydown"
              @edit-blur="onEditCellBlur"
              @set-insert-cell="setInsertCell"
              @save-insert="saveInsertRow"
              @cancel-insert="cancelInsertRow"
            />
          </template>
        </div>
      </div>

      <footer v-if="liveSessionCount" class="bk-statusbar" :title="footerStatus">{{ footerStatus }}</footer>
    </div>

    <DbNavContextMenu
      v-if="navMenu"
      :menu="navMenu"
      :is-conn-active="isConnActive"
      :script-busy="scriptPreparing || !!scriptJobId"
      :export-busy="!!exportProgress"
      :drop-busy="dropPending"
      :default-query-database-of="defaultQueryDatabaseOf"
      :default-query-database-busy="savingDefaultQueryDatabase"
      :engine-of="dialectOf"
      @dismiss="closeContextMenu"
      @action="runMenuAction"
    />

    <DbConnectionDialog
      v-if="showForm"
      v-model="form"
      :editing="!!editingId"
      :saving="saving"
      :testing="testing"
      :test-hint="testHint"
      :ssh-connections="sshConnections"
      :groups="groups"
      @close="closeForm"
      @save="saveForm"
      @test="testForm"
    />

    <DbCreateDatabaseDialog
      :visible="!!createDbTarget"
      :creating="createDbCreating"
      :engine="createDbTarget?.engine || 'mysql'"
      :connection-name="createDbTarget?.connectionName || ''"
      @close="closeCreateDatabaseDialog"
      @create="executeCreateDatabase"
    />
  </div>
</template>

<style scoped>
.bk-root {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
  color: var(--text-primary);
  /* Chrome stays on the UI stack (12px tabs / 11px compact controls).
   * Editor, grids, DDL and SQL errors opt into --db-font-size / --db-font-family. */
  font-family: var(--font-sans);
  --font-mono: var(--db-font-family, 'Cascadia Code', 'Fira Code', Consolas, monospace);
  container-type: inline-size;
}

.bk-tab-empty.welcome {
  flex-direction: column;
  gap: 12px;
  padding: 20px;
  color: var(--text-secondary);
}

.welcome-title {
  margin: 8px 0 0;
  font-size: calc(21px * var(--ui-font-scale));
  font-weight: 650;
  text-align: center;
  color: var(--text-primary);
}

.welcome-desc {
  margin: 0 0 8px;
  font-size: var(--font-ui);
  max-width: 320px;
  text-align: center;
  line-height: 1.45;
}

.welcome-icon {
  display: grid;
  place-items: center;
  width: 54px;
  height: 54px;
  border: 1px solid color-mix(in srgb, var(--accent) 23%, var(--border-color));
  border-radius: 14px;
  background: var(--accent-bg);
  color: var(--accent);
}

.bk-engine-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border-inline-start: 1px solid var(--border-color);
  padding-inline-start: 10px;
  color: var(--text-secondary);
  font-size: var(--font-ui-sm);
  white-space: nowrap;
}

.bk-live-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--success);
}

.bk-connection-switcher {
  flex: 0 1 auto;
  max-width: min(200px, 32cqi);
}

.bk-connection-switcher + .bk-engine-badge {
  padding-inline-start: 0;
  border-inline-start: 0;
}

.bk-workspace {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.bk-topbar {
  height: 44px;
  min-height: 44px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 0 10px;
  border-bottom: 1px solid var(--border-color);
  background: var(--bg-secondary);
  flex-wrap: nowrap;
  min-width: 0;
}

.bk-topbar--titlebar {
  height: 100%;
  min-height: 0;
  gap: 24px;
  padding: 0;
  border: 0;
  background: transparent;
}

.bk-topbar--titlebar button,
.bk-topbar--titlebar .bk-connection-switcher {
  -webkit-app-region: no-drag;
}

.bk-topbar--titlebar button,
.bk-topbar--titlebar :deep(.dropdown-trigger) {
  max-height: 32px;
}

.bk-topbar-left,
.bk-topbar-right {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: nowrap;
}

.bk-topbar-right {
  flex-shrink: 0;
}

.bk-topbar-right .ui-btn-sm {
  flex-shrink: 0;
}

.bk-topbar h1 {
  margin: 0;
  font-size: var(--font-section);
  font-weight: 650;
  white-space: nowrap;
}

.nav-toggle.is-open {
  color: var(--accent);
  background: var(--accent-bg);
}

@container (max-width: 690px) {
  .bk-connection-switcher + .bk-engine-badge {
    display: none;
  }

  .bk-topbar-right .btn-text {
    display: none;
  }

  .bk-topbar-right .ui-btn-sm {
    padding: 0 8px;
  }
}

.bk-script-status {
  min-height: 24px;
  padding: 4px 12px;
  display: flex;
  align-items: center;
  gap: 8px;
  justify-content: space-between;
  overflow-wrap: anywhere;
  max-height: 25%;
  overflow: auto;
  border-bottom: 1px solid var(--border-color);
  background: var(--accent-bg);
  color: var(--text-secondary);
  font-size: var(--font-caption);
}

.bk-script-status.failed {
  background: color-mix(in srgb, var(--danger) 7%, var(--bg-primary));
  color: var(--text-primary);
}

.bk-main {
  flex: 1;
  min-height: 0;
  display: flex;
}

.bk-editor {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
}

.bk-tabs {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  padding: 4px 8px 0;
  background: var(--bg-secondary);
  border-bottom: 1px solid var(--border-color);
  overflow-x: auto;
  flex-shrink: 0;
}

.bk-tab:not(.add) {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: 0 0 auto;
  max-width: 232px;
  height: 32px;
  padding: 0 10px;
  border: 1px solid transparent;
  border-bottom: none;
  border-radius: 6px 6px 0 0;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--font-ui-sm);
  font-weight: 600;
  cursor: pointer;
}

.bk-tab:not(.add):hover {
  color: var(--text-primary);
  background: var(--tab-hover-surface);
}

.bk-tab.active:not(.add) {
  background: var(--bg-primary);
  color: var(--text-primary);
  border-color: var(--border-color);
}

.bk-tab.add {
  align-self: center;
  margin-left: 2px;
}

.bk-tab-kind {
  color: var(--text-secondary);
  flex-shrink: 0;
}

.bk-tab.active .bk-tab-kind {
  color: var(--accent);
}

.bk-tab-conn {
  flex-shrink: 0;
  max-width: 88px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--font-caption);
  font-weight: 600;
  color: var(--text-secondary);
  padding: 0 2px;
}

.bk-tab.active .bk-tab-conn {
  color: var(--text-primary);
}

.bk-tab-title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-width: 0;
}

.bk-tab-rename-input {
  min-width: 72px;
  max-width: 160px;
  height: 22px;
  padding: 0 6px;
  border: 1px solid var(--accent);
  border-radius: 4px;
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--font-ui-sm);
  outline: none;
  box-shadow: 0 0 0 2px var(--accent-bg);
}

.bk-tab.renaming {
  cursor: default;
}

.bk-tab-tx {
  flex-shrink: 0;
  font-size: 9px;
  font-weight: 800;
  letter-spacing: 0.04em;
  padding: 1px 5px;
  border-radius: 4px;
  border: 1px solid var(--warning);
  color: var(--warning);
  background: color-mix(in srgb, var(--warning) 14%, transparent);
}

.bk-tab-dirty {
  flex-shrink: 0;
  color: var(--warning);
  font-weight: 800;
  font-size: var(--font-section);
  line-height: 1;
  opacity: 0.9;
}

.bk-tab-x {
  width: 18px;
  height: 18px;
}

.bk-tab-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-secondary);
}

.bk-statusbar {
  height: 24px;
  min-height: 24px;
  padding: 0 12px;
  line-height: 23px;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
  border-top: 1px solid var(--border-color);
  background: var(--bg-secondary);
  font-size: var(--font-caption);
  color: var(--text-secondary);
  font-family: var(--font-mono, 'Cascadia Code', 'Fira Code', Consolas, monospace);
}
</style>
