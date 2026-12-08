import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest'
import { promises as fsp } from 'fs'
import { join } from 'path'
import { tmpdir } from 'os'
import { DbExportService } from './exportService'
import { SqlScriptImportService } from './scriptImportService'
import type { DatabaseManager } from '../manager'
import type { DbTableInfo } from '../types'

/**
 * Real filesystem + mocked driver stream — covers writer close before unlink (Windows).
 */
describe('DbExportService resource cleanup', () => {
  let dir: string
  let finalPath: string
  let exportImpl: DatabaseManager['exportTableStream']
  let tables: DbTableInfo[]

  beforeEach(async () => {
    dir = await fsp.mkdtemp(join(tmpdir(), 'litesh-export-'))
    finalPath = join(dir, 'out.csv')
    tables = ['orders', 'orders/a', 'orders:a', 'order_report'].map(name => ({
      name, type: name === 'order_report' ? 'view' : 'table', comment: '', engine: null, rows: null,
    }))
  })

  afterEach(async () => {
    await fsp.rm(dir, { recursive: true, force: true })
  })

  function makeService() {
    const dbManager = {
      exportTableStream: (...args: any[]) => (exportImpl as any)(...args),
      listTableInfos: async () => tables,
      getCreateTable: async (_sid: string, _db: string, table: string) => `CREATE TABLE \`${table}\` (\`payload\` varbinary(10), \`stamp\` timestamp(6), \`label\` text, \`rank\` bigint, \`computed\` INT GENERATED ALWAYS AS (1) STORED)`,
      getTableColumns: async () => ['payload', 'stamp', 'label', 'rank', 'computed'].map(name => ({ name, extra: name === 'computed' ? 'STORED GENERATED' : '' })),
    } as unknown as DatabaseManager
    return new DbExportService(dbManager, () => null)
  }

  async function listDir() {
    return fsp.readdir(dir)
  }

  const database = { sessionId: '00000000-0000-4000-8000-000000000001', database: 'db' }

  it('exports base tables into separate CSV files and reports cumulative progress', async () => {
    tables[2].identity = { schema: 'schema.with.dot', name: 'orders:a' }
    exportImpl = async (_sid, _db, table, opts) => {
      if (table === 'orders:a') expect(opts.identity).toEqual(tables[2].identity)
      await opts.onColumns?.(['name'])
      await opts.onRow({ name: table }, ['name'])
      return { columns: ['name'], rowsWritten: 1, truncated: table === 'orders' }
    }
    const svc = makeService()
    const notify = vi.fn()
    const result = await svc.exportDatabaseToDirectory(database, dir, notify)
    expect(result).toMatchObject({ ok: true, tablesWritten: 3, rowsWritten: 3, truncated: true })
    const files = (await fsp.readdir(result.filePath!)).sort()
    expect(files).toEqual(['1-orders.csv', '2-orders_a.csv', '3-orders_a.csv'])
    const contents = await Promise.all(files.map(file => fsp.readFile(join(result.filePath!, file), 'utf8')))
    expect(contents).toEqual(['name\norders\n', 'name\norders/a\n', 'name\norders:a\n'])
    expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ phase: 'done', tablesCompleted: 3, totalTables: 3, rowsWritten: 3 }))
    expect(svc.getActiveCount()).toBe(0)
  })

  it.each(['cancelled', 'error'])('cleans the new output folder after a batch is %s', async phase => {
    const svc = makeService()
    await fsp.writeFile(finalPath, 'existing data')
    exportImpl = async (_sid, _db, table, opts) => {
      await opts.onColumns?.(['id'])
      if (table === 'orders/a') {
        if (!opts.isCancelled()) throw new Error('Could not read the table')
        return { columns: ['id'], rowsWritten: 0, truncated: false }
      }
      await opts.onRow({ id: 1 }, ['id'])
      return { columns: ['id'], rowsWritten: 1, truncated: false }
    }
    const notify = vi.fn(p => {
      if (phase === 'cancelled' && p.currentTable === 'orders/a') svc.cancel(p.exportId)
    })
    const result = await svc.exportDatabaseToDirectory(database, dir, notify)
    expect(result).toMatchObject({ ok: false, cancelled: phase === 'cancelled', rowsWritten: 1 })
    expect(await listDir()).toEqual(['out.csv'])
    expect(await fsp.readFile(finalPath, 'utf8')).toBe('existing data')
    expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ phase }))
    expect(svc.getActiveCount()).toBe(0)
  })

  it('writes MySQL schema and data into one file with restorable literal values', async () => {
    tables = [tables[0], tables[3]]
    exportImpl = async (_sid, _db, table, opts) => {
      expect(table).toBe('orders')
      const columns = ['payload', 'stamp', 'label', 'rank']
      expect(opts.mysqlDumpColumns).toEqual(columns)
      expect(opts.maxRows).toBe(Number.POSITIVE_INFINITY)
      await opts.onRow({ payload: Buffer.from([0, 255]), stamp: '2025-10-01 03:04:05.123456', label: "O'Reilly", rank: '18446744073709551615' }, columns)
      await opts.onRow({ payload: Buffer.alloc(0), stamp: null, label: 'C:\\temp\n', rank: 0 }, columns)
      return { columns, rowsWritten: 2, truncated: false }
    }
    const path = join(dir, 'db.sql')
    const notify = vi.fn()
    const result = await makeService().exportMysqlDatabaseToPath(database, path, notify)
    expect(result).toMatchObject({ ok: true, rowsWritten: 2, tablesWritten: 1, filePath: path })
    const body = await fsp.readFile(path, 'utf8')
    expect(body).toContain('SET SESSION FOREIGN_KEY_CHECKS = 0;')
    expect(body).toContain('CREATE TABLE `orders`')
    expect(body).toContain('`computed` INT GENERATED ALWAYS AS (1) STORED')
    const insert = "INSERT INTO `orders` (`payload`, `stamp`, `label`, `rank`) VALUES (X'00ff', '2025-10-01 03:04:05.123456', 'O''Reilly', '18446744073709551615'),\n"
      + "(X'', NULL, CONVERT(X'433a5c74656d700a' USING utf8mb4), 0)"
    expect(body).toContain(insert + ';')
    expect(body).not.toContain('order_report')
    expect(body).toContain('SET SESSION FOREIGN_KEY_CHECKS = @liteconnect_fk;')
    expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ phase: 'done', tablesCompleted: 1, totalTables: 1, rowsWritten: 2 }))

    const query = vi.fn(async () => ({ affectedRows: 0 }))
    const importProgress = vi.fn()
    const importer = new SqlScriptImportService({
      getSession: () => ({ engine: 'mysql' }), query, releaseClient: vi.fn(),
    } as unknown as DatabaseManager, importProgress)
    const selection = await importer.rememberFile(path)
    await importer.start(database.sessionId, selection.token, 'destination')
    await vi.waitFor(() => expect(importProgress).toHaveBeenLastCalledWith(expect.objectContaining({ state: 'completed' })))
    expect(query.mock.calls.filter(([, sql]: unknown[]) => String(sql).startsWith('INSERT INTO'))).toEqual([
      [database.sessionId, insert, expect.objectContaining({ database: 'destination' })],
    ])
  })

  it.each([false, true])('keeps an existing SQL file on failure or cancel (cancelled=%s)', async cancelled => {
    const path = join(dir, 'db.sql')
    await fsp.writeFile(path, 'previous dump')
    const svc = makeService()
    exportImpl = async () => { throw new Error('Source connection lost') }
    const result = await svc.exportMysqlDatabaseToPath(database, path, p => {
      if (cancelled && p.currentTable) svc.cancel(p.exportId)
    })
    expect(result).toMatchObject({ ok: false, cancelled })
    expect(await fsp.readFile(path, 'utf8')).toBe('previous dump')
    expect(await listDir()).toEqual(['db.sql'])
    expect(svc.getActiveCount()).toBe(0)
  })

  it('success: ends writer, renames temp → final, clears active', async () => {
    exportImpl = async (_sid, _db, _table, opts) => {
      await opts.onColumns?.(['id', 'name'])
      await opts.onRow({ id: 1, name: 'a' }, ['id', 'name'])
      await opts.onRow({ id: 2, name: 'b' }, ['id', 'name'])
      return { columns: ['id', 'name'], rowsWritten: 2, truncated: false }
    }
    const svc = makeService()
    const res = await svc.exportTableToPath(
      { sessionId: '00000000-0000-4000-8000-000000000001', database: 'db', table: 't' },
      finalPath,
    )
    expect(res.ok).toBe(true)
    expect(res.rowsWritten).toBe(2)
    expect(svc.getActiveCount()).toBe(0)
    const files = await listDir()
    expect(files).toContain('out.csv')
    expect(files.every((f) => !f.endsWith('.tmp'))).toBe(true)
    const body = await fsp.readFile(finalPath, 'utf8')
    expect(body).toContain('id,name')
    expect(body).toContain('1,a')
  })

  it('driver throw: destroys writer, deletes temp, no final file, active cleared', async () => {
    exportImpl = async (_sid, _db, _table, opts) => {
      await opts.onColumns?.(['id'])
      await opts.onRow({ id: 1 }, ['id'])
      throw new Error('driver boom password=secret')
    }
    const svc = makeService()
    const res = await svc.exportTableToPath(
      { sessionId: '00000000-0000-4000-8000-000000000001', database: 'db', table: 't' },
      finalPath,
    )
    expect(res.ok).toBe(false)
    expect(res.cancelled).toBeFalsy()
    expect(res.error).toBeTruthy()
    expect(res.error).not.toContain('secret')
    expect(svc.getActiveCount()).toBe(0)
    const files = await listDir()
    expect(files).not.toContain('out.csv')
    expect(files.filter((f) => f.endsWith('.tmp'))).toEqual([])
  })

  it('user cancel mid-stream: destroy writer, unlink temp, active cleared', async () => {
    const svc = makeService()
    let exportIdSeen: string | null = null
    exportImpl = async (_sid, _db, _table, opts) => {
      await opts.onColumns?.(['id'])
      for (let i = 0; i < 50; i++) {
        if (opts.isCancelled()) {
          throw Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' })
        }
        await opts.onRow({ id: i }, ['id'])
        if (i === 2) {
          // cancel after a few rows — service.cancel needs exportId from active map
          const ids = [...(svc as any).active.keys()] as string[]
          exportIdSeen = ids[0] || null
          if (exportIdSeen) svc.cancel(exportIdSeen)
        }
      }
      if (opts.isCancelled()) {
        throw Object.assign(new Error('Export cancelled'), { code: 'EXPORT_CANCELLED' })
      }
      return { columns: ['id'], rowsWritten: 50, truncated: false }
    }
    const res = await svc.exportTableToPath(
      { sessionId: '00000000-0000-4000-8000-000000000001', database: 'db', table: 't' },
      finalPath,
    )
    expect(res.ok).toBe(false)
    expect(res.cancelled).toBe(true)
    expect(exportIdSeen).toBeTruthy()
    expect(svc.hasActive(exportIdSeen!)).toBe(false)
    expect(svc.getActiveCount()).toBe(0)
    const files = await listDir()
    expect(files).not.toContain('out.csv')
    expect(files.filter((f) => f.endsWith('.tmp'))).toEqual([])
  })

  it('onRow / write failure: destroy writer, unlink temp', async () => {
    exportImpl = async (_sid, _db, _table, opts) => {
      await opts.onColumns?.(['id'])
      await opts.onRow({ id: 1 }, ['id'])
      // Simulate writer failure by destroying stream mid-flight via throwing from onRow
      // after a fake write error
      throw Object.assign(new Error('ENOSPC'), { code: 'ENOSPC' })
    }
    const svc = makeService()
    const res = await svc.exportTableToPath(
      { sessionId: '00000000-0000-4000-8000-000000000001', database: 'db', table: 't' },
      finalPath,
    )
    expect(res.ok).toBe(false)
    expect(svc.getActiveCount()).toBe(0)
    const files = await listDir()
    expect(files).not.toContain('out.csv')
    expect(files.filter((f) => f.endsWith('.tmp'))).toEqual([])
  })

  it('writeStreamChunk after destroy rejects; cleanup still unlinks', async () => {
    let wrote = 0
    exportImpl = async (_sid, _db, _table, opts) => {
      await opts.onColumns?.(['id'])
      await opts.onRow({ id: 1 }, ['id'])
      wrote = 1
      // Force cancel so service destroys writer while driver still tries a row
      const ids = [...(svc as any).active.keys()] as string[]
      if (ids[0]) svc.cancel(ids[0])
      try {
        await opts.onRow({ id: 2 }, ['id'])
      } catch (e: any) {
        throw Object.assign(e || new Error('cancelled'), { code: 'EXPORT_CANCELLED' })
      }
      return { columns: ['id'], rowsWritten: wrote, truncated: false }
    }
    const svc = makeService()
    const res = await svc.exportTableToPath(
      { sessionId: '00000000-0000-4000-8000-000000000001', database: 'db', table: 't' },
      finalPath,
    )
    expect(res.ok).toBe(false)
    expect(res.cancelled).toBe(true)
    expect(svc.getActiveCount()).toBe(0)
    const files = await listDir()
    expect(files.filter((f) => f.endsWith('.tmp'))).toEqual([])
  })
})

describe('openExportWriteStream destroy before unlink', () => {
  it('destroy closes fd so unlink succeeds', async () => {
    const { openExportWriteStream, createTempExportFile } = await import('./exportWriter')
    const dir = await fsp.mkdtemp(join(tmpdir(), 'litesh-w-'))
    const finalPath = join(dir, 'x.csv')
    const temp = await createTempExportFile(finalPath)
    const w = openExportWriteStream(temp.tempPath)
    w.stream.write('hello\n')
    await w.destroy()
    expect(w.isClosed()).toBe(true)
    await temp.cleanup()
    await expect(fsp.access(temp.tempPath)).rejects.toBeTruthy()
    await fsp.rmdir(dir).catch(() => {})
  })
})
