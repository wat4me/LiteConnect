import { BrowserWindow, dialog, type OpenDialogOptions, type WebContents } from 'electron'
import { mkdtemp, rm } from 'node:fs/promises'
import { join } from 'node:path'
import { finished } from 'node:stream/promises'
import { v4 as uuidv4 } from 'uuid'
import type { DatabaseManager } from '../manager'
import type {
  DbExportFormat,
  DbExportDatabaseRequest,
  DbExportProgress,
  DbExportResult,
  DbExportTableRequest,
  DbTableInfo,
} from '../types'
import {
  createTempExportFile,
  formatCsvHeader,
  formatCsvRow,
  formatJsonlRow,
  openExportWriteStream,
  writeStreamChunk,
  type ExportWriteHandle,
  type TempExportFile,
} from './exportWriter'
import { MYSQL_DUMP_HEADER, MYSQL_DUMP_FOOTER, mysqlInsertWriter } from './mysqlSqlExport'
import { sanitizeDbErrorText } from '../dbError'
import { safeSend, safeWebContentsSend } from '../../utils/validation'
import { t } from '../../i18n'

type ActiveExport = {
  exportId: string
  cancelled: boolean
}

type NotifyExport = (progress: DbExportProgress) => void
type DatabaseExport = Pick<DbExportTableRequest, 'sessionId' | 'database'>
const DATABASE_TABLE_ROW_LIMIT = 5_000_000

function exportName(name: string): string {
  return name.replace(/[<>:"/\\|?*]|\p{Cc}/gu, '_').slice(0, 60).replace(/[. ]+$/u, '') || '_'
}

/**
 * Main-process streaming export (DB-012).
 * Renderer never holds the full result set.
 *
 * Resource contract:
 * - Writer is always destroy/end'd before temp unlink (Windows open-handle safety).
 * - active map entry removed only after cleanup.
 * - Success: end → rename. Failure/cancel: destroy → unlink.
 */
export class DbExportService {
  private active = new Map<string, ActiveExport>()

  constructor(
    private dbManager: DatabaseManager,
    private getMainWindow: () => BrowserWindow | null,
  ) {}

  /** Exposed for tests */
  getActiveCount(): number {
    return this.active.size
  }

  hasActive(exportId: string): boolean {
    return this.active.has(exportId)
  }

  cancel(exportId: string): boolean {
    const a = this.active.get(exportId)
    if (!a) return false
    a.cancelled = true
    return true
  }

  private notify(progress: DbExportProgress, sender?: WebContents) {
    if (sender) safeWebContentsSend(sender, 'db:exportProgress', progress)
    else safeSend(this.getMainWindow(), 'db:exportProgress', progress)
  }

  async exportDatabase(input: DbExportDatabaseRequest, sender: WebContents): Promise<DbExportResult> {
    const owner = BrowserWindow.fromWebContents(sender)
    const notify: NotifyExport = p => this.notify(p, sender)
    if (input.format === 'sql') {
      if (this.dbManager.getSession(input.sessionId)?.engine !== 'mysql') throw new Error(t('common.exportSqlMysqlOnly'))
      const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')
      const picker = { title: t('dialog.exportDatabaseSql'), defaultPath: `mysql-${exportName(input.database)}-${stamp}.sql`, filters: [{ name: 'SQL', extensions: ['sql'] }] }
      const result = owner ? await dialog.showSaveDialog(owner, picker) : await dialog.showSaveDialog(picker)
      if (result.canceled || !result.filePath) return { exportId: uuidv4(), ok: false, cancelled: true, rowsWritten: 0 }
      return this.exportMysqlDatabaseToPath(input, result.filePath, notify)
    }
    const picker: OpenDialogOptions = { title: t('dialog.exportDatabase'), properties: ['openDirectory', 'createDirectory'] }
    const result = owner ? await dialog.showOpenDialog(owner, picker) : await dialog.showOpenDialog(picker)
    if (result.canceled || !result.filePaths[0]) return { exportId: uuidv4(), ok: false, cancelled: true, rowsWritten: 0 }
    return this.exportDatabaseToDirectory(input, result.filePaths[0], notify)
  }

  async exportMysqlDatabaseToPath(input: DatabaseExport, filePath: string, notify: NotifyExport = p => this.notify(p)): Promise<DbExportResult> {
    const state: ActiveExport = { exportId: uuidv4(), cancelled: false }
    const { exportId } = state
    let temp: TempExportFile | undefined
    let writer: ExportWriteHandle | undefined
    let rowsWritten = 0
    let tablesCompleted = 0
    let totalTables: number | undefined
    let currentTable: string | undefined
    this.active.set(exportId, state)
    const publish = (phase: DbExportProgress['phase'] = 'running', details?: Pick<DbExportProgress, 'error' | 'filePath'>) => notify({
      exportId, phase, rowsWritten, bytesWritten: writer?.getBytesWritten() ?? 0, tablesCompleted, totalTables, currentTable, ...details,
    })
    const checkCancelled = () => { if (state.cancelled) throw new Error('Export cancelled') }
    try {
      publish()
      const tables = (await this.dbManager.listTableInfos(input.sessionId, input.database)).filter(table => table.type === 'table')
      totalTables = tables.length
      checkCancelled()
      if (!totalTables) throw new Error(t('common.exportNoTables'))
      temp = await createTempExportFile(filePath)
      const file = writer = openExportWriteStream(temp.tempPath)
      const streamResult = finished(file.stream).then(() => ({ ok: true as const }), error => ({ ok: false as const, error }))
      await file.whenReady()
      const write = (chunk: string) => writeStreamChunk(file.stream, chunk)
      await write(MYSQL_DUMP_HEADER)
      for (const { name } of tables) {
        checkCancelled()
        currentTable = name
        publish()
        const ddl = await this.dbManager.getCreateTable(input.sessionId, input.database, name)
        const columns = await this.dbManager.getTableColumns(input.sessionId, input.database, name)
        checkCancelled()
        if (!ddl.trim() || !columns.length) throw new Error(t('common.exportNoTableDdl', { table: name }))
        await write(`\n${ddl.trim().replace(/;$/u, '')};\n`)
        const names = columns.filter(column => !/\b(?:STORED|VIRTUAL) GENERATED\b/i.test(column.extra)).map(column => column.name)
        let lastPublishedRows = rowsWritten
        const insert = mysqlInsertWriter(name, names, async (statement, rows) => {
          checkCancelled()
          await write(statement)
          rowsWritten += rows
          if (rowsWritten - lastPublishedRows >= 200) {
            lastPublishedRows = rowsWritten
            publish()
          }
        })
        const result = await this.dbManager.exportTableStream(input.sessionId, input.database, name, {
          format: 'csv', maxRows: Number.POSITIVE_INFINITY, mysqlDumpColumns: names,
          isCancelled: () => state.cancelled,
          onRow: async row => {
            checkCancelled()
            await insert.append(row)
          },
        })
        if (result.truncated) throw new Error(t('common.exportWriteFailed'))
        await insert.flush()
        tablesCompleted++
      }
      checkCancelled()
      await write(MYSQL_DUMP_FOOTER)
      currentTable = undefined
      publish('finalizing')
      await file.end()
      const result = await streamResult
      if (!result.ok) throw result.error
      checkCancelled()
      await temp.finalize()
      publish('done', { filePath })
      return { exportId, ok: true, filePath, rowsWritten, tablesWritten: tablesCompleted }
    } catch (failure) {
      await writer?.destroy().catch(() => {})
      await temp?.cleanup()
      const cancelled = state.cancelled
      const error = cancelled ? undefined : sanitizeDbErrorText(failure)
      publish(cancelled ? 'cancelled' : 'error', { error })
      return { exportId, ok: false, cancelled, rowsWritten, error }
    } finally {
      this.active.delete(exportId)
    }
  }

  async exportDatabaseToDirectory(input: DatabaseExport, parent: string, notify: NotifyExport = p => this.notify(p)): Promise<DbExportResult> {
    const state: ActiveExport = { exportId: uuidv4(), cancelled: false }
    const { exportId } = state
    this.active.set(exportId, state)
    let directory: string | undefined
    let rowsWritten = 0
    let bytesWritten = 0
    let tablesWritten = 0
    let totalTables: number | undefined
    let truncated = false
    const publish = (progress: Partial<DbExportProgress> = {}) => notify({
      exportId, phase: 'running', rowsWritten, bytesWritten, tablesCompleted: tablesWritten, totalTables, ...progress,
    })
    try {
      publish()
      const tables = (await this.dbManager.listTableInfos(input.sessionId, input.database)).filter(item => item.type === 'table')
      totalTables = tables.length
      if (!totalTables) throw new Error(t('common.exportNoTables'))
      if (!state.cancelled) directory = await mkdtemp(join(parent, `csv-${exportName(input.database)}-`))
      for (const { name, identity } of tables) {
        if (!directory || state.cancelled) break
        const prefix = String(tablesWritten + 1).padStart(String(totalTables).length, '0')
        let tableBytes = 0
        const result = await this.runExport({ ...input, table: name, identity, maxRows: DATABASE_TABLE_ROW_LIMIT }, join(directory, `${prefix}-${exportName(name)}.csv`), p => {
          if (p.phase === 'running' || p.phase === 'done') {
            tableBytes = p.bytesWritten
            publish({ currentTable: name, rowsWritten: rowsWritten + p.rowsWritten, bytesWritten: bytesWritten + p.bytesWritten })
          }
        }, state)
        if (result.cancelled) {
          state.cancelled = true
          break
        }
        if (!result.ok) throw new Error(`${name}: ${result.error || t('common.exportWriteFailed')}`)
        rowsWritten += result.rowsWritten
        bytesWritten += tableBytes
        tablesWritten++
        truncated ||= !!result.truncated || result.rowsWritten === DATABASE_TABLE_ROW_LIMIT
      }
      if (state.cancelled) {
        if (directory) await rm(directory, { recursive: true, force: true, maxRetries: 5 })
        publish({ phase: 'cancelled' })
        return { exportId, ok: false, cancelled: true, rowsWritten }
      }
      publish({ phase: 'done', filePath: directory })
      return { exportId, ok: true, filePath: directory, rowsWritten, tablesWritten, truncated }
    } catch (failure) {
      const cleanupError = directory ? await rm(directory, { recursive: true, force: true, maxRetries: 5 }).catch(err => err) : undefined
      const cancelled = state.cancelled && !cleanupError
      const error = cancelled ? undefined : sanitizeDbErrorText(cleanupError || failure)
      publish({ phase: cancelled ? 'cancelled' : 'error', error })
      return { exportId, ok: false, cancelled, rowsWritten, error }
    } finally {
      this.active.delete(exportId)
    }
  }

  /**
   * Test / internal: run export with pre-chosen paths (skips save dialog).
   */
  async exportTableToPath(
    input: DbExportTableRequest,
    finalPath: string,
  ): Promise<DbExportResult> {
    return this.runExport(input, finalPath)
  }

  async exportTable(input: DbExportTableRequest, sender?: WebContents): Promise<DbExportResult> {
    const format: DbExportFormat = input.format === 'jsonl' ? 'jsonl' : 'csv'
    const table = String(input.table || 'export').replace(/[^\w.\-]+/g, '_')
    const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')
    const defaultName =
      (typeof input.defaultFileName === 'string' && input.defaultFileName.trim())
      || `${table}-all-${stamp}.${format === 'jsonl' ? 'jsonl' : 'csv'}`

    const mainWindow = sender ? BrowserWindow.fromWebContents(sender) : this.getMainWindow()
    const filters =
      format === 'jsonl'
        ? [{ name: 'JSON Lines', extensions: ['jsonl', 'json'] }]
        : [{ name: 'CSV', extensions: ['csv'] }]
    const result = mainWindow
      ? await dialog.showSaveDialog(mainWindow, {
          title: t('dialog.exportTable'),
          defaultPath: defaultName,
          filters,
        })
      : await dialog.showSaveDialog({
          title: t('dialog.exportTable'),
          defaultPath: defaultName,
          filters,
        })

    if (result.canceled || !result.filePath) {
      return {
        exportId: uuidv4(),
        ok: false,
        cancelled: true,
        rowsWritten: 0,
      }
    }

    return this.runExport(input, result.filePath, p => this.notify(p, sender))
  }

  private async runExport(
    input: DbExportTableRequest & { identity?: DbTableInfo['identity'] },
    finalPath: string,
    notify: NotifyExport = p => this.notify(p),
    batch?: ActiveExport,
  ): Promise<DbExportResult> {
    const state = batch ?? { exportId: uuidv4(), cancelled: false }
    const { exportId } = state
    const format: DbExportFormat = input.format === 'jsonl' ? 'jsonl' : 'csv'
    const maxRows = Math.min(Math.max(input.maxRows ?? 1_000_000, 1), 5_000_000)
    const temp = await createTempExportFile(finalPath)
    if (!batch) this.active.set(exportId, state)

    const emit = (p: Partial<DbExportProgress> & { phase: DbExportProgress['phase'] }) => {
      const payload: DbExportProgress = {
        exportId,
        rowsWritten: p.rowsWritten ?? 0,
        bytesWritten: p.bytesWritten ?? 0,
        phase: p.phase,
        error: p.error,
        filePath: p.filePath,
      }
      notify(payload)
    }

    let rowsWritten = 0
    let headerWritten = false
    let columns: string[] = []
    let writer: ExportWriteHandle | null = null
    let finalized = false

    const failCleanup = async () => {
      if (writer) {
        await writer.destroy().catch(() => {})
      }
      if (temp && !finalized) {
        await temp.cleanup()
      }
    }

    try {
      emit({ phase: 'running', rowsWritten: 0, bytesWritten: 0 })
      writer = openExportWriteStream(temp.tempPath)
      await writer.whenReady()

      const writeRow = async (row: Record<string, unknown>, cols: string[]) => {
        if (state.cancelled) {
          throw Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' })
        }
        if (!headerWritten) {
          columns = cols.length ? cols : Object.keys(row)
          if (format === 'csv') {
            await writeStreamChunk(writer!.stream, formatCsvHeader(columns))
          }
          headerWritten = true
        }
        const line =
          format === 'jsonl'
            ? formatJsonlRow(columns, row)
            : formatCsvRow(columns, row)
        await writeStreamChunk(writer!.stream, line)
        rowsWritten++
        if (rowsWritten % 200 === 0) {
          emit({
            phase: 'running',
            rowsWritten,
            bytesWritten: writer!.getBytesWritten(),
          })
        }
      }

      const streamResult = await this.dbManager.exportTableStream(
        input.sessionId,
        input.database,
        input.table,
        {
          browse: input.options,
          identity: input.identity,
          maxRows,
          format,
          isCancelled: () => state.cancelled,
          onColumns: async (cols) => {
            columns = cols
            if (!headerWritten && format === 'csv' && cols.length) {
              await writeStreamChunk(writer!.stream, formatCsvHeader(cols))
              headerWritten = true
            }
          },
          onRow: writeRow,
        },
      )
      rowsWritten = streamResult.rowsWritten

      if (state.cancelled) {
        await failCleanup()
        emit({
          phase: 'cancelled',
          rowsWritten,
          bytesWritten: writer?.getBytesWritten() ?? 0,
        })
        return { exportId, ok: false, cancelled: true, rowsWritten }
      }

      emit({
        phase: 'finalizing',
        rowsWritten,
        bytesWritten: writer.getBytesWritten(),
      })
      await writer.end()
      await temp.finalize()
      finalized = true
      emit({
        phase: 'done',
        rowsWritten,
        bytesWritten: writer.getBytesWritten(),
        filePath: finalPath,
      })
      return {
        exportId,
        ok: true,
        filePath: finalPath,
        rowsWritten,
        ...(streamResult.truncated ? { truncated: true } : {}),
      }
    } catch (err: any) {
      const code = err?.code || err?.category
      const cancelled = code === 'EXPORT_CANCELLED' || state.cancelled
      await failCleanup()
      const error = cancelled ? undefined : sanitizeDbErrorText(err?.message || err)
      emit({
        phase: cancelled ? 'cancelled' : 'error',
        rowsWritten,
        bytesWritten: 0,
        error,
      })
      return {
        exportId,
        ok: false,
        cancelled,
        rowsWritten,
        error,
      }
    } finally {
      if (!batch) this.active.delete(exportId)
    }
  }
}
