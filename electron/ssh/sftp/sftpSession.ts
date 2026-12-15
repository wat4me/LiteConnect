import { openRemote, request, RemoteConflict, remoteStat, replaceRemote, withRemoteWriter, writeChunk } from './remoteWrite'
import { createHash, randomUUID } from 'node:crypto'
import type { SftpEditorSnapshot, SftpEditorSaveOptions, SftpEditorSaveResult } from '../../../shared/types/sftp'
import type { ClientChannel, SFTPWrapper } from 'ssh2'
import type { FileEntry, Session } from '../types'
import { shellQuote } from '../shellQuote'
import { t } from '../../i18n'

/** Raw result of a remote command; stdout and stderr are kept apart. */
export type ExecOutput = {
  code: number | null
  signal: string | null
  stdout: string
  stderr: string
}

export function execFailureMessage(out: ExecOutput): string {
  const detail = out.stderr.trim() || out.stdout.trim()
  if (detail) return detail
  if (out.signal) return `Command terminated by signal ${out.signal}`
  return `Command exited with code ${out.code}`
}

/** Strict UTF-8 decode; null when the bytes are not valid UTF-8 or contain NUL (binary). */
function decodeUtf8Text(buffer: Buffer): string | null {
  if (buffer.includes(0)) return null
  try {
    // Keep a BOM in the text so saving writes it back unchanged.
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(buffer)
  } catch {
    return null
  }
}

export class SftpSession {
  private editorSaves = new Map<string, Promise<SftpEditorSaveResult>>()
  private sftpInitPromises = new Map<string, Promise<void>>()

  constructor(private getSession: (sessionId: string) => Session | undefined) {}

  clearInitPromise(sessionId: string) {
    this.sftpInitPromises.delete(sessionId)
  }

  async initSftp(sessionId: string): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session) throw new Error(t('sftp.sessionNotFound'))
    if (session.sftp) return

    const existing = this.sftpInitPromises.get(sessionId)
    if (existing) return existing

    const promise = new Promise<void>((resolve, reject) => {
      session.client.sftp((err, sftp) => {
        if (err) {
          reject(new Error(`SFTP init error: ${err.message}`))
        } else {
          session.sftp = sftp
          this.watchSftpChannel(session, sftp)
          resolve()
        }
      })
    })
    this.sftpInitPromises.set(sessionId, promise)
    try {
      await promise
    } finally {
      // The ssh2 callback is normally asynchronous, but test doubles and other
      // clients may invoke it synchronously. Clear only after the promise has
      // been registered, and never delete a newer in-flight initialization.
      if (this.sftpInitPromises.get(sessionId) === promise) {
        this.sftpInitPromises.delete(sessionId)
      }
    }
  }

  /** Drop the channel reference once it dies so the next call re-opens it instead of failing forever. */
  private watchSftpChannel(session: Session, sftp: SFTPWrapper) {
    const forget = () => {
      if (session.sftp === sftp) session.sftp = undefined
    }
    sftp.once('close', forget)
    sftp.once('end', forget)
    sftp.on('error', forget)
  }

  private classifyReaddirEntry(entry: {
    longname?: string
    attrs?: {
      mode?: number
      isDirectory?: () => boolean
      isSymbolicLink?: () => boolean
    }
  }): { isDirectory: boolean; isSymlink: boolean; permissions: string } {
    const longname = entry.longname || ''
    const firstChar = longname[0] || ''
    const attrs = entry.attrs
    const mode = attrs?.mode

    let isSymlink = false
    let isDirectory = false

    if (attrs && typeof attrs.isSymbolicLink === 'function' && typeof attrs.isDirectory === 'function') {
      isSymlink = attrs.isSymbolicLink()
      isDirectory = attrs.isDirectory()
    } else if (typeof mode === 'number') {
      const type = mode & 0o170000
      isSymlink = type === 0o120000 // S_IFLNK
      isDirectory = type === 0o040000 // S_IFDIR
    } else {
      isSymlink = firstChar === 'l'
      isDirectory = firstChar === 'd'
    }

    if (!isDirectory && !isSymlink) {
      if (firstChar === 'd') isDirectory = true
      else if (firstChar === 'l') isSymlink = true
    }

    const permissions =
      longname.length >= 10
        ? longname.substring(0, 10)
        : this.formatModeString(mode, isDirectory, isSymlink)

    return { isDirectory, isSymlink, permissions }
  }

  private formatModeString(
    mode: number | undefined,
    isDirectory: boolean,
    isSymlink: boolean,
  ): string {
    const typeChar = isDirectory ? 'd' : isSymlink ? 'l' : '-'
    if (typeof mode !== 'number') return `${typeChar}---------`
    const bits = mode & 0o777
    const rwx = (n: number) =>
      `${n & 4 ? 'r' : '-'}${n & 2 ? 'w' : '-'}${n & 1 ? 'x' : '-'}`
    return `${typeChar}${rwx((bits >> 6) & 7)}${rwx((bits >> 3) & 7)}${rwx(bits & 7)}`
  }

  private sftpStatIsDirectory(sftp: SFTPWrapper, remotePath: string): Promise<boolean> {
    return new Promise((resolve) => {
      sftp.stat(remotePath, (err, stats) => {
        if (err || !stats) {
          resolve(false)
          return
        }
        try {
          resolve(!!stats.isDirectory())
        } catch {
          resolve(false)
        }
      })
    })
  }

  async sftpReaddir(sessionId: string, remotePath: string): Promise<FileEntry[]> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))
    const sftp = session.sftp

    return new Promise((resolve, reject) => {
      sftp.readdir(remotePath, (err, list) => {
        if (err) {
          reject(new Error(`Readdir error: ${err.message}`))
          return
        }

        void (async () => {
          try {
            const entries: FileEntry[] = await Promise.all(
              list.map(async (entry) => {
                const classified = this.classifyReaddirEntry(entry)
                const entryPath =
                  remotePath === '/' ? `/${entry.filename}` : `${remotePath}/${entry.filename}`

                let isDirectory = classified.isDirectory
                if (classified.isSymlink && !isDirectory) {
                  isDirectory = await this.sftpStatIsDirectory(sftp, entryPath)
                }

                return {
                  name: entry.filename,
                  path: entryPath,
                  isDirectory,
                  isSymlink: classified.isSymlink,
                  size: entry.attrs.size || 0,
                  modifyTime: (entry.attrs.mtime || 0) * 1000,
                  permissions: classified.permissions,
                }
              }),
            )

            entries.sort((a, b) => {
              if (a.name === '..' || a.name === '.') return -1
              if (b.name === '..' || b.name === '.') return 1
              if (a.isDirectory && !b.isDirectory) return -1
              if (!a.isDirectory && b.isDirectory) return 1
              return a.name.localeCompare(b.name)
            })

            resolve(entries)
          } catch (mapErr: any) {
            reject(new Error(`Readdir error: ${mapErr?.message || mapErr}`))
          }
        })()
      })
    })
  }

  async sftpRealpath(sessionId: string, remotePath: string): Promise<string> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    return new Promise((resolve, reject) => {
      session.sftp!.realpath(remotePath, (err, absPath) => {
        if (err) {
          reject(new Error(`Realpath error: ${err.message}`))
        } else {
          resolve(absPath)
        }
      })
    })
  }

  async sftpExists(sessionId: string, remotePath: string, directoryOnly = false): Promise<boolean> {
    if (directoryOnly) await this.initSftp(sessionId)
    const session = this.getSession(sessionId)
    if (!session?.sftp) return Promise.reject(new Error(t('sftp.notInitialized')))
    if (directoryOnly) return this.sftpStatIsDirectory(session.sftp, remotePath)
    return new Promise((resolve, reject) => {
      session.sftp!.lstat(remotePath, (err) => {
        if (!err) resolve(true)
        // Only NO_SUCH_FILE means absent. Permission/connection failures must
        // not turn into permission to overwrite a file we could not inspect.
        else if ((err as Error & { code?: number }).code === 2) resolve(false)
        else reject(err)
      })
    })
  }

  async sftpExtractArchive(
    sessionId: string,
    remotePath: string,
    timeoutMs = 120000,
  ): Promise<string> {
    const session = this.getSession(sessionId)
    if (!session) throw new Error(t('sftp.sessionNotFound'))

    const fileName = remotePath.split('/').pop() || remotePath
    const lower = fileName.toLowerCase()
    let kind: 'targz' | 'tarbz2' | 'tarxz' | 'tar' | 'zip' | '7z' | 'gz' | null = null
    if (lower.endsWith('.tar.gz') || lower.endsWith('.tgz')) kind = 'targz'
    else if (lower.endsWith('.tar.bz2') || lower.endsWith('.tbz2') || lower.endsWith('.tbz')) kind = 'tarbz2'
    else if (lower.endsWith('.tar.xz') || lower.endsWith('.txz')) kind = 'tarxz'
    else if (lower.endsWith('.tar')) kind = 'tar'
    else if (lower.endsWith('.zip')) kind = 'zip'
    else if (lower.endsWith('.7z')) kind = '7z'
    else if (lower.endsWith('.gz')) kind = 'gz'
    if (!kind) throw new Error(t('sftp.unsupportedArchive'))

    const parent = remotePath.includes('/')
      ? remotePath.slice(0, remotePath.lastIndexOf('/')) || '/'
      : '.'
    const quotedFile = shellQuote(remotePath)
    const quotedDir = shellQuote(parent)

    let cmd: string
    switch (kind) {
      case 'targz':
        cmd = `cd -- ${quotedDir} && tar -xzf ${quotedFile}`
        break
      case 'tarbz2':
        cmd = `cd -- ${quotedDir} && tar -xjf ${quotedFile}`
        break
      case 'tarxz':
        cmd = `cd -- ${quotedDir} && tar -xJf ${quotedFile}`
        break
      case 'tar':
        cmd = `cd -- ${quotedDir} && tar -xf ${quotedFile}`
        break
      case 'zip':
        cmd = `cd -- ${quotedDir} && unzip -o ${quotedFile}`
        break
      case '7z':
        cmd = `cd -- ${quotedDir} && 7z x -y ${quotedFile}`
        break
      case 'gz':
        cmd = `cd -- ${quotedDir} && gunzip -k -f ${quotedFile}`
        break
    }

    const out = await this.execRaw(sessionId, cmd, timeoutMs)
    // Warnings after a complete extraction: unzip / 7z exit 1, gzip exits 2 (1 is a real error).
    const tolerated = kind === 'zip' || kind === '7z' ? [0, 1] : kind === 'gz' ? [0, 2] : [0]
    if (out.signal || (out.code !== null && !tolerated.includes(out.code))) {
      throw new Error(execFailureMessage(out))
    }
    return `${out.stdout}${out.stderr}`.trim()
  }

  async sftpReadFileRange(
    sessionId: string,
    remotePath: string,
    offset: number,
    length: number,
  ): Promise<{ buffer: Buffer; size: number; eof: boolean }> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))
    if (!Number.isFinite(offset) || offset < 0) throw new Error('Invalid read offset')
    if (!Number.isFinite(length) || length <= 0) throw new Error('Invalid read length')

    const stats = await this.sftpStat(sessionId, remotePath)
    const size = typeof stats.size === 'number' && Number.isFinite(stats.size) ? stats.size : 0
    if (offset >= size) {
      return { buffer: Buffer.alloc(0), size, eof: true }
    }
    const end = Math.min(size, offset + length) - 1
    return new Promise((resolve, reject) => {
      const chunks: Buffer[] = []
      let total = 0
      const stream = session.sftp!.createReadStream(remotePath, { start: offset, end })
      let settled = false
      const finish = (err?: Error) => {
        if (settled) return
        settled = true
        if (err) {
          try {
            stream.destroy()
          } catch {}
          reject(err)
        } else {
          const buffer = Buffer.concat(chunks)
          resolve({ buffer, size, eof: offset + buffer.length >= size })
        }
      }
      stream.on('data', (chunk: Buffer) => {
        total += chunk.length
        if (total > length) {
          finish(new Error(t('sftp.fileTooLarge', { maxBytes: length })))
          return
        }
        chunks.push(chunk)
      })
      stream.on('end', () => finish())
      stream.on('error', (err: Error) => finish(err))
    })
  }

  async sftpReadFile(sessionId: string, remotePath: string, maxBytes = 5 * 1024 * 1024): Promise<string> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    const stats = await this.sftpStat(sessionId, remotePath)
    if (typeof stats.size === 'number' && stats.size > maxBytes) {
      throw new Error(t('sftp.fileTooLargeWithSize', { size: stats.size, maxBytes }))
    }

    return new Promise((resolve, reject) => {
      const chunks: Buffer[] = []
      let total = 0
      const stream = session.sftp!.createReadStream(remotePath)
      let settled = false
      const finish = (err?: Error) => {
        if (settled) return
        settled = true
        if (err) {
          try {
            stream.destroy()
          } catch {}
          reject(err)
        } else {
          const text = decodeUtf8Text(Buffer.concat(chunks))
          if (text === null) reject(new Error(t('sftp.notUtf8Text')))
          else resolve(text)
        }
      }
      stream.on('data', (chunk: Buffer) => {
        total += chunk.length
        if (total > maxBytes) {
          finish(new Error(t('sftp.fileTooLarge', { maxBytes })))
          return
        }
        chunks.push(chunk)
      })
      stream.on('end', () => finish())
      stream.on('error', (err: Error) => finish(err))
    })
  }

  async sftpReadEditorSnapshot(sessionId: string, remotePath: string, maxBytes: number): Promise<SftpEditorSnapshot> {
    const content = await this.sftpReadFile(sessionId, remotePath, maxBytes)
    return { content, revision: createHash('sha256').update(content, 'utf8').digest('hex') }
  }

  async sftpSaveEditor(sessionId: string, remotePath: string, content: string, options: SftpEditorSaveOptions, maxBytes: number): Promise<SftpEditorSaveResult> {
    const key = JSON.stringify([sessionId, remotePath])
    const previous = this.editorSaves.get(key)
    const pending = (async () => {
      if (previous) await previous.catch(() => undefined)
      return this.saveEditorUnlocked(sessionId, remotePath, content, options, maxBytes)
    })()
    this.editorSaves.set(key, pending)
    try { return await pending } finally {
      if (this.editorSaves.get(key) === pending) this.editorSaves.delete(key)
    }
  }

  private async saveEditorUnlocked(sessionId: string, remotePath: string, content: string, options: SftpEditorSaveOptions, maxBytes: number): Promise<SftpEditorSaveResult> {
    if (Buffer.byteLength(content, 'utf8') > maxBytes) throw new Error(t('sftp.contentTooLarge', { size: Buffer.byteLength(content, 'utf8'), maxBytes }))
    const snapshot = await this.sftpReadEditorSnapshot(sessionId, remotePath, maxBytes)
    if (snapshot.revision !== options.revision) return { status: 'conflict', revision: snapshot.revision }
    let backupPath: string | undefined
    if (options.backup || options.inPlace) {
      const base = options.inPlace && options.backupDirectory
        ? options.backupDirectory.replace(/\/+$/, '') + '/' + remotePath.slice(remotePath.lastIndexOf('/') + 1)
        : remotePath
      backupPath = `${base}.liteconnect-backup-${Date.now()}-${randomUUID()}`
      const session = this.getSession(sessionId)
      if (!session?.sftp) throw new Error(t('sftp.notInitialized'))
      const buffer = Buffer.from(snapshot.content, 'utf8')
      const sftp = session.sftp
      const backup = backupPath
      try {
        await request(done => sftp.writeFile(backup, buffer, { flag: 'wx', mode: 0o600 }, done))
        if (await this.sftpReadFile(sessionId, backup, maxBytes) !== snapshot.content) throw new Error('Backup mismatch')
      } catch (error) {
        throw new Error(t('sftp.backupUnavailable', { path: backup }) + ' ' + (error instanceof Error ? error.message : ''))
      }
      const latest = await this.sftpReadEditorSnapshot(sessionId, remotePath, maxBytes)
      if (latest.revision !== options.revision) return { status: 'conflict', revision: latest.revision }
    }
    try {
      if (options.inPlace && backupPath) {
        const session = this.getSession(sessionId)
        const sftp = session?.sftp
        if (!sftp) throw new Error(t('sftp.notInitialized'))
        await withRemoteWriter(session, remotePath, async () => {
          const stats = await remoteStat(sftp, remotePath)
          if (!stats?.isFile() || !Number.isInteger(stats.mode) || (stats.mode & 0o7000)) throw new Error(t('sftp.unsafeAttrs'))
          const data = Buffer.from(content)
          const handle = await openRemote(sftp, remotePath, 'r+')
          try {
            const current = await this.sftpReadEditorSnapshot(sessionId, remotePath, maxBytes)
            if (current.revision !== options.revision) throw new RemoteConflict()
            await writeChunk(sftp, handle, data, 0)
            if (data.length < stats.size) await request(done => sftp.fsetstat(handle, { size: data.length }, done))
          } finally {
            await request(done => sftp.close(handle, done))
          }
          if (await this.sftpReadFile(sessionId, remotePath, maxBytes) !== content) throw new Error(t('sftp.incompleteWrite'))
        })
      } else {
        await this.sftpWriteFile(sessionId, remotePath, content, maxBytes, Buffer.from(snapshot.content))
      }
    } catch (error) {
      if (!(error instanceof RemoteConflict)) {
        if (options.inPlace && backupPath) throw new Error(t('sftp.backupFailure', { path: backupPath }) + ' ' + (error instanceof Error ? error.message : ''))
        throw error
      }
      const latest = await this.sftpReadEditorSnapshot(sessionId, remotePath, maxBytes)
      return { status: 'conflict', revision: latest.revision }
    }
    return { status: 'saved', revision: createHash('sha256').update(content, 'utf8').digest('hex'), backupPath }
  }

  async sftpWriteFile(
    sessionId: string,
    remotePath: string,
    content: string,
    maxBytes = 5 * 1024 * 1024,
    expected?: Buffer | null,
  ): Promise<void> {
    return this.sftpWriteBuffer(sessionId, remotePath, Buffer.from(content, 'utf-8'), maxBytes, expected)
  }

  async sftpWriteBuffer(
    sessionId: string,
    remotePath: string,
    buffer: Buffer,
    maxBytes = 5 * 1024 * 1024,
    expected?: Buffer | null,
  ): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))
    if (buffer.length > maxBytes) {
      throw new Error(t('sftp.contentTooLarge', { size: buffer.length, maxBytes }))
    }

    const sftp = session.sftp
    await withRemoteWriter(session, remotePath, async () => {
      const original = await remoteStat(sftp, remotePath)
      await replaceRemote(sftp, remotePath, original, buffer.length,
        handle => writeChunk(sftp, handle, buffer, 0), expected)
    })
  }

  async sftpRename(sessionId: string, oldPath: string, newPath: string): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    return new Promise((resolve, reject) => {
      session.sftp!.rename(oldPath, newPath, (err) => {
        if (err) reject(new Error(t('sftp.renameFailed', { error: err.message })))
        else resolve()
      })
    })
  }

  async sftpMkdir(sessionId: string, remotePath: string): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    return new Promise((resolve, reject) => {
      session.sftp!.mkdir(remotePath, (err) => {
        if (err) reject(new Error(t('sftp.mkdirFailed', { error: err.message })))
        else resolve()
      })
    })
  }

  async sftpUnlink(sessionId: string, remotePath: string): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    return new Promise((resolve, reject) => {
      session.sftp!.unlink(remotePath, (err) => {
        if (err) reject(new Error(t('sftp.unlinkFailed', { error: err.message })))
        else resolve()
      })
    })
  }

  async sftpRmdir(sessionId: string, remotePath: string): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    return new Promise((resolve, reject) => {
      session.sftp!.rmdir(remotePath, (err) => {
        if (err) reject(new Error(t('sftp.rmdirFailed', { error: err.message })))
        else resolve()
      })
    })
  }

  async sftpDelete(sessionId: string, remotePath: string, isDirectory: boolean): Promise<void> {
    if (!remotePath || remotePath === '/') {
      throw new Error(t('sftp.cannotDeleteRoot'))
    }
    if (isDirectory) {
      try {
        await this.sftpRmdir(sessionId, remotePath)
        return
      } catch {
        // non-empty or permission — fall through to recursive rm
      }
      const escaped = shellQuote(remotePath)
      await this.sftpExec(sessionId, `rm -rf -- ${escaped}`, 60000)
      return
    }
    await this.sftpUnlink(sessionId, remotePath)
  }

  async sftpChmod(sessionId: string, remotePath: string, mode: string, recursive = false): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session) throw new Error(t('sftp.sessionNotFound'))

    const flag = recursive ? '-R ' : ''
    const escapedPath = shellQuote(remotePath)
    await this.sftpExec(sessionId, `chmod ${flag}${mode} -- ${escapedPath}`, 60000)
  }

  async sftpChown(
    sessionId: string,
    remotePath: string,
    owner: string,
    group?: string,
    recursive = false,
  ): Promise<void> {
    const session = this.getSession(sessionId)
    if (!session) throw new Error(t('sftp.sessionNotFound'))

    const spec = group ? `${shellQuote(owner)}:${shellQuote(group)}` : shellQuote(owner)
    const flag = recursive ? '-R ' : ''
    const escapedPath = shellQuote(remotePath)
    await this.sftpExec(sessionId, `chown ${flag}${spec} -- ${escapedPath}`, 60000)
  }

  async sftpStat(sessionId: string, remotePath: string): Promise<{
    mode: string
    size: number
    uid: number
    gid: number
    atime: number
    mtime: number
    owner: string
    group: string
    isDirectory: boolean
  }> {
    const session = this.getSession(sessionId)
    if (!session?.sftp) throw new Error(t('sftp.notInitialized'))

    return new Promise((resolve, reject) => {
      session.sftp!.stat(remotePath, (err, stats) => {
        if (err) {
          reject(Object.assign(new Error(`stat error: ${err.message}`), { code: (err as NodeJS.ErrnoException).code }))
          return
        }
        resolve({
          mode: (stats.mode & 0o777).toString(8).padStart(3, '0'),
          size: stats.size,
          uid: stats.uid,
          gid: stats.gid,
          atime: stats.atime,
          mtime: stats.mtime,
          owner: String(stats.uid),
          group: String(stats.gid),
          isDirectory: typeof stats.isDirectory === 'function' ? !!stats.isDirectory() : false,
        })
      })
    })
  }

  /** Run a remote command; stdout and stderr stay separate so callers can judge the exit themselves. */
  execRaw(sessionId: string, command: string, timeoutMs = 10000): Promise<ExecOutput> {
    const session = this.getSession(sessionId)
    if (!session) return Promise.reject(new Error(t('sftp.sessionNotFound')))

    return new Promise((resolve, reject) => {
      let settled = false
      let execStream: ClientChannel | null = null
      let stdout = ''
      let stderr = ''
      let code: number | null = null
      let signal: string | null = null
      const finish = (err?: Error) => {
        if (settled) return
        settled = true
        clearTimeout(timer)
        if (err) reject(err)
        else resolve({ code, signal, stdout, stderr })
      }
      const timer = setTimeout(() => {
        try {
          execStream?.close()
        } catch {}
        finish(new Error(`Exec timeout after ${timeoutMs}ms`))
      }, timeoutMs)
      const noteExit = (exitCode?: number | null, exitSignal?: string | null) => {
        if (typeof exitCode === 'number' && Number.isFinite(exitCode)) code = exitCode
        if (typeof exitSignal === 'string' && exitSignal) signal = exitSignal
      }

      session.client.exec(command, (err, stream) => {
        if (err) {
          finish(new Error(`Exec error: ${err.message}`))
          return
        }

        execStream = stream
        stream.on('data', (data: Buffer) => {
          if (settled) return
          stdout += data.toString('utf-8')
        })
        stream.stderr.on('data', (data: Buffer) => {
          if (settled) return
          stderr += data.toString('utf-8')
        })
        stream.on('exit', noteExit)
        stream.on('close', (exitCode?: number | null, exitSignal?: string | null) => {
          noteExit(exitCode, exitSignal)
          finish()
        })
        stream.on('error', (streamErr: Error) => {
          finish(streamErr)
        })
      })
    })
  }

  /** Convenience over execRaw: non-zero exit is an error, success returns stdout only. */
  async sftpExec(sessionId: string, command: string, timeoutMs = 10000): Promise<string> {
    const out = await this.execRaw(sessionId, command, timeoutMs)
    if (out.signal || (out.code !== null && out.code !== 0)) {
      throw new Error(execFailureMessage(out))
    }
    return out.stdout.trim()
  }

  measureLatency(sessionId: string): Promise<number> {
    const session = this.getSession(sessionId)
    if (!session) return Promise.reject(new Error(t('sftp.sessionNotFound')))

    const start = Date.now()
    return new Promise((resolve, reject) => {
      let resolved = false
      let execStream: ClientChannel | null = null
      const finish = (err?: Error) => {
        if (resolved) return
        resolved = true
        clearTimeout(timeout)
        if (err) {
          reject(err)
        } else {
          resolve(Date.now() - start)
        }
      }
      const timeout = setTimeout(() => {
        try {
          execStream?.close()
        } catch {}
        finish(new Error('Latency measurement timeout'))
      }, 5000)

      session.client.exec('true', (err, stream) => {
        if (err) {
          finish(err)
          return
        }
        execStream = stream
        stream.on('data', () => finish())
        stream.stderr.on('data', () => finish())
        stream.on('close', () => finish())
        stream.on('error', (streamErr: Error) => finish(streamErr))
      })
    })
  }
}
