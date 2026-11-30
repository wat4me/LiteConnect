import { describe, expect, it, vi } from 'vitest'
import { DatabaseManager } from './manager'
import { MySqlDriver } from './drivers/mysql'
import { PostgresDriver } from './drivers/postgres'
import { tableDropTarget } from '../../shared/dbDropTarget'

function withDriver(engine: 'mysql' | 'postgres' | 'oracle', driver: object) {
  const manager = new DatabaseManager()
  Object.assign(manager, { drivers: { [engine]: driver } })
  return manager
}

function mountPostgresSession(idle = true) {
  const driver = new PostgresDriver()
  const target = { totalCount: 1, idleCount: idle ? 1 : 0, waitingCount: 0, end: vi.fn(async () => {}) }
  const maintenance = { query: vi.fn(async () => {}) }
  const session = { id: 'session', database: 'tenant', pools: new Map<string, object>([
    ['tenant', target],
    ['postgres', maintenance],
  ]), poolLastUsed: new Map() }
  Object.assign(driver, { sessions: new Map([['session', session]]) })
  return { driver, target, maintenance, session }
}

describe('database object deletion', () => {
  it('drops a PostgreSQL database from a maintenance pool after draining the idle target pool', async () => {
    const { driver, target, maintenance, session } = mountPostgresSession()
    const manager = withDriver('postgres', driver)
    await expect(manager.dropObject('session', { kind: 'database', database: 'tenant' }))
      .resolves.toEqual({ database: 'postgres' })
    expect(target.end).toHaveBeenCalledOnce()
    expect(maintenance.query).toHaveBeenCalledExactlyOnceWith('DROP DATABASE "tenant"')
    expect(target.end.mock.invocationCallOrder[0]).toBeLessThan(maintenance.query.mock.invocationCallOrder[0])
    expect(session.pools.has('tenant')).toBe(false)
  })

  it('leaves an in-use PostgreSQL target pool and a server-denied database intact', async () => {
    const { driver, target, maintenance, session } = mountPostgresSession(false)
    const manager = withDriver('postgres', driver)
    const drop = { kind: 'database', database: 'tenant' } as const
    await expect(manager.dropObject('session', drop)).rejects.toThrow()
    expect(target.end).not.toHaveBeenCalled()
    expect(maintenance.query).not.toHaveBeenCalled()
    target.idleCount = 1
    maintenance.query.mockRejectedValueOnce(new Error('other users are connected'))
    await expect(manager.dropObject('session', drop)).rejects.toThrow('other users are connected')
    expect(session.database).toBe('tenant')
    await expect(manager.dropObject('session', drop)).resolves.toEqual({ database: 'postgres' })
  })

  it('drops a MySQL default database and replaces its database-bound pool', async () => {
    const driver = new MySqlDriver()
    const previousPool = { end: vi.fn(async () => {}) }
    const session = {
      id: 'session',
      database: 'tenant',
      poolOptions: { database: 'TENANT' },
      pool: previousPool,
    }
    const query = vi.fn(async () => [[{ nameCase: 1 }], []])
    const end = vi.fn(async () => {})
    Object.assign(driver, {
      sessions: new Map([['session', session]]),
      openControlConnection: vi.fn(async () => ({ query, end })),
    })
    const manager = withDriver('mysql', driver)
    await expect(manager.dropObject('session', { kind: 'database', database: 'tenant' }))
      .resolves.toEqual({ database: null })
    expect(query).toHaveBeenLastCalledWith('DROP DATABASE `tenant`')
    expect(session.poolOptions.database).toBeUndefined()
    expect(session.pool).not.toBe(previousPool)
    expect(previousPool.end).toHaveBeenCalledOnce()
    expect(end).toHaveBeenCalledOnce()
    await session.pool.end()
  })

  it('uses exact PostgreSQL catalog identity and keeps the DDL outside editor transactions', async () => {
    const query = vi.fn(async () => {})
    const manager = withDriver('postgres', {
      engine: 'postgres',
      hasSession: () => true,
      getSession: () => ({ database: 'main' }),
      query,
    })
    const target = tableDropTarget('postgres', 'reports', {
      name: 'report.daily',
      type: 'table',
      engine: null,
      rows: null,
      comment: '',
      identity: { schema: 'public', name: 'report.daily' },
    })
    expect(target).not.toBeNull()
    await manager.dropObject('session', target!)
    expect(query).toHaveBeenCalledExactlyOnceWith('session', 'DROP TABLE "public"."report.daily"', {
      database: 'reports',
      maxRows: 1,
    })
  })

  it('blocks system targets and rejects an Oracle owner mismatch before issuing DDL', async () => {
    const query = vi.fn(async () => {})
    const dropDatabase = vi.fn(async () => {})
    const driver = { hasSession: () => true, query, dropDatabase }
    const mysql = withDriver('mysql', { ...driver, engine: 'mysql' })
    const postgres = withDriver('postgres', { ...driver, engine: 'postgres' })
    const oracle = withDriver('oracle', { ...driver, engine: 'oracle' })
    await expect(mysql.dropObject('s', { kind: 'database', database: 'mysql' })).rejects.toThrow()
    await expect(postgres.dropObject('s', { kind: 'database', database: 'postgres' })).rejects.toThrow()
    await expect(oracle.dropObject('s', { kind: 'database', database: 'REPORTS' })).rejects.toThrow()
    await expect(oracle.dropObject('s', { kind: 'table', database: 'REPORTS', schema: 'OTHER', table: 'LOG' }))
      .rejects.toThrow()
    expect(query).not.toHaveBeenCalled()
    expect(dropDatabase).not.toHaveBeenCalled()
  })
})
