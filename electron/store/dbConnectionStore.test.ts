import { beforeEach, expect, it, vi } from 'vitest'
import type { DbConnection } from '../db/types'
import { DbConnectionStore } from './dbConnectionStore'

const state = vi.hoisted(() => ({
  rows: [] as DbConnection[],
  writeError: false,
}))

vi.mock('./appDatabase', () => ({
  COLLECTIONS: { dbConnections: 'dbConnections' },
  getAppDatabase: () => ({
    getCollection: () => structuredClone(state.rows),
    replaceCollection: (_name: string, rows: DbConnection[]) => {
      if (state.writeError) throw new Error('Write failed')
      state.rows = structuredClone(rows)
    },
  }),
}))

vi.mock('./storedSecrets', () => ({
  decryptStoredSecret: vi.fn(),
  encryptStoredSecret: vi.fn(async (password: string) => password),
}))

const connection: DbConnection = {
  id: 'conn-1',
  name: 'Primary',
  engine: 'mysql',
  host: 'localhost',
  port: 3306,
  username: 'user',
  password: 'stored-secret',
  encrypted: true,
  database: 'login_db',
  ssl: false,
  createdAt: 10,
  updatedAt: 20,
}

beforeEach(() => {
  state.rows = [
    { ...connection },
    { ...connection, id: 'conn-2', name: 'Other' },
  ]
  state.writeError = false
})

async function loadStore() {
  const store = new DbConnectionStore()
  await store.init()
  return store
}

it('persists a query default per connection without replacing the login database or credentials', async () => {
  const store = await loadStore()
  const saved = await store.setDefaultQueryDatabase(connection.id, connection.updatedAt, 'reporting')
  expect(saved).toMatchObject({ database: 'login_db', defaultQueryDatabase: 'reporting', password: '', updatedAt: 20 })
  expect(state.rows[0].password).toBe('stored-secret')
  const reloaded = await loadStore()
  expect(reloaded.getConnection(connection.id)?.defaultQueryDatabase).toBe('reporting')
  expect(reloaded.getConnection('conn-2')?.defaultQueryDatabase).toBeUndefined()

  await reloaded.setDefaultQueryDatabase(connection.id, connection.updatedAt, null)
  expect((await loadStore()).getConnection(connection.id)?.defaultQueryDatabase).toBeUndefined()
})

it('keeps the previous default if a write fails or the profile has been edited', async () => {
  const store = await loadStore()
  await store.setDefaultQueryDatabase(connection.id, connection.updatedAt, 'reporting')
  state.writeError = true
  await expect(store.setDefaultQueryDatabase(connection.id, connection.updatedAt, 'archive')).rejects.toThrow('Write failed')
  state.writeError = false
  await expect(store.setDefaultQueryDatabase(connection.id, connection.updatedAt - 1, 'archive')).rejects.toThrow()
  expect(store.getConnection(connection.id)?.defaultQueryDatabase).toBe('reporting')
  expect(state.rows[0].defaultQueryDatabase).toBe('reporting')
})

it('clears a dropped query default and preserves the other connection settings', async () => {
  const store = await loadStore()
  const saved = await store.setDefaultQueryDatabase(connection.id, connection.updatedAt, 'reporting')
  await store.clearDroppedDefault(saved, 'reporting')
  expect(store.getConnection(connection.id)?.defaultQueryDatabase).toBeUndefined()
  expect(store.getConnection(connection.id)?.database).toBe('login_db')
})

it('round-trips an Oracle schema default independently from the service name', async () => {
  state.rows = [{ ...connection, engine: 'oracle', port: 1521, database: 'service_name' }]
  const store = await loadStore()
  await store.setDefaultQueryDatabase(connection.id, connection.updatedAt, 'REPORTING')
  const payload = await store.getConnectionsForExport()
  const imported = await store.importConnections(payload.connections, { skipExisting: false })
  expect(imported.imported).toBe(1)
  const reloaded = await loadStore()
  expect(reloaded.getConnections().find((entry) => entry.id !== connection.id))
    .toMatchObject({ engine: 'oracle', database: 'service_name', defaultQueryDatabase: 'REPORTING' })
})
