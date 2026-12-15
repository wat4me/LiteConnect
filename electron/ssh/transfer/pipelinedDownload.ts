import { Readable } from 'node:stream'
import type { SFTPWrapper } from 'ssh2'

// Fits in a single read request on OpenSSH and ssh2's generic SFTP servers.
const CHUNK_BYTES = 31 * 1024
const READ_AHEAD = 32
const busyChannels = new WeakSet<SFTPWrapper>()

type Chunk = { data: Buffer; end: boolean }
type PendingRead = Promise<Chunk | Error>

export function tryPipelinedDownload(
  sftp: SFTPWrapper,
  path: string,
  start: number,
  size: number,
  stopAtSize = false,
): Readable | undefined {
  if (!Number.isSafeInteger(size) || size - start < CHUNK_BYTES * READ_AHEAD || busyChannels.has(sftp)) return

  busyChannels.add(sftp)
  let handle: Buffer | undefined
  let opening = false
  let reachedEof = false
  let nextOffset = start
  const pending: PendingRead[] = []

  function close(file: Buffer) {
    // Hold the channel slot until the server acknowledges closing the old handle.
    const release = () => { busyChannels.delete(sftp) }
    try {
      sftp.close(file, release)
    } catch {
      release()
    }
  }

  const stream = new Readable({
    read() {
      if (!reachedEof) void pushNext().catch(error => stream.destroy(error))
    },
    destroy(error, done) {
      pending.length = 0
      if (handle) close(handle)
      else if (!opening) busyChannels.delete(sftp)
      done(error)
    },
  })

  async function readChunk(file: Buffer, offset: number, length: number, fill: boolean): Promise<Chunk> {
    const buffer = Buffer.allocUnsafe(length)
    let bytes = 0
    do {
      const count = await new Promise<number>((resolve, reject) => {
        sftp.read(file, buffer, bytes, length - bytes, offset + bytes, (error, read) => {
          if (error) reject(error)
          else resolve(read)
        })
      })
      if (count === 0) return { data: buffer.subarray(0, bytes), end: true }
      bytes += count
    } while (fill && bytes < length && !stream.destroyed)
    return { data: buffer.subarray(0, bytes), end: false }
  }

  async function pushNext() {
    if (!handle) {
      opening = true
      try {
        handle = await new Promise<Buffer>((resolve, reject) => {
          sftp.open(path, 'r', (error, opened) => error ? reject(error) : resolve(opened))
        })
      } catch (error) {
        if (stream.destroyed) busyChannels.delete(sftp)
        throw error
      } finally {
        opening = false
      }
      if (stream.destroyed) {
        close(handle)
        return
      }
    }

    while (pending.length < READ_AHEAD && nextOffset < size) {
      const length = Math.min(CHUNK_BYTES, size - nextOffset)
      // Read errors belong to their offsets. An earlier EOF can make them irrelevant.
      pending.push(readChunk(handle, nextOffset, length, true).catch(error =>
        error instanceof Error ? error : new Error(String(error)),
      ))
      nextOffset += length
    }
    if (stopAtSize && pending.length === 0 && nextOffset >= size) {
      reachedEof = true
      stream.push(null)
      return
    }
    const next = pending.shift()
    // Check EOF past the originally reported size so a growing file still streams to EOF.
    const chunk = next ? await next : await readChunk(handle, nextOffset, CHUNK_BYTES, false)
    if (stream.destroyed) return
    if (chunk instanceof Error) throw chunk
    if (!next) nextOffset += chunk.data.length
    reachedEof = chunk.end
    if (chunk.data.length) stream.push(chunk.data)
    if (chunk.end) stream.push(null)
  }

  return stream
}
