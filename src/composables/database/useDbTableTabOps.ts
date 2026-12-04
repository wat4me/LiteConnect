import type { Ref } from 'vue'
import { ElMessage } from 'element-plus/es/components/message/index'
import type { DbSessionInfo } from '../../env.d'
import type { DbBrowseOptions, DbExportProgress, DbExportResult } from '@shared/types/database'
import type { DataTab, DbTableCriteria, WsTab } from '@/domain/database/types'
import { getCachedDbSettings } from '@/composables/database/useDbSettings'
import { appConfirm } from '@/composables/app/useAppDialog'
import { t } from '../../i18n'
import { parseDbError } from '@/utils/database/dbErrorUi'
import {
  canGoNextPage,
  isLiveRequest,
  maxPageFromBrowse,
  nextRequestGen,
  shouldClearLoading,
  type RequestGenMap,
} from './dbAsyncGuard'

export type DbTableTabOpsDeps = {
  tabs: Ref<WsTab[]>
  activeTabId: Ref<string | null>
  activeTab: Ref<WsTab | null>
  liveSessions: Ref<Record<string, DbSessionInfo>>
  getLiveSession: (connectionId: string | null | undefined) => DbSessionInfo | null
  focusConnection: (connectionId: string) => void
  newTabId: () => string
  dataLoadGen: RequestGenMap
  structureLoadGen: RequestGenMap
  metaLoadGen: RequestGenMap
  exportProgress: Ref<DbExportProgress | null>
}

export function useDbTableTabOps(deps: DbTableTabOpsDeps) {
  let exportInFlight = false
  const pendingViewChanges = new Set<string>()
  function findTableTab(connectionId: string, database: string, table: string) {
    return deps.tabs.value.find(
      (t): t is Extract<WsTab, { kind: 'data' }> =>
        t.kind === 'data'
        && t.connectionId === connectionId
        && t.database === database
        && t.table === table,
    )
  }

  function createTableTab(connectionId: string, database: string, table: string) {
    const id = deps.newTabId()
    deps.tabs.value.push({
      id,
      kind: 'data',
      connectionId,
      title: table,
      database,
      table,
      panel: 'data',
      page: 1,
      pageSize: getCachedDbSettings().pageSize,
      loading: false,
      error: '',
      result: null,
      sort: null,
      whereFilter: '',
      columnsMeta: [],
      pkColumns: [],
      dirty: {},
      selected: [],
      editCell: null,
      editDraft: '',
      editAsNull: false,
      inserting: null,
      saving: false,
      structureLoading: false,
      structureError: '',
      structureLoaded: false,
      indexes: [],
      createSql: '',
    })
    return id
  }

  function openDataTab(connectionId: string, database: string, table: string) {
    if (!deps.liveSessions.value[connectionId]) return
    deps.focusConnection(connectionId)
    const existing = findTableTab(connectionId, database, table)
    if (existing) {
      existing.panel = 'data'
      deps.activeTabId.value = existing.id
      if (!existing.result) void loadDataPage(existing.id)
      return
    }
    const id = createTableTab(connectionId, database, table)
    deps.activeTabId.value = id
    void loadDataPage(id)
    void loadDataMeta(id)
  }

  async function loadDataMeta(tabId: string) {
    const tab = deps.tabs.value.find((t) => t.id === tabId)
    const live = tab && tab.kind === 'data' ? deps.getLiveSession(tab.connectionId) : null
    if (!tab || tab.kind !== 'data' || !live) return
    const gen = nextRequestGen(deps.metaLoadGen, tabId)
    try {
      const cols = await window.LiteConnect.dbGetTableColumns(
        live.sessionId,
        tab.database,
        tab.table,
      )
      if (!isLiveRequest(deps.metaLoadGen, tabId, gen)) return
      const still = deps.tabs.value.find((t) => t.id === tabId)
      if (!still || still.kind !== 'data') return
      if (!deps.getLiveSession(still.connectionId)) return
      still.columnsMeta = cols
      still.pkColumns = cols.filter((c) => c.key === 'PRI').map((c) => c.name)
    } catch {
      if (!isLiveRequest(deps.metaLoadGen, tabId, gen)) return
      const still = deps.tabs.value.find((t) => t.id === tabId)
      if (!still || still.kind !== 'data') return
      still.columnsMeta = []
      still.pkColumns = []
    }
  }

  function openStructureTab(connectionId: string, database: string, table: string) {
    if (!deps.liveSessions.value[connectionId]) return
    deps.focusConnection(connectionId)
    let tab = findTableTab(connectionId, database, table)
    if (!tab) {
      const id = createTableTab(connectionId, database, table)
      tab = deps.tabs.value.find((t) => t.id === id) as typeof tab
      void loadDataMeta(id)
    }
    if (!tab || tab.kind !== 'data') return
    tab.panel = 'structure'
    deps.activeTabId.value = tab.id
    void loadStructure(tab.id)
  }

  function setTablePanel(panel: 'data' | 'structure') {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data') return
    tab.panel = panel
    if (panel === 'structure') {
      void loadStructure(tab.id)
    } else if (!tab.result) {
      void loadDataPage(tab.id)
    }
  }

  async function loadDataPage(tabId: string) {
    const tab = deps.tabs.value.find((t) => t.id === tabId)
    const live = tab && tab.kind === 'data' ? deps.getLiveSession(tab.connectionId) : null
    if (!tab || tab.kind !== 'data' || !live) return
    const gen = nextRequestGen(deps.dataLoadGen, tabId)
    const sessionId = live.sessionId
    const page = tab.page
    const pageSize = tab.pageSize
    const options = browseOptions(tab)
    tab.loading = true
    tab.error = ''
    tab.editCell = null
    tab.dirty = {}
    tab.selected = []
    tab.inserting = null
    try {
      const result = await window.LiteConnect.dbBrowseTable(
        sessionId,
        tab.database,
        tab.table,
        page,
        pageSize,
        options,
      )
      if (!isLiveRequest(deps.dataLoadGen, tabId, gen)) return
      // Tab may have been closed or connection dropped
      const still = deps.tabs.value.find((t) => t.id === tabId)
      if (!still || still.kind !== 'data') return
      if (!deps.getLiveSession(still.connectionId)) return
      still.result = result
    } catch (err: any) {
      if (!isLiveRequest(deps.dataLoadGen, tabId, gen)) return
      const still = deps.tabs.value.find((t) => t.id === tabId)
      if (!still || still.kind !== 'data') return
      if (!deps.getLiveSession(still.connectionId)) return
      still.error = err.message || t('database.msg.readFailed')
      still.result = null
    } finally {
      if (shouldClearLoading(deps.dataLoadGen, tabId, gen)) {
        const still = deps.tabs.value.find((t) => t.id === tabId)
        if (still && still.kind === 'data') still.loading = false
      }
    }
  }

  async function loadStructure(tabId: string) {
    const tab = deps.tabs.value.find((t) => t.id === tabId)
    const live = tab && tab.kind === 'data' ? deps.getLiveSession(tab.connectionId) : null
    if (!tab || tab.kind !== 'data' || !live) return
    const gen = nextRequestGen(deps.structureLoadGen, tabId)
    const sessionId = live.sessionId
    tab.structureLoading = true
    tab.structureError = ''
    try {
      const [columns, indexes, createSql] = await Promise.all([
        window.LiteConnect.dbGetTableColumns(sessionId, tab.database, tab.table),
        window.LiteConnect.dbGetTableIndexes(sessionId, tab.database, tab.table).catch(() => []),
        window.LiteConnect.dbGetCreateTable(sessionId, tab.database, tab.table),
      ])
      if (!isLiveRequest(deps.structureLoadGen, tabId, gen)) return
      const still = deps.tabs.value.find((t) => t.id === tabId)
      if (!still || still.kind !== 'data') return
      if (!deps.getLiveSession(still.connectionId)) return
      still.columnsMeta = columns
      still.pkColumns = columns.filter((c) => c.key === 'PRI').map((c) => c.name)
      still.indexes = indexes
      still.createSql = createSql
      still.structureLoaded = true
    } catch (err: any) {
      if (!isLiveRequest(deps.structureLoadGen, tabId, gen)) return
      const still = deps.tabs.value.find((t) => t.id === tabId)
      if (!still || still.kind !== 'data') return
      if (!deps.getLiveSession(still.connectionId)) return
      still.structureError = err.message || t('database.msg.readFailed')
    } finally {
      if (shouldClearLoading(deps.structureLoadGen, tabId, gen)) {
        const still = deps.tabs.value.find((t) => t.id === tabId)
        if (still && still.kind === 'data') still.structureLoading = false
      }
    }
  }

  function browseOptions(tab: DataTab): DbBrowseOptions | undefined {
    const options: DbBrowseOptions = {}
    if (tab.sort) {
      options.orderBy = tab.sort.col
      options.orderDir = tab.sort.dir
    }
    if (tab.whereFilter.trim()) options.where = tab.whereFilter.trim()
    // IPC requires plain data. The applied filters belong to reactive tab state.
    if (tab.columnFilters?.length) options.filters = tab.columnFilters.map((filter) => ({ ...filter }))
    return Object.keys(options).length ? options : undefined
  }

  async function changeDataView(tab: DataTab, change?: () => void) {
    if (tab.loading || tab.saving || pendingViewChanges.has(tab.id)) return
    const sessionId = deps.getLiveSession(tab.connectionId)?.sessionId
    if (!sessionId) return
    if (tab.editCell || tab.inserting || Object.keys(tab.dirty).length) {
      pendingViewChanges.add(tab.id)
      try {
        await appConfirm({
          title: t('database.data.closeDirtyTitle'),
          message: t('database.data.reloadDirtyMessage', { table: tab.table }),
          confirmText: t('database.data.reloadDirtyConfirm'),
          tone: 'warning',
          danger: true,
        })
      } catch {
        return
      } finally {
        pendingViewChanges.delete(tab.id)
      }
      if (deps.activeTab.value?.id !== tab.id || tab.loading || tab.saving
        || deps.getLiveSession(tab.connectionId)?.sessionId !== sessionId) return
    }
    change?.()
    await loadDataPage(tab.id)
  }

  function refreshDataPage() {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data') return
    return changeDataView(tab)
  }

  function applyTableCriteria(criteria: DbTableCriteria) {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data') return
    return changeDataView(tab, () => {
      tab.whereFilter = criteria.where.trim()
      tab.columnFilters = criteria.filters.map((filter) => ({ ...filter }))
      tab.page = 1
    })
  }

  async function exportTableAllCsv() {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data') {
      ElMessage.warning(t('database.msg.exportAllOnData'))
      return
    }
    await exportTableCsv(tab.connectionId, tab.database, tab.table, browseOptions(tab))
  }

  async function exportTableCsv(
    connectionId: string,
    database: string,
    table: string,
    options?: DbBrowseOptions,
  ) {
    const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')
    await runExport(connectionId, sessionId => window.LiteConnect.dbExportTable({
      sessionId,
      database,
      table,
      format: 'csv',
      options: options && Object.keys(options).length ? options : undefined,
      maxRows: 1_000_000,
      defaultFileName: `${table}-all-${stamp}.csv`,
    }))
  }

  async function exportDatabase(connectionId: string, database: string, format: 'csv' | 'sql') {
    await runExport(connectionId, sessionId => window.LiteConnect.dbExportDatabase({ sessionId, database, format }))
  }

  async function runExport(connectionId: string, request: (sessionId: string) => Promise<DbExportResult>) {
    if (exportInFlight) {
      ElMessage.info(t('database.msg.exportInProgress'))
      return
    }
    const live = deps.getLiveSession(connectionId)
    if (!live) {
      ElMessage.warning(t('database.msg.disconnected'))
      return
    }
    exportInFlight = true
    let unsub: (() => void) | null = null
    try {
      unsub = window.LiteConnect.onDbExportProgress((p) => {
        deps.exportProgress.value = p
      })
      const result = await request(live.sessionId)
      if (result.cancelled && !result.ok) {
        if (deps.exportProgress.value) ElMessage.info(t('database.msg.exportCancelled'))
        return
      }
      if (!result.ok) {
        ElMessage.error(result.error || t('database.msg.exportAllFailed'))
        return
      }
      if (result.tablesWritten !== undefined) {
        const message = { tables: result.tablesWritten, rows: result.rowsWritten, path: result.filePath }
        if (result.truncated) ElMessage.warning(t('database.msg.exportedDatabaseTruncated', message))
        else ElMessage.success(t('database.msg.exportedDatabase', message))
      } else if (result.truncated) {
        ElMessage.warning(t('database.msg.exportedRowsTruncated', { n: result.rowsWritten }))
      } else {
        ElMessage.success(t('database.msg.exportedRows', { n: result.rowsWritten }))
      }
    } catch (err: any) {
      ElMessage.error(parseDbError(err).summary || t('database.msg.exportAllFailed'))
    } finally {
      unsub?.()
      deps.exportProgress.value = null
      exportInFlight = false
    }
  }

  async function cancelTableExport() {
    const p = deps.exportProgress.value
    if (!p?.exportId) return
    try {
      await window.LiteConnect.dbCancelExport(p.exportId)
    } catch {}
  }

  function toggleDataSort(col: string) {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data') return
    return changeDataView(tab, () => {
      if (!tab.sort || tab.sort.col !== col) tab.sort = { col, dir: 'asc' }
      else if (tab.sort.dir === 'asc') tab.sort = { col, dir: 'desc' }
      else tab.sort = null
      tab.page = 1
    })
  }

  function changeDataPage(delta: number) {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data' || !tab.result) return
    if (delta > 0) {
      if (
        !canGoNextPage({
          page: tab.page,
          pageSize: tab.pageSize,
          total: tab.result.total,
          hasNext: tab.result.hasNext,
          totalMode: tab.result.totalMode,
        })
      ) {
        return
      }
    }
    const next = Math.max(1, tab.page + (delta > 0 ? 1 : delta))
    if (next === tab.page) return
    return changeDataView(tab, () => { tab.page = next })
  }

  function jumpDataPage(raw: string | number) {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data' || !tab.result) return
    const maxPage = maxPageFromBrowse({
      page: tab.page,
      pageSize: tab.pageSize,
      total: tab.result.total,
      hasNext: tab.result.hasNext,
      totalMode: tab.result.totalMode,
    })
    const n = Math.min(maxPage, Math.max(1, Math.floor(Number(raw)) || 1))
    if (n === tab.page) return
    return changeDataView(tab, () => { tab.page = n })
  }

  function changeDataPageSize(size: number) {
    const tab = deps.activeTab.value
    if (!tab || tab.kind !== 'data') return
    const next = Math.min(500, Math.max(10, Math.floor(size) || 100))
    if (next === tab.pageSize) return
    return changeDataView(tab, () => {
      tab.pageSize = next
      tab.page = 1
    })
  }

  return {
    openDataTab,
    openStructureTab,
    setTablePanel,
    loadDataPage,
    loadDataMeta,
    loadStructure,
    applyTableCriteria,
    refreshDataPage,
    exportTableAllCsv,
    exportTableCsv,
    exportDatabase,
    cancelTableExport,
    toggleDataSort,
    changeDataPage,
    jumpDataPage,
    changeDataPageSize,
  }
}
