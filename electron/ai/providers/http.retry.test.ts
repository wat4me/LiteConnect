import { afterEach, expect, it, vi } from 'vitest'
import {
  AI_FIRST_OUTPUT_TIMEOUT_MS, AI_HEADERS_TIMEOUT_MS, AI_STREAM_IDLE_TIMEOUT_MS,
  createAiRequestWithRetries, incompleteAiStream, readAiStream,
} from './http'

const url = 'https://example.test/v1/responses'
const request = { method: 'POST', body: '{}' }

afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers() })

it.each([
  { status: 401, headers: {} },
  { status: 503, headers: { 'x-should-retry': 'false' } },
  { status: 429, headers: { 'retry-after': '120' } },
])('returns HTTP $status immediately when retry is inappropriate', async ({ status, headers }) => {
  const response = Response.json({ error: { message: 'diagnostics' } }, { status, headers: new Headers(Object.entries(headers)) })
  const fetcher = vi.fn().mockResolvedValue(response)
  const retry = vi.fn()
  vi.stubGlobal('fetch', fetcher)
  const { fetchRequest } = createAiRequestWithRetries(retry)
  expect(await fetchRequest(url, request)).toBe(response)
  expect(await response.json()).toEqual({ error: { message: 'diagnostics' } })
  expect(fetcher).toHaveBeenCalledOnce()
  expect(retry).not.toHaveBeenCalled()
})

it('shares the retry budget between compatibility requests in the same round', async () => {
  const temporary = () => new Response(null, { status: 503, headers: { 'retry-after-ms': '0' } })
  const fetcher = vi.fn().mockResolvedValueOnce(temporary()).mockResolvedValueOnce(new Response(null, { status: 400 }))
    .mockResolvedValueOnce(temporary()).mockResolvedValueOnce(temporary())
  const retry = vi.fn()
  vi.stubGlobal('fetch', fetcher)
  const { fetchRequest, waitForStreamRetry } = createAiRequestWithRetries(retry)
  expect((await fetchRequest(url, request)).status).toBe(400)
  expect((await fetchRequest(url, { ...request, body: '{"compatibility":true}' })).status).toBe(503)
  expect(fetcher).toHaveBeenCalledTimes(4)
  expect(retry.mock.calls.map(([event]) => event.value)).toEqual([{ attempt: 1, limit: 2 }, { attempt: 2, limit: 2 }])
  expect(await waitForStreamRetry(incompleteAiStream(), new AbortController().signal, { content: 1, reasoning: 0 })).toBe(false)
})

it('cancels the scheduled retry when Stop aborts the request', async () => {
  const controller = new AbortController()
  const fetcher = vi.fn().mockResolvedValue(new Response(null, { status: 503, headers: { 'retry-after': '10' } }))
  vi.stubGlobal('fetch', fetcher)
  const { fetchRequest } = createAiRequestWithRetries(() => queueMicrotask(() => controller.abort()))
  await expect(fetchRequest(url, { ...request, signal: controller.signal })).rejects.toMatchObject({ name: 'AbortError' })
  expect(fetcher).toHaveBeenCalledOnce()
})

it('times out the HTTP header wait and retries with a fresh request signal', async () => {
  vi.useFakeTimers()
  const fetcher = vi.fn().mockImplementationOnce((_url: string, init: RequestInit) => new Promise((_resolve, reject) => {
    init.signal!.addEventListener('abort', () => reject(init.signal!.reason), { once: true })
  })).mockResolvedValueOnce(new Response('ok'))
  const retry = vi.fn()
  vi.stubGlobal('fetch', fetcher)
  const pending = createAiRequestWithRetries(retry).fetchRequest(url, request)
  await vi.advanceTimersByTimeAsync(AI_HEADERS_TIMEOUT_MS)
  expect(fetcher.mock.calls[0][1].signal.reason.failure.code).toBe('AI_HEADERS_TIMEOUT')
  expect(retry).toHaveBeenCalledOnce()
  expect(await (await pending).text()).toBe('ok')
  expect(fetcher.mock.calls[1][1].signal.aborted).toBe(false)
})

it.each([false, true])('times out a stream despite heartbeats (received model output %s)', async hasOutput => {
  vi.useFakeTimers()
  let source!: ReadableStreamDefaultController<Uint8Array>
  const cancel = vi.fn()
  const stream = new ReadableStream<Uint8Array>({ start(controller) { source = controller }, cancel })
  const enqueue = (chunk: string) => source.enqueue(new TextEncoder().encode(chunk))
  const reading = readAiStream(new Response(stream), (event, _, markProgress) => {
    if (event.text) markProgress()
  })
  const expired = expect(reading).rejects.toMatchObject({ failure: {
    code: hasOutput ? 'AI_STREAM_IDLE_TIMEOUT' : 'AI_FIRST_OUTPUT_TIMEOUT',
  } })
  if (hasOutput) {
    enqueue('data: {"text":"progress"}\n\n')
    await vi.advanceTimersByTimeAsync(0)
  }
  const timeout = hasOutput ? AI_STREAM_IDLE_TIMEOUT_MS : AI_FIRST_OUTPUT_TIMEOUT_MS
  await vi.advanceTimersByTimeAsync(timeout - 1)
  enqueue(': heartbeat\n\ndata: {"type":"ping"}\n\n')
  expect(cancel).not.toHaveBeenCalled()
  await vi.advanceTimersByTimeAsync(1)
  await expired
  expect(cancel).toHaveBeenCalledOnce()
})
