import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { beforeAll, expect, it } from 'vitest'
import { parseLiteralAndChain } from './bashParser'
import { DIRECTORY_APPROVAL_MISMATCH_EXIT, DIRECTORY_APPROVAL_READY, directoryApprovalCommand, directoryOperation, directoryRule } from './directoryApprovals'

const approved = 'cd /srv/demo/reports && mkdir -p 2026-11 && ls -ld 2026-11'
const fromCommand = async (command: string) => directoryOperation(await parseLiteralAndChain(command) ?? [])

beforeAll(async () => { expect(await parseLiteralAndChain(approved)).toBeDefined() })

it('extracts one fixed parent and a single variable child from both supported mkdir forms', async () => {
  expect(await fromCommand(approved)).toEqual({ parent: '/srv/demo/reports', child: '2026-11', checks: ['ls'] })
  expect(await fromCommand('mkdir -p /srv/demo/reports/2026-12 && stat /srv/demo/reports/2026-12'))
    .toEqual({ parent: '/srv/demo/reports', child: '2026-12', checks: ['stat'] })
})

it.each([
  'test -d /srv/demo && mkdir -p /srv/demo/reports/2026-11',
  'cd /srv/demo/reports && mkdir -p sub/descendant',
  'cd /srv/demo/reports && mkdir -p ../outside',
  'cd /srv/demo/reports && mkdir -p -other',
  'cd /srv/demo/../reports && mkdir -p 2026-11',
  'cd /srv/demo/reports && mkdir -p 2026-11 second',
  'cd /srv/demo/reports && mkdir -m 755 2026-11',
  'cd /srv/demo/reports && mkdir -p "$OTHER"',
  'cd /srv/demo/reports && mkdir -p 2026-11 && touch marker',
  'cd /srv/demo/reports && mkdir -p 2026-11 && ls -ld /different',
  'cd /srv/demo/reports && mkdir -p 2026-11 > output.log',
])('defers to ordinary approval for %s', async command => {
  expect(await fromCommand(command)).toBeUndefined()
})

it('keeps rules across reconnects but separates saved profiles, host keys, accounts and parent paths', () => {
  const endpoint = { host: 'reports.example.test', port: 22, username: 'ops', fingerprint: 'SHA256:reports' }
  const session = { sessionId: 'a', connectionId: 'reports', connectionName: 'Reports', generation: 1, hasSftp: false, verifiedEndpoint: endpoint }
  const parent = '/srv/demo/reports'
  const id = directoryRule(session, parent)?.id
  expect(id).toBeTruthy()
  expect(directoryRule({ ...session, sessionId: 'b', generation: 2 }, parent)?.id).toBe(id)
  expect(directoryRule({ ...session, connectionId: 'another' }, parent)?.id).not.toBe(id)
  expect(directoryRule({ ...session, verifiedEndpoint: { ...endpoint, fingerprint: 'SHA256:different' } }, parent)?.id).not.toBe(id)
  expect(directoryRule({ ...session, verifiedEndpoint: { ...endpoint, username: 'reader' } }, parent)?.id).not.toBe(id)
  expect(directoryRule(session, '/srv/other')?.id).not.toBe(id)
  expect(directoryRule({ ...session, verifiedEndpoint: undefined }, parent)).toBeUndefined()
})

const sh = process.env.LITECONNECT_TEST_SH || '/bin/sh'

it.skipIf(!existsSync(sh))('runs the remote guard, then creates exactly one directory', () => {
  const parent = execFileSync(sh, ['-c', 'dir=$(command -p mktemp -d) && cd -P "$dir" && pwd -P'], { encoding: 'utf8' }).trim()
  const operation = { parent, child: 'reports', checks: [] }
  const run = (command: string) => spawnSync(sh, ['-c', command], { encoding: 'utf8' })
  try {
    const probe = run(directoryApprovalCommand(operation, true))
    expect(probe.status, probe.stderr).toBe(0)
    expect(probe.stdout.trim()).toBe(DIRECTORY_APPROVAL_READY)
    const create = run(directoryApprovalCommand(operation, false))
    expect(create.status, create.stderr).toBe(0)
    expect(run(directoryApprovalCommand(operation, false)).status).toBe(0)
    const missing = run(directoryApprovalCommand({ ...operation, parent: `${parent}/missing` }, false))
    expect(missing.status).toBe(DIRECTORY_APPROVAL_MISMATCH_EXIT)
  } finally {
    execFileSync(sh, ['-c', 'if [ -d "$1/reports" ]; then command -p rmdir "$1/reports"; fi; command -p rmdir "$1"', 'cleanup', parent])
  }
})
