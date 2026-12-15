import { Readable } from 'node:stream'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it, vi } from 'vitest'
import type { Callback, Stats } from 'ssh2'
import type { Session } from '../types'
import { sftpDownload, sftpUpload } from '../transfer/fileTransfer'
import { SftpSession } from './sftpSession'
import { RemoteConflict } from './remoteWrite'

function fixture(content = 'abc', mode = 0o755) {
  const files = new Map([['/x', { data: Buffer.from(content), mode, uid: 5, gid: 6 }]])
  const file = (path: string) => files.get(path)!
  const rename = vi.fn((from: string, to: string, done: Callback) => {
    files.set(to, file(from))
    files.delete(from)
    done()
  })
  const channel = {
    stat(path: string, done: (err?: Error, stats?: Partial<Stats>) => void) {
      if (!files.has(path)) return done(Object.assign(new Error('missing'), { code: 2 }))
      done(undefined, { ...file(path), isFile: () => true, size: file(path).data.length, mtime: 12 })
    },
    realpath: (path: string, done: (err: null, path: string) => void) => done(null, path),
    open(path: string, flag: string, attrs: { mode?: number }, done: (err: null, handle: Buffer) => void) {
      if (flag === 'wx') {
        expect(files.has(path)).toBe(false)
        files.set(path, { data: Buffer.alloc(0), mode: attrs.mode! & ~0o027, uid: 1, gid: 2 })
      } else {
        expect(flag).toBe('r+')
        expect(attrs.mode).toBeUndefined()
      }
      done(null, Buffer.from(path))
    },
    createReadStream(path: string, options?: { end: number }) {
      return Readable.from([file(path).data.subarray(0, options ? options.end + 1 : undefined)])
    },
    writeFile(path: string, data: Buffer, options: { mode: number; flag: string }, done: Callback) {
      expect(options).toEqual({ flag: 'wx', mode: 0o600 })
      files.set(path, { mode: options.mode, data, uid: 5, gid: 6 })
      done()
    },
    write: vi.fn((handle: Buffer, data: Buffer, _: number, length: number, position: number, done: Callback) => {
      const dest = file(handle.toString())
      dest.data = Buffer.concat([dest.data.subarray(0, position), data.subarray(0, length), dest.data.subarray(position + length)])
      done()
    }),
    close: (_: Buffer, done: Callback) => done(),
    fstat: (handle: Buffer, done: (err: null, attrs: unknown) => void) => done(null, file(handle.toString())),
    fsetstat: (handle: Buffer, attrs: Partial<Stats>, done: Callback) => {
      if (attrs.size !== undefined) {
        file(handle.toString()).data = file(handle.toString()).data.subarray(0, attrs.size)
        return done()
      }
      expect(handle.toString()).not.toBe('/x')
      Object.assign(file(handle.toString()), attrs)
      done()
    },
    rename,
    ext_openssh_rename: rename,
    unlink: (path: string, done: Callback) => { files.delete(path); done() },
  }
  const getSession = () => ({ sftp: channel } as unknown as Session)
  const api = new SftpSession(getSession)
  const deps = { getSession, activeTransfers: new Map(), destroyStreams: vi.fn() }
  return { files, file, api, channel, deps }
}

describe('remote file commits', () => {
  it.each([0o600, 0o644, 0o755])('preserves mode %i and ownership', async mode => {
    const { api, file } = fixture('abc', mode)
    await api.sftpWriteFile('s', '/x', '', 100)
    expect(file('/x')).toEqual({ data: Buffer.alloc(0), uid: 5, gid: 6, mode })
  })

  it('lets the server apply its umask to a new file', async () => {
    const { api, file } = fixture()
    await api.sftpWriteBuffer('s', '/new', Buffer.from([0, 255]))
    expect(file('/new')).toMatchObject({ mode: 0o640, data: Buffer.from([0, 255]) })
  })

  it.each(['write', 'rename'])('leaves the original intact after %s fails', async step => {
    const { api, file, channel, files } = fixture()
    if (step === 'write') channel.write.mockImplementationOnce((_, __, ___, ____, _____, done) => done(new Error('full')))
    else channel.rename.mockImplementationOnce((_, __, done) => done(Object.assign(new Error('unsupported'), { code: 8 })))
    await expect(api.sftpWriteBuffer('s', '/x', Buffer.from('new'))).rejects.toThrow(/full|原子替换|atomic replacement/)
    expect(file('/x').data.toString()).toBe('abc')
    expect(files.size).toBe(1)
  })

  it('keeps hard links together only on explicitly backed-up in-place saves', async () => {
    const { api, file, files, channel } = fixture()
    files.set('/link', file('/x'))
    const { revision } = await api.sftpReadEditorSnapshot('s', '/x', 100)
    const result = await api.sftpSaveEditor('s', '/x', 'a', { revision, backup: true, inPlace: true, backupDirectory: '/private' }, 100)
    expect(result.status).toBe('saved')
    if (result.status !== 'saved') throw new Error('Unexpected conflict')
    expect(result.backupPath).toMatch(/^\/private\/x\.liteconnect-backup-/)
    expect(file(result.backupPath!).data.toString()).toBe('abc')
    expect(file('/link').data.toString()).toBe('a')
    expect(channel.rename).not.toHaveBeenCalled()
  })

  it('rejects an upload when the approved destination digest differs', async () => {
    const { deps, file } = fixture()
    const dir = await mkdtemp(join(tmpdir(), 'sftp-approved-'))
    try {
      const local = join(dir, 'source')
      await writeFile(local, 'new')
      await expect(sftpUpload(deps, 's', local, '/x', 'id', vi.fn(), { expectedDigest: '0'.repeat(64) })).rejects.toBeInstanceOf(RemoteConflict)
      expect(file('/x').data.toString()).toBe('abc')
    } finally { await rm(dir, { recursive: true, force: true }) }
  })

  it('does not overwrite a file created during new-file approval', async () => {
    const { api, channel } = fixture()
    await expect(api.sftpWriteBuffer('s', '/x', Buffer.from('new'), 100, null)).rejects.toBeInstanceOf(RemoteConflict)
    expect(channel.write).not.toHaveBeenCalled()
  })

  it('reports a lost acknowledgement without claiming that the rename failed', async () => {
    const { api, channel } = fixture()
    channel.rename.mockImplementationOnce((_, __, done) => done(new Error('No response from server')))
    await expect(api.sftpWriteFile('s', '/x', 'next')).rejects.toThrow(/未确认|did not confirm/)
    expect(channel.rename).toHaveBeenCalledOnce()
  })

  it('reports the temporary path if cleanup fails', async () => {
    const { api, channel } = fixture()
    channel.unlink = (_, done) => done(new Error('offline'))
    channel.write.mockImplementationOnce((_, __, ___, ____, _____, done) => done(new Error('full')))
    await expect(api.sftpWriteFile('s', '/x', 'next')).rejects.toThrow(/full.*liteconnect-.*tmp/)
  })

  it('rejects the stale writer even for same-size, same-second edits', async () => {
    const { api, file } = fixture()
    const save = (next: string) => api.sftpWriteBuffer('s', '/x', Buffer.from(next), 100, Buffer.from('abc'))
    const results = await Promise.allSettled([save('Abc'), save('abC')])
    expect(results[0].status).toBe('fulfilled')
    expect(results[1]).toMatchObject({ status: 'rejected', reason: expect.any(RemoteConflict) })
    expect(file('/x').data.toString()).toBe('Abc')
  })

  it.each([true, false])('uploads without changing permissions (resume=%s)', async resume => {
    const { deps, file } = fixture()
    const dir = await mkdtemp(join(tmpdir(), 'sftp-upload-'))
    try {
      const local = join(dir, 'source')
      await writeFile(local, 'abcdef')
      await sftpUpload(deps, 's', local, '/x', 'id', vi.fn(), { resume })
      expect(file('/x')).toMatchObject({ data: Buffer.from('abcdef'), mode: 0o755, uid: 5, gid: 6 })
      expect(deps.activeTransfers.size).toBe(0)
    } finally { await rm(dir, { recursive: true, force: true }) }
  })

  it.each(['xyz', 'xy', 'xxxx'])('refuses incompatible resume content in both directions (%s)', async text => {
    const { deps, file } = fixture()
    const dir = await mkdtemp(join(tmpdir(), 'sftp-resume-'))
    try {
      const local = join(dir, 'other')
      await writeFile(local, text)
      await expect(sftpUpload(deps, 's', local, '/x', 'a', vi.fn(), { resume: true })).rejects.toThrow(/续传|Resume/)
      await expect(sftpDownload(deps, 's', '/x', local, 'b', vi.fn(), { resume: true })).rejects.toThrow(/续传|Resume/)
      expect(await readFile(local, 'utf8')).toBe(text)
      expect(file('/x').data.toString()).toBe('abc')
      expect(deps.activeTransfers.size).toBe(0)
    } finally { await rm(dir, { recursive: true, force: true }) }
  })
})
