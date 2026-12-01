import { setTimeout as sleep } from 'node:timers/promises'
import { t } from '../../i18n'
import type { AiChatFailure, AiChatStreamPayload, AiStreamTextLengths } from '../../../shared/types/ai'

export class AiProviderError extends Error {
  constructor(readonly failure: AiChatFailure) {
    super(failure.detail)
  }
}

function transportError(kind: 'request' | 'response', error: unknown, defaultCode?: string): unknown {
  if (!(error instanceof Error) || error.name === 'AbortError') return error
  const cause = error.cause as { code?: unknown } | undefined
  const code = cause?.code ?? (error as Error & { code?: unknown }).code
  return new AiProviderError({
    kind,
    detail: error.message,
    code: typeof code === 'string' && /^[A-Z][A-Z_0-9]{0,79}$/.test(code) ? code : defaultCode,
  })
}

async function fetchAiResponse(url: string, init: RequestInit): Promise<Response> {
  const deadline = new AbortController()
  const signal = init.signal ? AbortSignal.any([init.signal, deadline.signal]) : deadline.signal
  const timer = setTimeout(() => deadline.abort(new AiProviderError({
    kind: 'request', code: 'AI_HEADERS_TIMEOUT', detail: t('ai.headersTimeout'),
  })), AI_HEADERS_TIMEOUT_MS)
  try {
    return await fetch(url, { ...init, signal })
  } catch (error) {
    init.signal?.throwIfAborted()
    deadline.signal.throwIfAborted()
    throw transportError('request', error)
  } finally {
    clearTimeout(timer)
  }
}

export const AI_HEADERS_TIMEOUT_MS = 90_000
export const AI_FIRST_OUTPUT_TIMEOUT_MS = 90_000
export const AI_STREAM_IDLE_TIMEOUT_MS = 60_000
const MODEL_REQUEST_RETRIES = 2
const MAX_RETRY_AFTER_MS = 30_000
const TRANSIENT_HTTP_STATUS = new Set([408, 429, 500, 502, 503, 504, 529])
const TRANSIENT_NETWORK_CODES = new Set([
  'EAI_AGAIN', 'ECONNRESET', 'ETIMEDOUT', 'EPIPE', 'UND_ERR_CONNECT_TIMEOUT', 'UND_ERR_HEADERS_TIMEOUT', 'UND_ERR_BODY_TIMEOUT', 'UND_ERR_SOCKET',
])
const STREAM_INTERRUPTED = 'AI_STREAM_INTERRUPTED'
const STREAM_RETRY_CODES = new Set([STREAM_INTERRUPTED, 'AI_FIRST_OUTPUT_TIMEOUT', 'AI_STREAM_IDLE_TIMEOUT'])
const TRANSIENT_PROVIDER_CODES = new Set([
  'API_ERROR', 'SERVER_ERROR', 'INTERNAL_SERVER_ERROR', 'SERVICE_UNAVAILABLE', 'OVERLOADED_ERROR', 'RATE_LIMIT_ERROR',
  'RATE_LIMIT_EXCEEDED', 'TIMEOUT', 'REQUEST_TIMEOUT', 'UPSTREAM_TIMEOUT', 'UPSTREAM_STREAM_READ_ERROR',
])

export function incompleteAiStream(): AiProviderError {
  return new AiProviderError({ kind: 'response', code: STREAM_INTERRUPTED, detail: t('ai.streamIncomplete') })
}

export function aiProviderStreamError(detail: string, rawCode: unknown): AiProviderError {
  const code = typeof rawCode === 'string' && /^[a-z][a-z_0-9]{0,79}$/i.test(rawCode) ? rawCode.toUpperCase() : undefined
  return new AiProviderError({ kind: 'provider', detail, code })
}

function serverRetryDelay(headers: Headers): number | undefined {
  const milliseconds = headers.get('retry-after-ms')?.trim()
  if (milliseconds && /^\d+(?:\.\d+)?$/.test(milliseconds)) return Number(milliseconds)
  const value = headers.get('retry-after')?.trim()
  if (!value) return undefined
  if (/^\d+(?:\.\d+)?$/.test(value)) return Number(value) * 1_000
  if (!/^[A-Za-z]{3}/.test(value)) return undefined
  const date = Date.parse(value)
  return Number.isFinite(date) ? Math.max(0, date - Date.now()) : undefined
}

/** One retry budget per model round, including any compatibility requests in that round. */
export function createAiRequestWithRetries(onRetry?: (event: Extract<AiChatStreamPayload, { type: 'model-retry' }>) => void) {
  let retries = 0
  const wait = async (signal: AbortSignal | null | undefined, delay?: number, discard?: AiStreamTextLengths) => {
    signal?.throwIfAborted()
    const backoff = 500 * 2 ** retries
    retries++
    onRetry?.({ type: 'model-retry', value: { attempt: retries, limit: MODEL_REQUEST_RETRIES, ...(discard ? { discard } : {}) } })
    await sleep(delay ?? Math.round(backoff * (0.75 + Math.random() * 0.25)), undefined, { signal: signal ?? undefined })
  }

  const fetchRequest: typeof fetchAiResponse = async (url, init) => {
    for (;;) {
      init.signal?.throwIfAborted()
      let response: Response
      try {
        response = await fetchAiResponse(url, init)
      } catch (error) {
        if (init.signal?.aborted || retries >= MODEL_REQUEST_RETRIES || !(error instanceof AiProviderError)
          || (error.failure.code !== 'AI_HEADERS_TIMEOUT' && !TRANSIENT_NETWORK_CODES.has(error.failure.code ?? ''))) throw error
        await wait(init.signal)
        continue
      }
      if (retries >= MODEL_REQUEST_RETRIES || !TRANSIENT_HTTP_STATUS.has(response.status)
        || response.headers.get('x-should-retry')?.trim().toLowerCase() === 'false') return response
      const delay = serverRetryDelay(response.headers)
      if (delay !== undefined && delay > MAX_RETRY_AFTER_MS) return response
      // Leave the final response readable so its original error and request ID can reach the UI.
      void response.body?.cancel().catch(() => {})
      await wait(init.signal, delay)
    }
  }
  const waitForStreamRetry = async (error: unknown, signal: AbortSignal, discard: AiStreamTextLengths): Promise<boolean> => {
    if (signal.aborted || retries >= MODEL_REQUEST_RETRIES || !(error instanceof AiProviderError)) return false
    const { kind, code = '' } = error.failure
    const transient = kind === 'response'
      ? STREAM_RETRY_CODES.has(code) || TRANSIENT_NETWORK_CODES.has(code)
      : kind === 'provider' && TRANSIENT_PROVIDER_CODES.has(code)
    if (!transient) return false
    await wait(signal, undefined, discard.content || discard.reasoning ? discard : undefined)
    return true
  }
  const waitForFallback = async (signal: AbortSignal): Promise<boolean> => {
    if (signal.aborted || retries >= MODEL_REQUEST_RETRIES) return false
    await wait(signal)
    return true
  }
  return { fetchRequest, waitForStreamRetry, waitForFallback }
}

export async function readAiResponseJson(response: Response): Promise<unknown> {
  try {
    return await response.json()
  } catch (error) {
    throw transportError('response', error)
  }
}

export function normalizeAiBaseUrl(baseUrl: string): string {
  if (typeof baseUrl !== 'string' || !baseUrl.trim()) {
    throw new Error('Invalid AI base URL')
  }

  let parsed: URL
  try {
    parsed = new URL(baseUrl.trim())
  } catch {
    throw new Error('Invalid AI base URL')
  }

  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('AI base URL must use http or https')
  }

  return parsed.toString().replace(/\/$/, '')
}

export async function readHttpErrorMessage(response: Response, fallback: string): Promise<string> {
  try {
    const data = await response.json()
    const detail = data?.error?.message || data?.message
    return typeof detail === 'string' && detail.trim() ? detail : fallback
  } catch {
    return fallback
  }
}

export async function readAiStream(
  response: Response,
  onEvent: (event: any, receivedAt: number, markProgress: () => void) => boolean | void,
  strictJson = false,
  signal?: AbortSignal,
): Promise<boolean> {
  if (!response.body) throw new AiProviderError({ kind: 'response', detail: t('ai.noStreamBody') })
  const reader = response.body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  let receivedAt = 0
  let waitingForFirstOutput = true
  let interrupted: unknown
  let timer: ReturnType<typeof setTimeout> | undefined
  const interrupt = (reason: unknown) => {
    if (interrupted !== undefined) return
    interrupted = reason
    void reader.cancel().catch(() => {})
  }
  const onAbort = () => interrupt(signal!.reason)
  const armTimeout = (firstOutput: boolean) => {
    clearTimeout(timer)
    timer = setTimeout(() => interrupt(new AiProviderError({
      kind: 'response',
      code: firstOutput ? 'AI_FIRST_OUTPUT_TIMEOUT' : 'AI_STREAM_IDLE_TIMEOUT',
      detail: t(firstOutput ? 'ai.firstOutputTimeout' : 'ai.streamIdleTimeout'),
    })), firstOutput ? AI_FIRST_OUTPUT_TIMEOUT_MS : AI_STREAM_IDLE_TIMEOUT_MS)
  }
  const markProgress = () => {
    if (waitingForFirstOutput) {
      waitingForFirstOutput = false
      armTimeout(false)
    } else timer?.refresh()
  }

  const processEvent = (event: string, atEof = false): boolean => {
    const dataLines = event
      .split(/\r?\n/)
      .filter((line) => line.startsWith('data:'))
      .map((line) => line.slice(5).trim())
    if (dataLines.length === 0) return false
    const payload = dataLines.join('\n')
    if (payload === '[DONE]') return true
    let parsed: unknown
    try {
      parsed = JSON.parse(payload)
    } catch (error) {
      if (strictJson) throw atEof ? incompleteAiStream() : error
      // Ignore non-JSON keepalive/provider diagnostics.
      return false
    }
    return onEvent(parsed, receivedAt, markProgress) === true
  }

  try {
    signal?.throwIfAborted()
    signal?.addEventListener('abort', onAbort, { once: true })
    armTimeout(true)
    while (true) {
      const { value, done } = await reader.read().catch(error => {
        if (interrupted !== undefined) throw interrupted
        signal?.throwIfAborted()
        throw transportError('response', error, STREAM_INTERRUPTED)
      })
      if (interrupted !== undefined) throw interrupted
      if (done) {
        buffer += decoder.decode()
        break
      }
      // Several SSE events can arrive in one network chunk.
      receivedAt = performance.now()
      buffer += decoder.decode(value, { stream: true })
      const events = buffer.split(/\r?\n\r?\n/)
      buffer = events.pop() || ''

      for (const event of events) {
        if (processEvent(event)) return true
      }
    }
    return buffer.trim() ? processEvent(buffer, true) : false
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', onAbort)
    void reader.cancel().catch(() => {})
    reader.releaseLock()
  }
}
