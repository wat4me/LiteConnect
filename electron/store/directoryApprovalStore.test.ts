import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { expect, it, vi } from 'vitest'
import { AppDatabase } from './appDatabase'
import { directoryApprovalStore } from './directoryApprovalStore'

let database: AppDatabase
vi.mock('./appDatabase', async importOriginal => ({
  ...await importOriginal<typeof import('./appDatabase')>(),
  getAppDatabase: () => database,
}))

it('keeps directory approvals after reopening SQLite and persists revocation', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'liteconnect-directory-approvals-'))
  const path = join(directory, 'rules.sqlite')
  const rule = { id: 'a'.repeat(64), connectionName: 'Reports', host: 'reports.example.test', port: 22, username: 'ops', parent: '/srv/reports', createdAt: 10 }
  database = new AppDatabase(path)
  try {
    directoryApprovalStore.save(rule)
    directoryApprovalStore.save({ ...rule, createdAt: 20 })
    database.close()
    database = new AppDatabase(path)
    expect(directoryApprovalStore.list()).toEqual([rule])
    expect(directoryApprovalStore.has(rule.id)).toBe(true)
    directoryApprovalStore.revoke(rule.id)
    database.close()
    database = new AppDatabase(path)
    expect(directoryApprovalStore.list()).toEqual([])
    expect(directoryApprovalStore.has(rule.id)).toBe(false)
  } finally {
    database.close()
    await rm(directory, { recursive: true })
  }
})
