import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useDbSettings } from '@/composables/database/useDbSettings'
import type { DbConnection, DbSessionInfo } from '../../env.d'
import type { DbDropTarget } from '@shared/types/database'
import { useDbConnections } from './useDbConnections'
import { useDbNavTree } from './useDbNavTree'
import { useDbTabs } from './useDbTabs'
import { useDbDataEdit } from './useDbDataEdit'
import { useDbNavMenu } from './useDbNavMenu'
import { useTitlebarConnection } from '@/composables/app/useTitlebarConnection'

export function useDbWorkspace(options: {
  importSqlScript: (target: { connectionId: string; database: string }) => Promise<void>
}) {
  const dbRootRef = ref<HTMLElement | null>(null)
  useDbSettings(() => dbRootRef.value)
  const { setDbConnectionLabel } = useTitlebarConnection()

  // Late-bound module refs so connection hooks can call nav/tabs cleanup.
  let nav!: ReturnType<typeof useDbNavTree>
  let tabsApi!: ReturnType<typeof useDbTabs>
  let refreshHistory: () => void = () => {}
  const lastTabByConnection = new Map<string, string>()

  const connectionsApi = useDbConnections({
    onConnectExisting: async (conn: DbConnection) => {
      nav.expandConn(conn.id)
      void refreshHistory()
      // Restore drafts only after connection is live — never creates a background session
      await tabsApi.restoreDraftsForConnection(conn.id)
      if (!tabsApi.hasQueryTabFor(conn.id)) {
        await tabsApi.openQueryTab(undefined, undefined, conn.id)
      }
    },
    onConnectNew: async (conn: DbConnection, info: DbSessionInfo) => {
      nav.initDatabasesFor(conn.id)
      nav.expandConn(conn.id)
      await nav.refreshDatabases(conn.id)
      void refreshHistory()
      await tabsApi.restoreDraftsForConnection(conn.id)
      if (!tabsApi.hasQueryTabFor(conn.id)) {
        await tabsApi.openQueryTab(undefined, undefined, conn.id)
      }
      if (info.database) await nav.expandDatabase(conn.id, info.database, true)
    },
    onConnectFailed: (conn: DbConnection) => {
      nav.collapseConn(conn.id)
    },
    cleanupAfterDisconnect: (connectionId: string) => {
      lastTabByConnection.delete(connectionId)
      tabsApi.clearTabsForConnection(connectionId)
      nav.clearConnectionTree(connectionId)
    },
    onActiveFallback: (otherId: string | null) => {
      if (otherId) nav.expandConn(otherId)
    },
    afterDisconnect: () => {
      void refreshHistory()
    },
  })

  nav = useDbNavTree({
    getLiveSession: connectionsApi.getLiveSession,
    patchLiveSession: connectionsApi.patchLiveSession,
    focusConnection: connectionsApi.focusConnection,
    connect: connectionsApi.connect,
    isConnActive: connectionsApi.isConnActive,
  })

  const refreshDatabases = (connectionId?: string) =>
    nav.refreshDatabases(connectionId, connectionsApi.activeConnectionId.value)

  tabsApi = useDbTabs({
    liveSessions: connectionsApi.liveSessions,
    activeConnectionId: connectionsApi.activeConnectionId,
    session: connectionsApi.session,
    connections: connectionsApi.connections,
    liveSessionCount: connectionsApi.liveSessionCount,
    getLiveSession: connectionsApi.getLiveSession,
    focusConnection: connectionsApi.focusConnection,
    patchLiveSession: connectionsApi.patchLiveSession,
    dialectOf: connectionsApi.dialectOf,
    ensureTablesForDb: nav.ensureTablesForDb,
    ensureColumns: nav.ensureColumns,
    tablesOf: nav.tablesOf,
    databasesOf: nav.databasesOf,
    refreshDatabases,
  })

  watch(tabsApi.activeTab, (tab) => {
    if (tab) lastTabByConnection.set(tab.connectionId, tab.id)
  }, { flush: 'sync' })

  function switchLiveConnection(connectionId: string) {
    if (!connectionsApi.isConnActive(connectionId)) return
    nav.expandConn(connectionId)
    const rememberedId = lastTabByConnection.get(connectionId)
    const tabs = tabsApi.tabs.value
    const target = tabs.find((tab) => tab.id === rememberedId)
      ?? tabs.filter((tab) => tab.connectionId === connectionId).at(-1)
    if (target) tabsApi.activateTab(target.id)
    else void tabsApi.openQueryTab(undefined, undefined, connectionId)
  }

  refreshHistory = () => {
    void tabsApi.refreshQueryHistory()
  }

  const dataEdit = useDbDataEdit({
    activeTab: tabsApi.activeTab,
    getLiveSession: connectionsApi.getLiveSession,
    dialectOf: connectionsApi.dialectOf,
    loadDataPage: tabsApi.loadDataPage,
  })

  async function disconnectConnectionSafe(connectionId?: string) {
    const connId = connectionId || connectionsApi.activeConnectionId.value
    if (!connId) return
    if (!(await tabsApi.confirmDisconnectIfNeeded(connId))) return
    await connectionsApi.disconnectConnection(connId)
  }

  async function removeConnectionSafe(conn: DbConnection) {
    await connectionsApi.removeConnection(conn)
    // Permanent delete: drop drafts so they never attach to another connection
    tabsApi.pruneDraftsForConnection(conn.id)
  }

  function targetTabs(connectionId: string, database: string, table?: string) {
    return tabsApi.tabs.value.filter((tab) => tab.connectionId === connectionId && tab.database === database
      && (table === undefined || ('table' in tab && tab.table === table)))
  }

  function canDrop(connectionId: string, database: string, table?: string) {
    return !targetTabs(connectionId, database, table).some((tab) => {
      if (tab.kind === 'data') {
        return tab.saving || tab.loading || tab.structureLoading || !!tab.inserting
          || !!tab.editCell || Object.keys(tab.dirty).length > 0
      }
      return tab.loading || (tab.kind === 'query' && tab.inTransaction)
    })
  }

  async function onDrop(live: DbSessionInfo, target: DbDropTarget, nextDatabase: string | null, table?: string) {
    const { connectionId, sessionId } = live
    const current = connectionsApi.getLiveSession(connectionId)
    if (current?.sessionId !== sessionId) return
    nav.forgetDroppedObject(connectionId, target.database, table)
    if (target.kind === 'database' && current.database === target.database) {
      connectionsApi.patchLiveSession(connectionId, { database: nextDatabase })
    }
    for (const tab of targetTabs(connectionId, target.database, table)) {
      if (tab.kind === 'query') continue
      if (!canDrop(connectionId, target.database, tab.table)) continue
      await tabsApi.closeTab(tab.id)
    }
    if (target.kind === 'database') {
      await Promise.all([refreshDatabases(connectionId), connectionsApi.loadConnections()])
    }
  }

  const menu = useDbNavMenu({
    connect: connectionsApi.connect,
    disconnectConnection: disconnectConnectionSafe,
    openEdit: connectionsApi.openEdit,
    openDuplicate: connectionsApi.openDuplicate,
    removeConnection: removeConnectionSafe,
    focusConnection: connectionsApi.focusConnection,
    refreshDatabases,
    expandDatabase: nav.expandDatabase,
    openQueryTab: tabsApi.openQueryTab,
    openDataTab: tabsApi.openDataTab,
    openStructureTab: tabsApi.openStructureTab,
    dialectOf: connectionsApi.dialectOf,
    getLiveSession: connectionsApi.getLiveSession,
    getConnectionName: tabsApi.connectionNameOf,
    clearsSavedDefault: (live, database) => {
      const saved = connectionsApi.connections.value.find((conn) =>
        conn.id === live.connectionId && conn.updatedAt === live.profileUpdatedAt)
      return !!saved && (saved.defaultQueryDatabase === database || (saved.engine !== 'oracle' && saved.database === database))
    },
    setDefaultQueryDatabase: connectionsApi.setDefaultQueryDatabase,
    exportTableCsv: tabsApi.exportTableCsv,
    exportDatabase: tabsApi.exportDatabase,
    importSqlScript: options.importSqlScript,
    canDrop,
    onDrop,
  })

  watch(
    connectionsApi.session,
    (s) => {
      if (!s) {
        setDbConnectionLabel('')
        return
      }
      setDbConnectionLabel(`${s.username}@${s.host}:${s.port}`)
    },
    { immediate: true },
  )

  onMounted(() => {
    void connectionsApi.loadConnections().then(() => {
      tabsApi.initQueryDrafts()
    })
    void (async () => {
      await tabsApi.migrateLegacyQueryHistory()
      await tabsApi.refreshQueryHistory()
    })()
    window.addEventListener('beforeunload', tabsApi.flushDraftsNow)
  })

  onBeforeUnmount(() => {
    window.removeEventListener('beforeunload', tabsApi.flushDraftsNow)
    tabsApi.disposeQueryDrafts()
    setDbConnectionLabel('')
    void connectionsApi.disconnectAllSessions()
  })

  return {
    dbRootRef,
    session: connectionsApi.session,
    liveSessionCount: connectionsApi.liveSessionCount,
    liveSessions: connectionsApi.liveSessions,
    switchLiveConnection,
    engineLabel: connectionsApi.engineLabel,
    openQueryTab: tabsApi.openQueryTab,
    refreshDatabases,
    disconnectConnection: disconnectConnectionSafe,
    connections: connectionsApi.connections,
    loading: connectionsApi.loading,
    connectingId: connectionsApi.connectingId,
    isConnecting: connectionsApi.isConnecting,
    selectedTableKey: computed(() => {
      const tab = tabsApi.activeTab.value
      return tab?.kind === 'data' && connectionsApi.isConnFocused(tab.connectionId)
        ? `${tab.connectionId}.${tab.database}.${tab.table}`
        : ''
    }),
    treeLoadingKeys: nav.treeLoadingKeys,
    isTreeLoading: nav.isTreeLoading,
    isConnActive: connectionsApi.isConnActive,
    isConnFocused: connectionsApi.isConnFocused,
    isConnExpanded: nav.isConnExpanded,
    isDbExpanded: nav.isDbExpanded,
    hasExpandedDatabases: computed(() => nav.expandedDbKeys.value.size > 0),
    collapseDatabases: nav.collapseDatabases,
    databasesOf: nav.databasesOf,
    tablesFor: nav.tablesFor,
    treeDbKey: nav.treeDbKey,
    openCreate: connectionsApi.openCreate,
    toggleConnection: nav.toggleConnection,
    connect: connectionsApi.connect,
    openEdit: connectionsApi.openEdit,
    removeConnection: removeConnectionSafe,
    expandDatabase: nav.expandDatabase,
    reloadTables: nav.reloadTables,
    onTableClick: tabsApi.onTableClick,
    onConnContext: menu.onConnContext,
    onDbContext: menu.onDbContext,
    onTableContext: menu.onTableContext,
    tabs: tabsApi.tabs,
    activeTabId: tabsApi.activeTabId,
    tabBarTooltip: tabsApi.tabBarTooltip,
    activateTab: tabsApi.activateTab,
    connectionMetaOf: tabsApi.connectionMetaOf,
    connectionNameOf: tabsApi.connectionNameOf,
    tabBarTitle: tabsApi.tabBarTitle,
    closeTab: tabsApi.closeTab,
    activeTab: tabsApi.activeTab,
    activeQueryTab: tabsApi.activeQueryTab,
    onQuerySqlChanged: tabsApi.onQuerySqlChanged,
    isQueryDirty: tabsApi.isQueryDirty,
    renameQueryTab: tabsApi.renameQueryTab,
    setQueryReadOnly: tabsApi.setQueryReadOnly,
    setQueryExecOptions: tabsApi.setQueryExecOptions,
    displayedHistory: tabsApi.displayedHistory,
    historyOnlyCurrent: tabsApi.historyOnlyCurrent,
    historyStatusFilter: tabsApi.historyStatusFilter,
    savedQueries: tabsApi.savedQueries,
    saveQuery: tabsApi.saveQuery,
    deleteSavedQuery: tabsApi.deleteSavedQuery,
    renameSavedQuery: tabsApi.renameSavedQuery,
    applySavedQuery: tabsApi.applySavedQuery,
    exportProgress: tabsApi.exportProgress,
    getLiveSession: connectionsApi.getLiveSession,
    dialectOf: connectionsApi.dialectOf,
    queryGetTables: tabsApi.queryGetTables,
    queryEnsureTables: tabsApi.queryEnsureTables,
    queryEnsureColumns: tabsApi.queryEnsureColumns,
    runQuerySql: tabsApi.runQuerySql,
    explainQuerySql: tabsApi.explainQuerySql,
    retryActiveQuery: tabsApi.retryActiveQuery,
    beginTransaction: tabsApi.beginTransaction,
    commitTransaction: tabsApi.commitTransaction,
    rollbackTransaction: tabsApi.rollbackTransaction,
    cancelActiveQuery: tabsApi.cancelActiveQuery,
    onQueryChangeDatabase: tabsApi.onQueryChangeDatabase,
    clearQueryHistory: tabsApi.clearQueryHistory,
    applyHistoryItem: tabsApi.applyHistoryItem,
    copyActiveResult: tabsApi.copyActiveResult,
    exportActiveResultCsv: tabsApi.exportActiveResultCsv,
    exportActiveResultJson: tabsApi.exportActiveResultJson,
    exportTableAllCsv: tabsApi.exportTableAllCsv,
    cancelTableExport: tabsApi.cancelTableExport,
    copyResultCell: tabsApi.copyResultCell,
    toggleDataSort: tabsApi.toggleDataSort,
    applyTableCriteria: tabsApi.applyTableCriteria,
    refreshDataPage: tabsApi.refreshDataPage,
    changeDataPage: tabsApi.changeDataPage,
    jumpDataPage: tabsApi.jumpDataPage,
    changeDataPageSize: tabsApi.changeDataPageSize,
    openStructureTab: tabsApi.openStructureTab,
    setTablePanel: tabsApi.setTablePanel,
    startInsertRow: dataEdit.startInsertRow,
    saveDirtyRows: dataEdit.saveDirtyRows,
    discardDirty: dataEdit.discardDirty,
    deleteSelectedRows: dataEdit.deleteSelectedRows,
    toggleSelectRow: dataEdit.toggleSelectRow,
    startEditCell: dataEdit.startEditCell,
    onEditCellKeydown: dataEdit.onEditCellKeydown,
    onEditCellBlur: dataEdit.onEditCellBlur,
    setInsertCell: dataEdit.setInsertCell,
    saveInsertRow: dataEdit.saveInsertRow,
    cancelInsertRow: dataEdit.cancelInsertRow,
    loadStructure: tabsApi.loadStructure,
    footerStatus: tabsApi.footerStatus,
    navMenu: menu.navMenu,
    closeContextMenu: menu.closeContextMenu,
    runMenuAction: menu.runMenuAction,
    dropPending: menu.dropPending,
    dropStatus: menu.dropStatus,
    dismissDropStatus: menu.dismissDropStatus,
    createDbTarget: menu.createDbTarget,
    createDbCreating: menu.createDbCreating,
    executeCreateDatabase: menu.executeCreateDatabase,
    closeCreateDatabaseDialog: menu.closeCreateDatabaseDialog,
    showForm: connectionsApi.showForm,
    form: connectionsApi.form,
    editingId: connectionsApi.editingId,
    saving: connectionsApi.saving,
    defaultQueryDatabaseOf: connectionsApi.defaultQueryDatabaseOf,
    savingDefaultQueryDatabase: connectionsApi.savingDefaultQueryDatabase,
    testing: connectionsApi.testing,
    testHint: connectionsApi.testHint,
    closeForm: connectionsApi.closeForm,
    saveForm: connectionsApi.saveForm,
    testForm: connectionsApi.testForm,
    sshConnections: connectionsApi.sshConnections,
    groups: connectionsApi.groups,
    exportConnections: connectionsApi.exportConnections,
    importConnections: connectionsApi.importConnections,
  }
}
