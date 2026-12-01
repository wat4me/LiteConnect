/**
 * Tools-only MCP Streamable HTTP (JSON-RPC over POST /mcp).
 * Loopback bind, Bearer auth, Host/Origin checks, and a request rate limit.
 * Intentionally not the full SDK: Electron-friendly and the security envelope is testable.
 */
import { randomUUID } from 'crypto'
import http from 'http'
import {
  MCP_HTTP_MAX_BODY_BYTES,
  MCP_HTTP_RATE_LIMIT,
  MCP_HTTP_RATE_WINDOW_MS,
} from '../../shared/mcp/limits'
import {
  bearerMatches,
  isAllowedHostHeader,
  isAllowedOrigin,
  SlidingWindowLimiter,
} from './httpAuth'
import {
  handleMcpJsonRpc,
  isSupportedMcpProtocolVersion,
  MCP_BATCH_PROTOCOL_VERSION,
  type McpAuditHook,
  type McpProtocolVersion,
  type McpServerInfo,
} from './httpProtocol'
import type { SshMcpRuntime } from './runtime'

export type McpHttpServerOptions = {
  runtime: SshMcpRuntime
  getToken: () => string | Promise<string>
  serverInfo: McpServerInfo
  audit?: McpAuditHook
  maxBodyBytes?: number
}

export type McpHttpHandle = {
  listen: (port: number, host?: string) => Promise<number>
  close: () => Promise<void>
  forceClose: () => void
  address: () => { host: string; port: number } | null
}

const SESSION_TTL_MS = 60 * 60 * 1000
const MAX_SESSIONS = 16

export function createMcpHttpServer(opts: McpHttpServerOptions): McpHttpHandle {
  const limiter = new SlidingWindowLimiter(MCP_HTTP_RATE_LIMIT, MCP_HTTP_RATE_WINDOW_MS)
  const sessions = new Map<string, { protocolVersion: McpProtocolVersion; lastUsedAt: number }>()
  const maxBody = opts.maxBodyBytes ?? MCP_HTTP_MAX_BODY_BYTES
  const controller = new AbortController()
  const pending = new Set<Promise<void>>()
  let closing: Promise<void> | undefined
  let listening: Promise<number> | undefined

  const server = http.createServer((req, res) => {
    const task = handleRequest(req, res)
    pending.add(task)
    void task.then(() => pending.delete(task), () => pending.delete(task))
  })

  async function handleRequest(req: http.IncomingMessage, res: http.ServerResponse) {
    try {
      controller.signal.throwIfAborted()
      const url = new URL(req.url || '/', 'http://127.0.0.1')
      const origin = header(req, 'origin')
      if (!isAllowedOrigin(origin || undefined)) {
        writeJson(res, 403, { error: 'forbidden origin' })
        return
      }
      if (origin) applyCors(res, origin)

      if (req.method === 'OPTIONS') {
        res.writeHead(204)
        res.end()
        return
      }

      if (req.method === 'GET' && url.pathname === '/health') {
        writeJson(res, 200, { ok: true, ...opts.serverInfo })
        return
      }

      if (!isAllowedHostHeader(header(req, 'host'))) {
        writeJson(res, 403, { error: 'invalid host' })
        return
      }

      if (url.pathname !== '/mcp') {
        writeJson(res, 404, { error: 'not found' })
        return
      }

      if (req.method !== 'GET' && !limiter.allow()) {
        res.writeHead(429, { 'Retry-After': '60', 'Content-Type': 'application/json; charset=utf-8' })
        res.end(JSON.stringify({ jsonrpc: '2.0', error: { code: -32000, message: 'Rate limit exceeded' }, id: null }))
        return
      }

      const token = await opts.getToken()
      controller.signal.throwIfAborted()
      if (!token || !bearerMatches(header(req, 'authorization'), token)) {
        res.writeHead(401, { 'WWW-Authenticate': 'Bearer', 'Content-Type': 'application/json; charset=utf-8' })
        res.end(JSON.stringify({ error: 'unauthorized' }))
        return
      }

      const sessionId = header(req, 'mcp-session-id')
      pruneSessions()
      const session = sessions.get(sessionId)
      if (sessionId && !session) {
        writeJson(res, 404, { jsonrpc: '2.0', error: { code: -32001, message: 'MCP session not found' }, id: null })
        return
      }

      const protocolVersion = header(req, 'mcp-protocol-version')
      if (req.headers['mcp-protocol-version'] !== undefined && !isSupportedMcpProtocolVersion(protocolVersion)) {
        // A client offering a newer revision can retry with the initialize lifecycle.
        writeJson(res, 400, { jsonrpc: '2.0', error: { code: -32600, message: 'Unsupported MCP-Protocol-Version' }, id: null })
        return
      }

      if (req.method === 'DELETE') {
        sessions.delete(sessionId)
        res.writeHead(200)
        res.end()
        return
      }

      if (req.method !== 'POST') {
        res.writeHead(405, { Allow: 'POST, DELETE, OPTIONS' })
        res.end()
        return
      }

      const raw = await readBody(req, maxBody)
      let parsed: unknown
      try {
        parsed = JSON.parse(raw.toString('utf8') || 'null')
      } catch {
        writeJson(res, 400, { jsonrpc: '2.0', error: { code: -32700, message: 'Parse error' }, id: null })
        return
      }

      if (Array.isArray(parsed)) {
        const revision = session?.protocolVersion || protocolVersion || MCP_BATCH_PROTOCOL_VERSION
        if (revision !== MCP_BATCH_PROTOCOL_VERSION || parsed.length === 0 || parsed.some(item => item?.method === 'initialize')) {
          writeJson(res, 400, { jsonrpc: '2.0', error: { code: -32600, message: 'Invalid JSON-RPC batch' }, id: null })
          return
        }
        if (session) session.lastUsedAt = Date.now()
        const bodies: unknown[] = []
        for (const item of parsed) {
          const out = await handleMcpJsonRpc(item, { ...opts, signal: controller.signal })
          if (out.kind !== 'notification') bodies.push(out.body)
        }
        if (bodies.length === 0) {
          res.writeHead(202)
          res.end()
          return
        }
        const headers: http.OutgoingHttpHeaders = {}
        if (sessionId) headers['Mcp-Session-Id'] = sessionId
        writeJson(res, 200, bodies, headers)
        return
      }

      if (session) session.lastUsedAt = Date.now()
      const out = await handleMcpJsonRpc(parsed, { ...opts, signal: controller.signal })
      if (out.kind === 'notification') {
        res.writeHead(202)
        res.end()
        return
      }
      if (out.kind === 'initialize') {
        writeJson(res, 200, out.body, { 'Mcp-Session-Id': createSession(out.protocolVersion) })
        return
      }
      const headers: http.OutgoingHttpHeaders = {}
      if (sessionId) headers['Mcp-Session-Id'] = sessionId
      writeJson(res, out.kind === 'rpc-error' ? out.status : 200, out.body, headers)
    } catch (err) {
      if (res.headersSent || res.destroyed) return
      const message = err instanceof Error ? err.message : String(err)
      if (message === 'PAYLOAD_TOO_LARGE') {
        writeJson(res, 413, { error: 'payload too large' })
        return
      }
      writeJson(res, 500, { jsonrpc: '2.0', error: { code: -32603, message: 'Internal server error' }, id: null })
    }
  }

  function pruneSessions() {
    const now = Date.now()
    for (const [id, session] of sessions) {
      if (now - session.lastUsedAt > SESSION_TTL_MS) sessions.delete(id)
    }
  }

  function createSession(protocolVersion: McpProtocolVersion) {
    const oldest = sessions.keys().next().value
    if (sessions.size >= MAX_SESSIONS && oldest) sessions.delete(oldest)
    const id = randomUUID()
    sessions.set(id, { protocolVersion, lastUsedAt: Date.now() })
    return id
  }

  return {
    listen(port: number, host = '127.0.0.1') {
      if (controller.signal.aborted) return Promise.reject(new Error('MCP HTTP server is closing'))
      return listening ??= new Promise<number>((resolve, reject) => {
        const onError = (err: Error) => reject(err)
        server.once('error', onError)
        server.listen(port, host, () => {
          server.off('error', onError)
          const addr = server.address()
          if (addr && typeof addr === 'object') resolve(addr.port)
          else reject(new Error('MCP HTTP listen failed'))
        })
      })
    },
    close() {
      if (closing) return closing
      controller.abort()
      closing = (async () => {
        await listening?.catch(() => {})
        await new Promise<void>(resolve => { server.close(() => resolve()) })
        await Promise.allSettled([...pending])
      })()
      return closing
    },
    forceClose() { server.closeAllConnections() },
    address() {
      const addr = server.address()
      if (!addr || typeof addr === 'string') return null
      return { host: String(addr.address), port: addr.port }
    },
  }
}

function header(req: http.IncomingMessage, name: string): string {
  const raw = req.headers[name]
  if (Array.isArray(raw)) return raw[0] || ''
  return raw || ''
}

function applyCors(res: http.ServerResponse, origin: string) {
  res.setHeader('Access-Control-Allow-Origin', origin)
  res.setHeader('Access-Control-Allow-Headers', 'Content-Type, Authorization, Mcp-Session-Id, MCP-Protocol-Version')
  res.setHeader('Access-Control-Allow-Methods', 'POST, GET, DELETE, OPTIONS')
  res.setHeader('Access-Control-Expose-Headers', 'Mcp-Session-Id')
  res.setHeader('Vary', 'Origin')
}

function writeJson(
  res: http.ServerResponse,
  status: number,
  body: unknown,
  extra: http.OutgoingHttpHeaders = {},
) {
  const payload = JSON.stringify(body)
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(payload),
    ...extra,
  })
  res.end(payload)
}

function readBody(req: http.IncomingMessage, maxBytes: number): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = []
    let total = 0
    req.on('data', (chunk: Buffer) => {
      total += chunk.length
      if (total > maxBytes) {
        req.destroy()
        reject(new Error('PAYLOAD_TOO_LARGE'))
        return
      }
      chunks.push(chunk)
    })
    req.on('end', () => resolve(Buffer.concat(chunks)))
    req.on('error', reject)
  })
}
