import { t } from '../../i18n'
import type { Session } from '../types'
import { createHash, randomUUID } from 'node:crypto'
import type { Callback, SFTPWrapper, Stats } from 'ssh2'

export function request(run: (done: Callback) => void): Promise<void> {
  return new Promise((resolve, reject) => run(err => err ? reject(err) : resolve()))
}

export function remoteStat(sftp: SFTPWrapper, path: string): Promise<Stats | undefined> {
  return new Promise((resolve, reject) => sftp.stat(path, (err, stats) => {
    if (!err) resolve(stats)
    else if (Number((err as NodeJS.ErrnoException).code) === 2) resolve(undefined)
    else reject(err)
  }))
}

function canonical(sftp: SFTPWrapper, path: string): Promise<string> {
  return new Promise((resolve, reject) => sftp.realpath(path, (err, name) => err ? reject(err) : resolve(name)))
}

export function openRemote(sftp: SFTPWrapper, path: string, flag: 'wx' | 'r+', mode?: number): Promise<Buffer> {
  return new Promise((resolve, reject) => sftp.open(path, flag, flag === 'wx' ? { mode } : {}, (err, handle) => err ? reject(err) : resolve(handle)))
}

export function writeChunk(sftp: SFTPWrapper, handle: Buffer, data: Buffer, position: number) {
  return request(done => sftp.write(handle, data, 0, data.length, position, done))
}

// Multiple tabs can use different SFTP channels to edit the same remote file.
const writers = new Map<string, Promise<void>>()

export async function withRemoteWriter(session: Session, path: string, run: () => Promise<void>) {
  const key = JSON.stringify([session.verifiedEndpoint?.fingerprint ?? session.connectionId, path])
  const pending = (writers.get(key) ?? Promise.resolve()).catch(() => {}).then(run).catch(error => {
    if (Number(error?.code) === 3) throw new Error(t('sftp.atomicDenied'))
    throw error
  })
  writers.set(key, pending)
  try { await pending } finally {
    if (writers.get(key) === pending) writers.delete(key)
  }
}

export class RemoteConflict extends Error {
  constructor() { super(t('sftp.changedBeforeSave')) }
}

async function checkContents(sftp: SFTPWrapper, path: string, expected: Buffer | string) {
  if (typeof expected === 'string') {
    const hash = createHash('sha256')
    for await (const chunk of sftp.createReadStream(path)) hash.update(chunk)
    if (hash.digest('hex') !== expected) throw new RemoteConflict()
    return
  }
  let offset = 0
  for await (const chunk of sftp.createReadStream(path)) {
    const data = chunk as Buffer
    if (!data.equals(expected.subarray(offset, offset + data.length))) throw new RemoteConflict()
    offset += data.length
  }
  if (offset !== expected.length) throw new RemoteConflict()
}

// Call under withRemoteWriter. Never fall back to unlink + rename or truncation.
export async function replaceRemote(
  sftp: SFTPWrapper, path: string, original: Stats | undefined, size: number,
  write: (handle: Buffer) => Promise<void>, expected?: Buffer | string | null, beforeCommit?: () => void,
) {
  if (expected === null && original) throw new RemoteConflict()
  if (typeof expected === 'string' && !original) throw new RemoteConflict()
  if (Buffer.isBuffer(expected) && original?.size !== expected.length) throw new RemoteConflict()
  const target = original ? await canonical(sftp, path) : path
  if (original) {
    if (!original.isFile() || (original.mode & 0o7000) ||
        ![original.uid, original.gid, original.mode].every(Number.isInteger)) {
      throw new Error(t('sftp.unsafeAttrs'))
    }
    // Directory rename rights alone must not bypass the original file's write check.
    const check = await openRemote(sftp, target, 'r+')
    await request(done => sftp.close(check, done))
  }
  const temp = target.slice(0, target.lastIndexOf('/') + 1) + '.liteconnect-' + randomUUID() + '.tmp'
  let committing = false
  const handle = await openRemote(sftp, temp, 'wx', original ? 0o600 : 0o666)
  try {
    try {
      await write(handle)
      if (original) {
        // Update the open temporary file, never a path that may have been replaced.
        const staged = await new Promise<Stats>((resolve, reject) => {
          sftp.fstat(handle, (error, attrs) => error ? reject(error) : resolve(attrs))
        })
        const { uid, gid, mode } = original
        const owner = staged.uid !== uid || staged.gid !== gid ? { uid, gid } : {}
        await request(done => sftp.fsetstat(handle, { ...owner, mode: mode & 0o777 }, done))
      }
    } finally {
      await request(done => sftp.close(handle, done))
    }
    const staged = await remoteStat(sftp, temp)
    if (staged?.size !== size) throw new Error(t('sftp.incompleteWrite'))
    if (original) {
      if (staged.uid !== original.uid || staged.gid !== original.gid ||
          (staged.mode & 0o7777) !== (original.mode & 0o7777)) {
        throw new Error(t('sftp.unsafeAttrs'))
      }
      const latest = await remoteStat(sftp, path)
      if (!latest || latest.size !== original.size || latest.mtime !== original.mtime ||
          latest.uid !== original.uid || latest.gid !== original.gid || latest.mode !== original.mode ||
          await canonical(sftp, path) !== target) throw new RemoteConflict()
      if (expected) await checkContents(sftp, target, expected)
      beforeCommit?.()
      committing = true
      await request(done => sftp.ext_openssh_rename(temp, target, done))
    } else {
      beforeCommit?.()
      committing = true
      await request(done => sftp.rename(temp, target, done))
    }
  } catch (error) {
    const code = Number((error as NodeJS.ErrnoException)?.code)
    const detail = error instanceof Error ? error.message : String(error)
    const unsupported = committing && (code === 8 || detail.includes('does not support this extended request'))
    if (committing && !unsupported && ![2, 3, 4, 5, 11].includes(code)) {
      // A lost reply cannot distinguish an applied rename from an interrupted one.
      throw new Error(t('sftp.commitUnknown', { path: temp }))
    }
    const failure = unsupported ? new Error(t('sftp.atomicUnsupported'))
      : code === 3 ? new Error(t('sftp.atomicDenied')) : error
    try {
      await request(done => sftp.unlink(temp, done))
    } catch (cleanup) {
      if (Number((cleanup as NodeJS.ErrnoException)?.code) !== 2) {
        throw new Error((failure instanceof Error ? failure.message : detail) + ' ' + t('sftp.cleanupFailed', { path: temp }))
      }
    }
    throw failure
  }
}
