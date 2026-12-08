import { describe, expect, it, vi } from 'vitest'
import { Readable } from 'stream'
import { once } from 'node:events'
import { MySqlDriver } from './mysql'

/**
 * Export cancel must destroy physical connection (mysql2 stream.destroy does not stop protocol).
 */
describe('MySqlDriver.exportTableStream cancel', () => {
  it('streams raw dump columns and restores the pooled connection time zone', async () => {
    const driver = new MySqlDriver()
    const bytes = Buffer.from([0, 255])
    const values = [bytes, '2025-10-01 00:00:00.123456', '{"n":18446744073709551615}']
    const columns = ['payload', 'created_at', 'json_data']
    const query = vi.fn(async sql => sql.startsWith('SELECT') ? [[{ timeZone: 'SYSTEM' }]] : [])
    const rawQuery = vi.fn((options: { typeCast: (field: { type: string; string: () => string; buffer: () => Buffer }, next: () => unknown) => unknown }) => {
      const field = { type: 'JSON', string: () => values[2] as string, buffer: () => bytes }
      expect(options.typeCast(field, () => null)).toBe(values[2])
      expect(options.typeCast({ ...field, type: 'GEOMETRY' }, () => null)).toBe(bytes)
      return { stream: () => Readable.from([values]) }
    })
    const release = vi.fn()
    const conn = { query, connection: { query: rawQuery }, release, destroy: vi.fn() }
    ;(driver as any).sessions.set('s1', { pool: { getConnection: async () => conn } })
    const onRow = vi.fn()
    const result = await driver.exportTableStream('s1', 'db', 'orders', {
      format: 'csv', maxRows: 1, mysqlDumpColumns: columns, isCancelled: () => false, onRow,
    })
    expect(result.rowsWritten).toBe(1)
    expect(result.truncated).toBe(false)
    expect(rawQuery).toHaveBeenCalledWith(expect.objectContaining({
      sql: 'SELECT `payload`, `created_at`, `json_data` FROM `db`.`orders`', dateStrings: true, rowsAsArray: true,
    }))
    expect(onRow.mock.calls[0][0]).toEqual({ payload: bytes, created_at: values[1], json_data: values[2] })
    expect(query.mock.calls).toEqual([
      ['SELECT @@SESSION.time_zone AS timeZone'], ['SET SESSION time_zone = ?', ['+00:00']], ['SET SESSION time_zone = ?', ['SYSTEM']],
    ])
    expect(release).toHaveBeenCalledOnce()
  })

  it('cancel destroys connection and does not release', async () => {
    const driver = new MySqlDriver()
    const released: string[] = []
    const destroyed: string[] = []

    let pushTimer: ReturnType<typeof setTimeout> | null = null

    const stream = new Readable({
      objectMode: true,
      read() {},
    })

    const raw = {
      query: () => ({
        stream: () => stream,
      }),
    }

    const conn = {
      connection: raw,
      release: () => {
        released.push('release')
      },
      destroy: () => {
        destroyed.push('destroy')
        try {
          stream.destroy()
        } catch {}
      },
    }

    const pool = {
      getConnection: async () => conn,
      end: async () => {},
      query: async () => [[{}], []],
    }

    ;(driver as any).sessions.set('s1', {
      id: 's1',
      connectionId: 'c1',
      connectionName: 't',
      host: '127.0.0.1',
      port: 3306,
      username: 'u',
      database: 'db',
      serverVersion: '8',
      password: 'x',
      ssl: false,
      pool,
    })

    let cancelled = false
    const exportP = driver.exportTableStream('s1', 'db', 'users', {
      maxRows: 1000,
      format: 'csv',
      isCancelled: () => cancelled,
      onColumns: () => {},
      onRow: async () => {
        cancelled = true
      },
    })

    // Drive the stream asynchronously after listeners attach
    pushTimer = setTimeout(() => {
      stream.emit('fields', [{ name: 'id' }])
      stream.push({ id: 1 })
      // Keep protocol "active" until destroy
      pushTimer = setTimeout(() => {
        if (!stream.destroyed) stream.push({ id: 2 })
      }, 30)
    }, 0)

    await expect(exportP).rejects.toMatchObject({ code: 'EXPORT_CANCELLED' })
    if (pushTimer) clearTimeout(pushTimer)
    expect(destroyed.length).toBeGreaterThanOrEqual(1)
    expect(released).toEqual([])
  })

  it('waits for the final row write even if the source has ended', async () => {
    const driver = new MySqlDriver()
    const source = Readable.from([{ id: 1 }])
    const release = vi.fn()
    const conn = { connection: { query: () => ({ stream: () => source }) }, release, destroy: vi.fn() }
    ;(driver as any).sessions.set('s1', { pool: { getConnection: async () => conn } })
    const write = Promise.withResolvers<void>()
    const exportResult = driver.exportTableStream('s1', 'db', 'items', {
      maxRows: 100, format: 'csv', isCancelled: () => false, onRow: () => write.promise,
    })
    await once(source, 'end')
    await new Promise(resolve => setImmediate(resolve))
    expect(release).not.toHaveBeenCalled()
    write.resolve()
    await expect(exportResult).resolves.toMatchObject({ rowsWritten: 1 })
    expect(release).toHaveBeenCalledOnce()
  })
})
