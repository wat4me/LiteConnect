import { openRemote, remoteStat, replaceRemote, request, withRemoteWriter, writeChunk } from '../sftp/remoteWrite'
import type { SFTPWrapper } from 'ssh2'
import { TransferCancelledError } from '../../../shared/transferCancellation'
import * as fs from 'fs'
import * as path from 'path'
import type { ActiveTransfer, Session, SftpTransferOptions } from '../types'
import { t } from '../../i18n'
import { tryPipelinedDownload } from './pipelinedDownload'

export type FileTransferDeps = {
  getSession: (sessionId: string) => Session | undefined
  activeTransfers: Map<string, ActiveTransfer>
  destroyStreams: (transfer: ActiveTransfer) => void
}

// Compare every existing byte with bounded memory, including equal-sized files.
async function verifyPrefix(
  sftp: SFTPWrapper, remote: string, local: string, length: number,
  transfer: ActiveTransfer, cancelled: () => boolean,
) {
  const file = await fs.promises.open(local, 'r')
  try {
    if (cancelled()) throw new TransferCancelledError()
    const stream = tryPipelinedDownload(sftp, remote, 0, length, true)
      ?? sftp.createReadStream(remote, { start: 0, end: length - 1 })
    transfer.readStream = stream
    let position = 0
    let buffer = Buffer.alloc(0)
    for await (const chunk of stream) {
      if (cancelled()) throw new TransferCancelledError()
      const data = chunk as Buffer
      if (buffer.length < data.length) buffer = Buffer.allocUnsafe(data.length)
      const { bytesRead } = await file.read(buffer, 0, data.length, position)
      if (bytesRead !== data.length || !buffer.subarray(0, data.length).equals(data)) {
        throw new Error(t('sftp.resumeMismatch'))
      }
      position += data.length
    }
    if (position !== length) throw new Error(t('sftp.resumeIncomplete'))
  } catch (error) {
    if (cancelled()) throw new TransferCancelledError()
    throw error
  } finally {
    transfer.readStream = undefined
    await file.close()
  }
}

export function sftpDownload(
  deps: FileTransferDeps,
  sessionId: string,
  remotePath: string,
  localPath: string,
  transferId: string,
  onProgress: (transferred: number, total: number) => void,
  options?: SftpTransferOptions,
): Promise<void> {
  const sftp = deps.getSession(sessionId)?.sftp
  if (!sftp) return Promise.reject(new Error(t('sftp.notInitialized')))
  const resume = options?.resume === true
  const keepPartial = options?.keepPartial !== false
  const isCancelled = options?.isCancelled ?? (() => false)

  if (isCancelled()) return Promise.reject(new TransferCancelledError())

  return new Promise((resolve, reject) => {
    // Registered before the async stat so a cancel arriving meanwhile has something to mark.
    const transfer: ActiveTransfer = { sessionId, cancelled: false, keepPartial }
    deps.activeTransfers.set(transferId, transfer)
    const cancelled = () => transfer.cancelled || isCancelled()
    const abort = (err: Error) => {
      deps.activeTransfers.delete(transferId)
      reject(err)
    }

    sftp.stat(remotePath, (statErr, stats) => {
      if (cancelled()) {
        abort(new TransferCancelledError())
        return
      }
      if (statErr) {
        abort(new Error(`Stat error: ${statErr.message}`))
        return
      }

      const totalSize = stats.size || 0

      const localDir = path.dirname(localPath)
      try {
        fs.mkdirSync(localDir, { recursive: true })
      } catch (mkdirErr: any) {
        abort(new Error(`Cannot create directory: ${mkdirErr.message}`))
        return
      }

      const prepare = async () => {
        const startOffset = resume && fs.existsSync(localPath) ? fs.statSync(localPath).size : 0
        if (startOffset > totalSize) throw new Error(t('sftp.resumeLarger'))
        if (startOffset) {
          await verifyPrefix(sftp, remotePath, localPath, startOffset, transfer, cancelled)
          if (cancelled()) throw new TransferCancelledError()
          if (fs.statSync(localPath).size !== startOffset) throw new Error(t('sftp.changedBeforeSave'))
          if (startOffset === totalSize) {
            onProgress(totalSize, totalSize)
            deps.activeTransfers.delete(transferId)
            resolve()
            return
          }
        }
        startDownload(startOffset)
      }
      const startDownload = (startOffset: number) => {
        if (cancelled()) {
          abort(new TransferCancelledError())
          return
        }

        const readStream = tryPipelinedDownload(sftp, remotePath, startOffset, totalSize)
          ?? sftp.createReadStream(remotePath, startOffset > 0 ? { start: startOffset } : {})
        const writeStream = fs.createWriteStream(
          localPath,
          startOffset > 0 ? { flags: 'a' } : {},
        )
        transfer.readStream = readStream
        transfer.writeStream = writeStream

        let transferred = startOffset
        let failure: Error | undefined
        let localOpened = false
        writeStream.once('open', () => { localOpened = true })

        readStream.on('data', (chunk: Buffer) => {
          if (cancelled()) {
            transfer.cancelled = true
            deps.destroyStreams(transfer)
            return
          }
          transferred += chunk.length
          onProgress(transferred, totalSize)
        })

        const cleanupPartial = () => {
          if (!localOpened || transfer.keepPartial) return
          try {
            fs.unlinkSync(localPath)
          } catch {}
        }

        readStream.on('error', (err: Error) => {
          failure ??= new Error(`Download error: ${err.message}`)
          deps.destroyStreams(transfer)
        })

        writeStream.on('error', (err) => {
          failure ??= new Error(`Write error: ${err.message}`)
          readStream.destroy()
        })

        // Wait for the local handle to close before deleting a discarded partial file.
        writeStream.on('close', () => {
          if (cancelled()) failure = new TransferCancelledError()
          else if (!writeStream.writableFinished) failure ??= new Error('Download error: local file closed before the transfer finished')
          if (failure) cleanupPartial()
          if (deps.activeTransfers.get(transferId) === transfer) deps.activeTransfers.delete(transferId)
          if (failure) reject(failure)
          else resolve()
        })

        if (startOffset > 0) onProgress(transferred, totalSize)
        if (cancelled()) deps.destroyStreams(transfer)
        else readStream.pipe(writeStream)
      }
      void prepare().catch(abort)
    })
  })
}

export async function sftpUpload(
  deps: FileTransferDeps,
  sessionId: string,
  localPath: string,
  remotePath: string,
  transferId: string,
  onProgress: (transferred: number, total: number) => void,
  options?: SftpTransferOptions,
): Promise<void> {
  const session = deps.getSession(sessionId)
  const sftp = session?.sftp
  if (!sftp) throw new Error(t('sftp.notInitialized'))
  const transfer: ActiveTransfer = { sessionId, cancelled: false, keepPartial: options?.keepPartial !== false }
  const cancelled = () => transfer.cancelled || options?.isCancelled?.() === true
  const check = () => { if (cancelled()) throw new TransferCancelledError() }
  check()
  const source = fs.statSync(localPath)
  const total = source.size
  deps.activeTransfers.set(transferId, transfer)
  try {
    const original = await remoteStat(sftp, remotePath)
    check()
    await withRemoteWriter(session, remotePath, async () => {
      check()
      const offset = options?.resume && original ? original.size : 0
      if (offset > total) throw new Error(t('sftp.resumeLarger'))
      const checkSource = () => {
        check()
        const current = fs.statSync(localPath)
        if (current.size !== total || current.mtimeMs !== source.mtimeMs) throw new Error(t('sftp.changedBeforeSave'))
      }
      const upload = async (handle: Buffer) => {
        check()
        const stream = fs.createReadStream(localPath, { start: offset })
        transfer.readStream = stream
        let position = offset
        for await (const chunk of stream) {
          check()
          const data = chunk as Buffer
          await writeChunk(sftp, handle, data, position)
          position += data.length
          onProgress(position, total)
        }
        checkSource()
        if (position !== total) throw new Error(t('sftp.incompleteWrite'))
      }
      if (offset) {
        await verifyPrefix(sftp, remotePath, localPath, offset, transfer, cancelled)
        const latest = await remoteStat(sftp, remotePath)
        if (latest?.size !== offset || latest.mtime !== original?.mtime) throw new Error(t('sftp.changedBeforeSave'))
        checkSource()
        onProgress(offset, total)
        if (offset === total) return
      }
      if (options?.resume && (offset || (!original && transfer.keepPartial))) {
        // Resume writes only beyond the verified prefix. No truncation or stream chmod.
        check()
        const handle = await openRemote(sftp, remotePath, offset ? 'r+' : 'wx', 0o666)
        try {
          await upload(handle)
        } finally {
          await request(done => sftp.close(handle, done))
        }
        if ((await remoteStat(sftp, remotePath))?.size !== total) throw new Error(t('sftp.incompleteWrite'))
      } else {
        await replaceRemote(sftp, remotePath, original, total, upload, options?.expectedDigest, checkSource)
      }
    })
  } catch (error) {
    if (cancelled()) throw new TransferCancelledError()
    throw error
  } finally {
    if (deps.activeTransfers.get(transferId) === transfer) deps.activeTransfers.delete(transferId)
  }
}
