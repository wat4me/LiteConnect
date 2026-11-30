import { createHash } from 'node:crypto'
import type { DirectoryApprovalRule } from '../../shared/mcp/directoryApprovals'
import { shellQuote } from '../ssh/shellQuote'
import type { SessionSnapshot } from '../ssh/types'

type DirectoryCheck = 'pwd' | 'ls' | 'stat'
export type DirectoryOperation = { parent: string; child: string; checks: DirectoryCheck[] }

const directoryName = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/
const parentSegment = /^[A-Za-z0-9_.-]+$/

function literal(word: string | undefined) {
  return word && (word.startsWith("'") || word.startsWith('"')) ? word.slice(1, -1) : word ?? ''
}

/** Takes only literal argv from the Bash parser. Conditions preceding mkdir require a separate approval. */
export function directoryOperation(steps: string[][]): DirectoryOperation | undefined {
  const hasCd = steps[0]?.[0] === 'cd'
  const [mkdir, ...tail] = steps.slice(hasCd ? 1 : 0)
  if (mkdir?.length !== 3 || mkdir[0] !== 'mkdir' || mkdir[1] !== '-p') return undefined
  const path = literal(mkdir[2])
  const boundary = path.lastIndexOf('/')
  if (hasCd ? steps[0].length !== 2 || boundary >= 0 : boundary <= 0) return undefined
  const parent = (hasCd ? literal(steps[0][1]) : path.slice(0, boundary)).replace(/\/$/, '')
  const child = hasCd ? path : path.slice(boundary + 1)
  if (!directoryName.test(child) || !parent.startsWith('/') || parent.length > 512) return undefined
  if (parent.slice(1).split('/').some(part => !parentSegment.test(part) || part === '.' || part === '..')) return undefined

  const checks: DirectoryCheck[] = []
  for (const words of tail) {
    if (hasCd && words.length === 1 && words[0] === 'pwd') checks.push('pwd')
    else if (words.length === 3 && words[0] === 'ls' && words[1] === '-ld' && literal(words[2]) === path) checks.push('ls')
    else if (words.length === 2 && words[0] === 'stat' && literal(words[1]) === path) checks.push('stat')
    else return undefined
  }
  return { parent, child, checks }
}

export function directoryRule(session: SessionSnapshot, parent: string): DirectoryApprovalRule | undefined {
  const endpoint = session.verifiedEndpoint
  if (!endpoint?.fingerprint) return undefined
  const { host, port, username, fingerprint } = endpoint
  const id = createHash('sha256').update(JSON.stringify(['mkdir-v1', session.connectionId, host, port, username, fingerprint, parent])).digest('hex')
  return { id, connectionName: session.connectionName, host, port, username, parent, createdAt: Date.now() }
}

export const DIRECTORY_APPROVAL_READY = 'LITECONNECT_DIRECTORY_APPROVAL_READY'
export const DIRECTORY_APPROVAL_MISMATCH_EXIT = 125
const checkCommands: Record<DirectoryCheck, string> = {
  pwd: 'pwd -P',
  ls: 'command -p ls -ld "$2"',
  stat: 'command -p stat "$2"',
}

export function directoryApprovalCommand(operation: DirectoryOperation, probe: boolean): string {
  // The shell keeps the verified parent as its working directory through mkdir.
  const guard = [
    'unset CDPATH',
    `cd -P "$1" || exit ${DIRECTORY_APPROVAL_MISMATCH_EXIT}`,
    `[ "$(pwd -P)" = "$1" ] && [ ! -L "$2" ] || exit ${DIRECTORY_APPROVAL_MISMATCH_EXIT}`,
  ]
  const action = probe
    ? `printf '%s\\n' ${DIRECTORY_APPROVAL_READY}`
    : ['{ [ -d "$2" ] || command -p mkdir "./$2"; }', ...operation.checks.map(check => checkCommands[check])].join(' && ')
  return `/bin/sh -c ${shellQuote([...guard, action].join('\n'))} liteconnect ${shellQuote(operation.parent)} ${shellQuote(operation.child)}`
}
