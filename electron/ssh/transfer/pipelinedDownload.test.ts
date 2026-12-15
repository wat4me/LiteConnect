import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { Readable } from 'node:stream'
import { describe, expect, it, vi } from 'vitest'
import type { SFTPWrapper } from 'ssh2'
import { TransferCancelledError } from '../../../shared/transferCancellation'
import type { Session } from '../types'
import { TransferRunner } from './transferRunner'

const chunkBytes = 31 * 1024
const data = Buffer.alloc(2 * 1024 * 1024 + 19)
for (let offset = 0; offset < data.length; offset++) data[offset] = offset % 251

function makeRemote(reportedSize = data.length) {
  const handle = Buffer.from('fixture')
  let active = 0
  let peak = 0
  const positions: number[] = []
  const replied: number[] = []
  const firstBatch = Promise.withResolvers<void>()
  const close = vi.fn((_file: Buffer, done: () => void) => setImmediate(done))
  const createReadStream = vi.fn((_path: string, options: { start?: number; end?: number }) =>
    Readable.from([data.subarray(options.start ?? 0, options.end == null ? undefined : options.end + 1)]))
  const sftp = {
    stat: (_path: string, done: (error: null, stats: { size: number }) => void) => done(null, { size: reportedSize }),
    open: (_path: string, _mode: string, done: (error: null, file: Buffer) => void) => {
      setImmediate(() => done(null, handle))
    },
    read: (_file: Buffer, buffer: Buffer, offset: number, length: number, position: number, done: (error: null, bytes: number) => void) => {
      positions.push(position)
      peak = Math.max(peak, ++active)
      if (peak === 32) firstBatch.resolve()
      const reply = () => {
        active--
        replied.push(position)
        const bytes = position >= data.length ? 0 : data.copy(buffer, offset, position, position + Math.min(length, 17_000))
        done(null, bytes)
      }
      if (positions.length === 1) setTimeout(reply, 10)
      else setImmediate(reply)
    },
    close,
    createReadStream,
  }
  const session = { sftp: sftp as unknown as SFTPWrapper } as Session
  const runner = new TransferRunner(() => session, {
    initSftp: async () => {},
    sftpReaddir: async () => [],
    sftpExists: async () => false,
    sftpMkdir: async () => {},
  })
  return { runner, sftp, positions, replied, firstBatch: firstBatch.promise, peak: () => peak }
}

describe('pipelined SFTP downloads', () => {
  it.each([-7, 7])('resumes with short, out-of-order reads when stat size differs by %d bytes', async sizeDelta => {
    const dir = await mkdtemp(join(tmpdir(), 'liteconnect-sftp-test-'))
    try {
      const output = join(dir, 'download')
      const offset = 43
      await writeFile(output, data.subarray(0, offset))
      const remote = makeRemote(data.length + sizeDelta)
      const progress: number[] = []
      await remote.runner.sftpDownload('session', '/file', output, 'transfer', bytes => progress.push(bytes), { resume: true })
      expect((await readFile(output)).equals(data)).toBe(true)
      expect(remote.peak()).toBe(32)
      expect(remote.positions[0]).toBe(offset)
      expect(remote.replied[0]).toBe(offset + chunkBytes)
      expect(progress[0]).toBe(offset)
      expect(progress.at(-1)).toBe(data.length)
      expect(progress.every((bytes, index) => index === 0 || bytes > progress[index - 1])).toBe(true)
      expect(remote.sftp.close).toHaveBeenCalledOnce()
      expect(remote.sftp.createReadStream).toHaveBeenCalledWith('/file', { start: 0, end: offset - 1 })
    } finally {
      await rm(dir, { recursive: true, force: true })
    }
  })

  it('verifies a large prefix with pipelined reads bounded to the partial length', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'liteconnect-resume-'))
    try {
      const output = join(dir, 'partial')
      const size = 1200000
      await writeFile(output, data.subarray(0, size))
      const remote = makeRemote()
      await remote.runner.sftpDownload('session', '/file', output, 'transfer', () => {}, { resume: true })
      expect(remote.peak()).toBe(32)
      expect(Math.max(...remote.positions)).toBeLessThan(size)
      expect((await readFile(output)).equals(data)).toBe(true)
    } finally {
      await rm(dir, { recursive: true, force: true })
    }
  })

  it.each([true, false])('cancels with reads in flight and observes keepPartial=%s', async keepPartial => {
    const dir = await mkdtemp(join(tmpdir(), 'liteconnect-sftp-test-'))
    try {
      const output = join(dir, 'download')
      const concurrentOutput = join(dir, 'concurrent')
      const remote = makeRemote()
      await writeFile(output, data.subarray(0, 43))
      const task = remote.runner.sftpDownload('session', '/file', output, 'transfer', bytes => {
        if (bytes >= chunkBytes * 2) remote.runner.cancelTransfer('transfer')
      }, { keepPartial, resume: true })
      const rejected = expect(task).rejects.toBeInstanceOf(TransferCancelledError)
      await remote.firstBatch
      await remote.runner.sftpDownload('session', '/file', concurrentOutput, 'concurrent', () => {})
      await rejected
      if (keepPartial) {
        const partial = await readFile(output)
        expect(partial.length).toBeGreaterThan(0)
        expect(partial.length).toBeLessThan(data.length)
        expect(partial.equals(data.subarray(0, partial.length))).toBe(true)
      } else {
        await expect(readFile(output)).rejects.toMatchObject({ code: 'ENOENT' })
      }
      expect(remote.sftp.createReadStream).toHaveBeenCalledTimes(2)
      expect(remote.sftp.close).toHaveBeenCalledOnce()
      expect(remote.runner.map.size).toBe(0)
    } finally {
      await rm(dir, { recursive: true, force: true })
    }
  })

  it('closes a remote handle that arrives after cancellation without issuing reads', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'liteconnect-sftp-test-'))
    try {
      const output = join(dir, 'download')
      const remote = makeRemote()
      const openRequest = Promise.withResolvers<(error: null, file: Buffer) => void>()
      remote.sftp.open = (_path, _mode, done) => { openRequest.resolve(done) }
      const download = remote.runner.sftpDownload('session', '/file', output, 'transfer', () => {}, { keepPartial: false })
      const completeOpen = await openRequest.promise
      expect(remote.runner.cancelTransfer('transfer')).toBe(true)
      await expect(download).rejects.toBeInstanceOf(TransferCancelledError)
      const handle = Buffer.from('late')
      completeOpen(null, handle)
      await vi.waitFor(() => expect(remote.sftp.close).toHaveBeenCalledWith(handle, expect.any(Function)))
      expect(remote.positions).toEqual([])
      await expect(readFile(output)).rejects.toMatchObject({ code: 'ENOENT' })
    } finally {
      await rm(dir, { recursive: true, force: true })
    }
  })
})
