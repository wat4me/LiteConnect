import { nextTick, ref } from 'vue'
import { ElMessage } from 'element-plus/es/components/message/index'
import type { DbConnection, DbTableInfo } from '../../env.d'
import type { DbDropStatus, DbNavAction, NavMenu } from '@/domain/database/types'
import type { SqlDialect } from '@/utils/database/dbSql'
import { quoteIdent } from '@/utils/database/dbSql'
import { parseDbError } from '@/utils/database/dbErrorUi'
import { appPrompt } from '@/composables/app/useAppDialog'
import { isProtectedDropTarget, tableDropTarget } from '@shared/dbDropTarget'
import type { DbDropTarget, DbSessionInfo } from '@shared/types/database'
import { t } from '../../i18n'
import {
  countSql,
  createTableTemplateSql,
  describeTableSql,
  qualifiedTableSql,
  selectStarSql,
} from './dbEngine'

export type DbNavMenuDeps = {
  connect: (conn: DbConnection) => Promise<void>
  disconnectConnection: (connectionId?: string) => Promise<void>
  openEdit: (conn: DbConnection) => void | Promise<void>
  openDuplicate: (conn: DbConnection) => void
  removeConnection: (conn: DbConnection) => void | Promise<void>
  focusConnection: (connectionId: string) => void
  refreshDatabases: (connectionId?: string) => Promise<void>
  expandDatabase: (connectionId: string, db: string, forceOpen?: boolean) => Promise<void>
  openQueryTab: (presetSql?: string, database?: string, connectionId?: string) => void | Promise<void>
  openDataTab: (connectionId: string, database: string, table: string) => void
  openStructureTab: (connectionId: string, database: string, table: string) => void
  exportTableCsv: (connectionId: string, database: string, table: string) => Promise<void>
  exportDatabase: (connectionId: string, database: string, format: 'csv' | 'sql') => Promise<void>
  importSqlScript: (target: { connectionId: string; database: string }) => Promise<void>
  dialectOf: (connectionId: string | null | undefined) => SqlDialect
  getLiveSession: (connectionId: string | null | undefined) => DbSessionInfo | null
  getConnectionName: (connectionId: string) => string
  clearsSavedDefault: (live: DbSessionInfo, database: string) => boolean
  setDefaultQueryDatabase: (connectionId: string, database: string | null) => Promise<void>
  canDrop: (connectionId: string, database: string, table?: string) => boolean
  onDrop: (live: DbSessionInfo, target: DbDropTarget, nextDatabase: string | null, table?: string) => Promise<void>
}

export function useDbNavMenu(deps: DbNavMenuDeps) {
  const navMenu = ref<NavMenu | null>(null)
  const createDbTarget = ref<{ connectionId: string; connectionName: string; engine: import('../../env.d').DbEngine } | null>(null)
  const createDbCreating = ref(false)
  const dropPending = ref(false)
  const dropStatus = ref<DbDropStatus | null>(null)

  let menuTrigger: HTMLElement | null = null

  function closeContextMenu(restoreFocus = false) {
    const trigger = menuTrigger
    navMenu.value = null
    menuTrigger = null
    if (restoreFocus && trigger) {
      void nextTick(() => {
        if (!navMenu.value && trigger.isConnected) trigger.focus()
      })
    }
  }

  function menuPosition(e: MouseEvent) {
    e.preventDefault()
    e.stopPropagation()
    menuTrigger = e.target instanceof Element ? e.target.closest('button') : null
    if (!e.clientX && !e.clientY && menuTrigger) {
      const rect = menuTrigger.getBoundingClientRect()
      return { x: rect.left, y: rect.bottom }
    }
    return { x: e.clientX, y: e.clientY }
  }

  async function copyText(text: string, okMsg = t('database.msg.copied')) {
    try {
      await navigator.clipboard.writeText(text)
      ElMessage.success(okMsg)
    } catch {
      ElMessage.error(t('database.msg.copyFailed'))
    }
  }

  function onConnContext(e: MouseEvent, conn: DbConnection) {
    navMenu.value = { kind: 'conn', ...menuPosition(e), conn }
  }

  function onDbContext(e: MouseEvent, connectionId: string, database: string) {
    navMenu.value = { kind: 'db', ...menuPosition(e), connectionId, database }
  }

  function onTableContext(
    e: MouseEvent,
    connectionId: string,
    database: string,
    table: DbTableInfo,
  ) {
    navMenu.value = { kind: 'table', ...menuPosition(e), connectionId, database, table }
  }

  function openCreateDatabase(conn: DbConnection) {
    const live = deps.getLiveSession(conn.id)
    if (!live) {
      ElMessage.warning(t('database.msg.connectFirst'))
      return
    }
    createDbTarget.value = {
      connectionId: conn.id,
      connectionName: deps.getConnectionName(conn.id) || conn.name,
      engine: live.engine,
    }
  }

  async function executeCreateDatabase(input: {
    name: string
    charset?: string
    collate?: string
    encoding?: string
  }) {
    const target = createDbTarget.value
    if (!target || !input.name) return
    const live = deps.getLiveSession(target.connectionId)
    if (!live) {
      ElMessage.error(t('database.msg.disconnected'))
      createDbTarget.value = null
      return
    }
    createDbCreating.value = true
    try {
      await window.LiteConnect.dbCreateDatabase(live.sessionId, input.name, {
        charset: input.charset,
        collate: input.collate,
        encoding: input.encoding,
      })
      ElMessage.success(t('database.msg.createDatabaseSuccess', { name: input.name }))
      createDbTarget.value = null
      deps.focusConnection(target.connectionId)
      await deps.refreshDatabases(target.connectionId)
    } catch (err: any) {
      ElMessage.error(err?.message || t('database.msg.createDatabaseFailed'))
    } finally {
      createDbCreating.value = false
    }
  }

  function closeCreateDatabaseDialog() {
    if (createDbCreating.value) return
    createDbTarget.value = null
  }

  async function copyCreateTable(sessionId: string, database: string, table: string) {
    try {
      const ddl = (await window.LiteConnect.dbGetCreateTable(sessionId, database, table)).trim()
      if (!ddl || ddl.startsWith('-- No columns found')) {
        ElMessage.warning(t('database.menu.noCreateTableSql'))
        return
      }
      await copyText(ddl, t('database.msg.copiedSql'))
    } catch (error) {
      ElMessage.error(parseDbError(error).summary || t('database.msg.readFailed'))
    }
  }

  async function dropObject(connectionId: string, target: DbDropTarget, displayTable?: string) {
    if (dropPending.value) return
    const live = deps.getLiveSession(connectionId)
    if (!live) {
      ElMessage.warning(t('database.msg.disconnected'))
      return
    }
    if (isProtectedDropTarget(live.engine, target)) return
    const canProceed = () => deps.canDrop(connectionId, target.database, displayTable)
    if (!canProceed()) {
      ElMessage.warning(t('database.drop.unsavedOrBusy'))
      return
    }
    const name = target.kind === 'database' ? target.database : target.table
    const object = target.kind === 'database'
      ? quoteIdent(target.database, live.engine)
      : [target.database, live.engine === 'postgres' ? target.schema : undefined, target.table]
          .filter((part): part is string => part !== undefined)
          .map((part) => quoteIdent(part, live.engine))
          .join(' / ')
    const operation = { kind: target.kind, connectionName: live.connectionName, object }
    dropPending.value = true
    try {
      const clearsDefault = target.kind === 'database' && deps.clearsSavedDefault(live, target.database)
      const detail = t(target.kind === 'database' ? 'database.drop.databaseDetail' : 'database.drop.tableDetail', { name })
      await appPrompt({
        title: t(target.kind === 'database' ? 'database.drop.databaseTitle' : 'database.drop.tableTitle'),
        message: t('database.drop.target', {
          connection: live.connectionName,
          address: `${live.username}@${live.host}:${live.port}`,
          object,
        }),
        detail: clearsDefault ? detail + '\n' + t('database.drop.clearSavedDefault') : detail,
        inputPlaceholder: name,
        maxLength: null,
        trimInput: false,
        validate: (value) => value === name || t('database.drop.nameMismatch'),
        danger: true,
        tone: 'danger',
        confirmText: t('common.delete'),
      })
      if (deps.getLiveSession(connectionId)?.sessionId !== live.sessionId) {
        dropStatus.value = { ...operation, state: 'failed', detail: t('database.query.retryTargetChanged') }
        return
      }
      if (!canProceed()) {
        dropStatus.value = { ...operation, state: 'failed', detail: t('database.drop.unsavedOrBusy') }
        return
      }
      dropStatus.value = { ...operation, state: 'running' }
      const reply = await window.LiteConnect.dbDropObject(live.sessionId, target)
      if (!reply.ok) {
        dropStatus.value = { ...operation, state: 'failed', detail: reply.error.detail || reply.error.summary }
        return
      }
      const { result } = reply
      dropStatus.value = { ...operation, state: 'refreshing' }
      const notices: string[] = []
      if (result.savedDefaultUpdateFailed) notices.push(t('database.drop.savedDefaultUpdateFailed'))
      try {
        await deps.onDrop(live, target, result.database, displayTable)
      } catch {
        notices.push(t('database.drop.refreshFailed'))
      }
      dropStatus.value = { ...operation, state: 'completed', detail: notices.join('\n') || undefined }
    } catch (error) {
      if (error !== 'cancel') {
        dropStatus.value = { ...operation, state: 'failed', detail: parseDbError(error).summary }
      }
    } finally {
      dropPending.value = false
    }
  }

  function dismissDropStatus() {
    if (dropStatus.value?.state === 'completed' || dropStatus.value?.state === 'failed') {
      dropStatus.value = null
    }
  }

  async function runMenuAction(action: DbNavAction) {
    const menu = navMenu.value
    if (!menu) return
    closeContextMenu(action.startsWith('copy'))

    if (menu.kind === 'conn') {
      const { conn } = menu
      switch (action) {
        case 'connect': return deps.connect(conn)
        case 'disconnect': return deps.disconnectConnection(conn.id)
        case 'editConnection': return deps.openEdit(conn)
        case 'duplicateConnection': return deps.openDuplicate(conn)
        case 'deleteConnection': return deps.removeConnection(conn)
        case 'copyHost': return copyText(`${conn.host}:${conn.port}`, t('database.msg.copiedHost'))
        case 'createDatabase': return openCreateDatabase(conn)
        case 'newQuery': return deps.openQueryTab('', undefined, conn.id)
        case 'clearDefaultQueryDatabase': return deps.setDefaultQueryDatabase(conn.id, null)
        case 'refreshDatabases': {
          if (!deps.getLiveSession(conn.id)) return
          deps.focusConnection(conn.id)
          await deps.refreshDatabases(conn.id)
          ElMessage.success(t('database.msg.refreshedDatabases'))
        }
      }
      return
    }

    const { connectionId, database } = menu
    const dialect = deps.dialectOf(connectionId)
    if (menu.kind === 'db') {
      switch (action) {
        case 'newQuery': return deps.openQueryTab('', database, connectionId)
        case 'setDefaultQueryDatabase': return deps.setDefaultQueryDatabase(connectionId, database)
        case 'clearDefaultQueryDatabase': return deps.setDefaultQueryDatabase(connectionId, null)
        case 'createTableSql': return deps.openQueryTab(createTableTemplateSql(database, dialect), database, connectionId)
        case 'runSqlFile': return deps.importSqlScript({ connectionId, database })
        case 'exportDatabaseCsv': return deps.exportDatabase(connectionId, database, 'csv')
        case 'exportDatabaseSql': return deps.exportDatabase(connectionId, database, 'sql')
        case 'copyDbName': return copyText(database, t('database.msg.copiedDb'))
        case 'dropDatabase': return dropObject(connectionId, { kind: 'database', database })
        case 'refreshTables': {
          await deps.expandDatabase(connectionId, database, true)
          ElMessage.success(t('database.msg.refreshedTables', { database }))
        }
      }
      return
    }

    const { table } = menu
    switch (action) {
      case 'viewData': return deps.openDataTab(connectionId, database, table.name)
      case 'viewStructure': return deps.openStructureTab(connectionId, database, table.name)
      case 'exportCsv': return deps.exportTableCsv(connectionId, database, table.name)
      case 'selectRows': return deps.openQueryTab(selectStarSql(database, table.name, dialect), database, connectionId)
      case 'countRows': return deps.openQueryTab(countSql(database, table.name, dialect), database, connectionId)
      case 'describeColumns': return deps.openQueryTab(describeTableSql(table.name, dialect, database), database, connectionId)
      case 'copyTableName': return copyText(table.name, t('database.msg.copiedTable'))
      case 'copyQualified': return copyText(qualifiedTableSql(database, table.name, dialect), t('database.msg.copiedQualified'))
      case 'copySelect': return copyText(selectStarSql(database, table.name, dialect).trim(), t('database.msg.copiedSql'))
      case 'dropTable': {
        const target = tableDropTarget(dialect, database, table)
        if (target) return dropObject(connectionId, target, table.name)
        break
      }
      case 'copyCreateTable': {
        const live = deps.getLiveSession(connectionId)
        if (live && table.type === 'table') return copyCreateTable(live.sessionId, database, table.name)
        if (!live) ElMessage.warning(t('database.msg.disconnected'))
      }
    }
  }

  return {
    navMenu,
    closeContextMenu,
    onConnContext,
    onDbContext,
    onTableContext,
    runMenuAction,
    dropPending,
    dropStatus,
    dismissDropStatus,
    createDbTarget,
    createDbCreating,
    executeCreateDatabase,
    closeCreateDatabaseDialog,
  }
}
