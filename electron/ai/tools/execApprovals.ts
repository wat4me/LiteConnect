import { validateMcpCommand } from '../../../shared/mcp/classify'
import type { CommandClassification } from '../../../shared/mcp/types'
import type { SshMcpRuntime } from '../../mcp/runtime'
import type { AiToolExecutionContext } from './toolExecutionContext'
import { directoryOperation } from '../../mcp/directoryApprovals'

const rememberedByRuntime = new WeakMap<SshMcpRuntime, Set<string>>()
const MAX_RULES = 128
const writableCommands = new Set(['mkdir', 'touch'])
const readChecks = new Set(['ls', 'pwd', 'stat'])

export async function prepareExecApproval(args: Record<string, unknown>, classification: CommandClassification | null, opts: AiToolExecutionContext) {
  const { sshMcpRuntime: runtime, transferContext, foregroundOnly } = opts
  if (!transferContext || foregroundOnly || (classification?.class !== 'safe' && classification?.class !== 'read-only') || classification.uncertainty) return undefined
  if (typeof args.sessionId !== 'string' || args.sessionIds !== undefined || args.group !== undefined || args.connectMissing === true
    || args.stdin !== undefined || args.background === true || args.startAfterMs !== undefined || args.startAt !== undefined) return undefined
  const command = validateMcpCommand(args.command)
  if (!command.ok) return undefined
  const session = runtime.getSessionSnapshot?.(args.sessionId)
  if (!session) return undefined

  const steps = await import('../../mcp/bashParser')
    .then(({ parseLiteralAndChain }) => parseLiteralAndChain(command.command))
    .catch(() => undefined)
  if (!steps) return undefined
  let lastWrite = -1
  for (const [index, [name, ...words]] of steps.entries()) {
    if (name === 'cd') {
      if (words.length !== 1 || !/^["']?\//.test(words[0])) return undefined
    } else if (writableCommands.has(name)) {
      lastWrite = index
    } else if (!readChecks.has(name)) {
      return undefined
    }
  }
  if (lastWrite >= 0 && steps.slice(lastWrite + 1).some(([name]) => !readChecks.has(name))) return undefined

  const target = { sessionId: session.sessionId, generation: session.generation }
  const operation = directoryOperation(steps)
  const directory = operation && runtime.prepareDirectoryApproval
    ? await runtime.prepareDirectoryApproval(target, operation, opts.signal)
    : undefined
  // Keep all && conditions up to the final write in the approval.
  const approvedSteps = lastWrite < 0 ? steps : steps.slice(0, lastWrite + 1)
  const key = JSON.stringify([transferContext.ownerId, session.sessionId, session.generation, approvedSteps])
  return {
    target,
    directory: directory && operation ? { ...directory, operation } : undefined,
    isRemembered: rememberedByRuntime.get(runtime)?.has(key) === true,
    remember: () => {
      let rules = rememberedByRuntime.get(runtime)
      if (!rules) rememberedByRuntime.set(runtime, rules = new Set())
      rules.add(key)
      if (rules.size > MAX_RULES) {
        const oldest = rules.values().next()
        if (!oldest.done) rules.delete(oldest.value)
      }
    },
  }
}
