import {
  DEFAULT_TERMINAL_HIGHLIGHT_RULES,
  type TerminalHighlightColor,
  type TerminalHighlightRule,
} from './terminalHighlight'

export const TERMINAL_HIGHLIGHT_PRESET_IDS = ['general', 'logs', 'http', 'services', 'network', 'database'] as const
export type TerminalHighlightPresetId = (typeof TERMINAL_HIGHLIGHT_PRESET_IDS)[number]

type TerminalHighlightPreset = {
  rules: readonly TerminalHighlightRule[]
  sample?: string
}

function presetRule(id: string, name: string, pattern: string, color: TerminalHighlightColor, bold = false): TerminalHighlightRule {
  return { id: 'preset-' + id, name, pattern, color, bold, isRegex: true, caseSensitive: false, enabled: true, builtin: true }
}

export const TERMINAL_HIGHLIGHT_PRESETS: Record<TerminalHighlightPresetId, TerminalHighlightPreset> = {
  general: { rules: DEFAULT_TERMINAL_HIGHLIGHT_RULES },
  logs: {
    rules: [
      presetRule('log-error', 'Errors and exceptions', /\b(?:ERROR|FATAL|CRITICAL|CRIT|EMERG|ALERT|PANIC|EXCEPTION|FAILED)\b|错误|异常|失败/.source, 'red', true),
      presetRule('log-warn', 'Warnings and timeouts', /\b(?:WARN(?:ING)?|DEPRECATED|TIMEOUT|TIMED OUT)\b|警告|超时/.source, 'yellow', true),
      presetRule('log-info', 'INFO / NOTICE', /\b(?:INFO|NOTICE)\b/.source, 'green'),
      presetRule('log-debug', 'DEBUG / TRACE', /\b(?:DEBUG|TRACE)\b/.source, 'blue'),
      presetRule('log-time', 'ISO date and time', /\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})?(?!\d)/.source, 'cyan'),
    ],
    sample: [
      '2026-01-01T10:05:01Z INFO Worker ready',
      '2026-01-01T10:05:02Z DEBUG Job 42 queued',
      '2026-01-01T10:05:03Z WARN Worker timed out',
      '2026-01-01T10:05:04Z ERROR Job failed',
    ].join('\r\n'),
  },
  http: {
    rules: [
      presetRule('http-server-error', 'HTTP 5xx', /(?:\bHTTP\/\d(?:\.\d)?["']?[ \t]+|\bstatus["']?[ \t]*[=:][ \t]*)5\d{2}\b/.source, 'red', true),
      presetRule('http-client-error', 'HTTP 4xx', /(?:\bHTTP\/\d(?:\.\d)?["']?[ \t]+|\bstatus["']?[ \t]*[=:][ \t]*)4\d{2}\b/.source, 'yellow', true),
      presetRule('http-ok', 'HTTP 2xx / 3xx', /(?:\bHTTP\/\d(?:\.\d)?["']?[ \t]+|\bstatus["']?[ \t]*[=:][ \t]*)[23]\d{2}\b/.source, 'green'),
      presetRule('http-method', 'HTTP method', /\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)(?=[ \t]+(?:\/|https?:\/\/))/.source, 'cyan'),
    ],
    sample: [
      '"GET /health HTTP/1.1" 200 12',
      '"GET /docs HTTP/1.1" 302 0',
      '"POST /api HTTP/1.1" 429 33',
      '"GET /api HTTP/2.0" 503 64',
    ].join('\r\n'),
  },
  services: {
    rules: [
      presetRule('service-failure', 'Service or container failed', /\b(?:FAILED|UNHEALTHY|CrashLoopBackOff|ImagePullBackOff|ErrImagePull|OOMKilled|Evicted)\b/.source, 'red', true),
      presetRule('service-waiting', 'Pending / restarting', /\b(?:PENDING|WAITING|RESTARTING|TERMINATING|INACTIVE|ContainerCreating)\b/.source, 'yellow'),
      presetRule('service-ready', 'Ready / running', /\b(?:READY|ACTIVE|RUNNING|HEALTHY|COMPLETED)\b/.source, 'green'),
      presetRule('service-restarts', 'Restart count', /\brestarts?[=:][ \t]*\d+\b/.source, 'magenta'),
    ],
    sample: [
      'api.service   active (running)',
      'api-0         Running             restarts=0',
      'worker-0      ContainerCreating   restarts=0',
      'worker-1      CrashLoopBackOff     restarts=4',
    ].join('\r\n'),
  },
  network: {
    rules: [
      presetRule('network-failure', 'Network and SSH failures', /\b(?:connection refused|connection timed out|permission denied|no route to host|network is unreachable|NXDOMAIN|SERVFAIL)\b/.source, 'red', true),
      presetRule('network-loss', 'Nonzero packet loss', /(?<![\d.])(?:[1-9]\d?(?:\.\d{1,2})?|100(?:\.0{1,2})?|0\.(?:[1-9]\d?|0[1-9]))%[ \t]+packet loss\b/.source, 'yellow'),
      presetRule('network-latency', 'Ping latency', /\btime[=<]\d+(?:\.\d{1,3})?[ \t]*ms\b/.source, 'green'),
      presetRule('network-ip', 'IPv4 address', /\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b/.source, 'cyan'),
    ],
    sample: [
      '64 bytes from 192.0.2.10: seq=1 time=12.4 ms',
      '4 packets transmitted, 3 received, 25% packet loss',
      'ssh: connect to host 192.0.2.10 port 22: Connection refused',
      'DNS query for api.example.test: NXDOMAIN',
    ].join('\r\n'),
  },
  database: {
    rules: [
      presetRule('db-error', 'Connection and query failures', /\b(?:ERROR|FATAL|deadlock detected|duplicate key|access denied|connection refused)\b/.source, 'red', true),
      presetRule('db-wait', 'Lock waits and slow queries', /\b(?:lock wait timeout|statement timeout|slow query)\b/.source, 'yellow'),
      presetRule('db-tx', 'Transaction state', /\b(?:COMMIT|ROLLBACK)\b/.source, 'blue'),
      presetRule('db-state', 'SQLSTATE', /\bSQLSTATE[ \t]*(?:[=:][ \t]*)?\[?[0-9A-Z]{5}\b\]?/.source, 'magenta'),
    ],
    sample: [
      'INFO transaction COMMIT',
      'WARN slow query on orders',
      'ERROR deadlock detected, SQLSTATE[40P01]',
      'INFO transaction ROLLBACK',
    ].join('\r\n'),
  },
}

function ruleMatchKey(rule: TerminalHighlightRule): string {
  const pattern = rule.pattern.trim()
  return JSON.stringify([rule.isRegex, rule.caseSensitive, rule.caseSensitive || rule.isRegex ? pattern : pattern.toLowerCase()])
}

/** Keep existing rule order and user edits when applying an additional preset. */
export function missingTerminalHighlightRules(
  existing: readonly TerminalHighlightRule[],
  preset: TerminalHighlightPresetId,
): TerminalHighlightRule[] {
  const ids = new Set(existing.map(rule => rule.id))
  const keys = new Set(existing.map(ruleMatchKey))
  return TERMINAL_HIGHLIGHT_PRESETS[preset].rules
    .filter(rule => !ids.has(rule.id) && !keys.has(ruleMatchKey(rule)))
    .map(rule => ({ ...rule }))
}
