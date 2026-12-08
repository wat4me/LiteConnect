import { describe, expect, it } from 'vitest'
import { mysqlInsertWriter } from './mysqlSqlExport'

describe('MySQL dump inserts', () => {
  it('flushes at the row limit and writes the remaining rows on completion', async () => {
    const batches: Array<{ sql: string; rows: number }> = []
    const writer = mysqlInsertWriter('items', ['id'], async (sql, rows) => { batches.push({ sql, rows }) })
    for (let id = 1; id <= 201; id++) await writer.append({ id })
    expect(batches.map(batch => batch.rows)).toEqual([100, 100])
    await writer.flush()
    await writer.flush()
    expect(batches.map(batch => batch.rows)).toEqual([100, 100, 1])
    expect(batches.map(batch => [...batch.sql.matchAll(/\((\d+)\)/g)].map(match => Number(match[1]))).flat())
      .toEqual(Array.from({ length: 201 }, (_, index) => index + 1))
  })

  it('bounds multi-row statements by UTF-8 bytes and isolates oversized rows', async () => {
    const batches: Array<{ bytes: number; rows: number }> = []
    const writer = mysqlInsertWriter('items', ['text'], async (sql, rows) => {
      batches.push({ bytes: Buffer.byteLength(sql), rows })
    })
    const medium = '中'.repeat(40_000)
    await writer.append({ text: medium })
    await writer.append({ text: medium })
    await writer.append({ text: '中'.repeat(100_000) })
    await writer.append({ text: medium })
    await writer.flush()
    expect(batches.map(batch => batch.rows)).toEqual([2, 1, 1])
    expect(batches[0].bytes).toBeLessThanOrEqual(256 * 1024)
    expect(batches[1].bytes).toBeGreaterThan(256 * 1024)
  })
})
