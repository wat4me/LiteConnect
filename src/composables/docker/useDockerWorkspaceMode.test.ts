import { describe, expect, it } from 'vitest'
import { computed, effectScope, ref } from 'vue'
import { defaultWorkspaceLayout } from '@shared/workspaceLayout'
import { useWorkspacePanelPolicy } from '../workspace/useWorkspacePanelPolicy'
import { useDockerWorkspaceMode, type SidebarPanelControls } from './useDockerWorkspaceMode'

function makePanels(initial?: Partial<Record<keyof SidebarPanelControls, boolean>>): SidebarPanelControls {
  return {
    aiSidebarVisible: ref(!!initial?.aiSidebarVisible),
    sidebarVisible: ref(!!initial?.sidebarVisible),
    monitorVisible: ref(!!initial?.monitorVisible),
    batchPanelVisible: ref(!!initial?.batchPanelVisible),
    snippetsPanelVisible: ref(!!initial?.snippetsPanelVisible),
    snippetPaletteVisible: ref(!!initial?.snippetPaletteVisible),
  }
}

function makeMode(opts?: {
  sessionId?: string | null
  connectionId?: string | null
  panels?: SidebarPanelControls
}) {
  const activeSessionId = ref<string | null>(opts?.sessionId === undefined ? 's1' : opts.sessionId)
  const activeConnectionId = ref<string | null>(
    opts?.connectionId === undefined ? 'c1' : opts.connectionId,
  )
  const panels = opts?.panels ?? makePanels()
  const mode = useDockerWorkspaceMode({
    activeSessionId: computed(() => activeSessionId.value),
    activeConnectionId: computed(() => activeConnectionId.value),
    panels,
  })
  return { mode, activeSessionId, activeConnectionId, panels }
}

describe('useDockerWorkspaceMode', () => {
  it('prioritizes the shared AI sidebar over a terminal’s previously open file panel', () => {
    const { mode, activeSessionId, panels } = makeMode()
    const scope = effectScope()
    scope.run(() => useWorkspacePanelPolicy(ref(defaultWorkspaceLayout()), {
      ai: panels.aiSidebarVisible, files: panels.sidebarVisible, monitor: panels.monitorVisible,
      batch: panels.batchPanelVisible, snippets: panels.snippetsPanelVisible, sync: ref(false),
    }, ref(false)))
    try {
      panels.sidebarVisible.value = true
      activeSessionId.value = 's2'
      mode.applyModeForActiveSession('s1', 's2')
      panels.aiSidebarVisible.value = true
      activeSessionId.value = 's1'
      mode.applyModeForActiveSession('s2', 's1')
      expect(panels.aiSidebarVisible.value).toBe(true)
      expect(panels.sidebarVisible.value).toBe(false)
    } finally { scope.stop() }
  })

  it('shares AI visibility across a host’s terminals while keeping other tools per terminal', () => {
    const { mode, activeSessionId, activeConnectionId, panels } = makeMode()
    function select(host: string | null, session: string | null) {
      const previous = activeSessionId.value
      activeConnectionId.value = host
      activeSessionId.value = session
      mode.applyModeForActiveSession(previous, session)
    }
    panels.aiSidebarVisible.value = true
    panels.monitorVisible.value = true
    select('c1', 's2')
    expect(panels.aiSidebarVisible.value).toBe(true)
    expect(panels.monitorVisible.value).toBe(false)
    panels.aiSidebarVisible.value = false
    select('c1', 's1')
    expect(panels.aiSidebarVisible.value).toBe(false)
    expect(panels.monitorVisible.value).toBe(true)
    panels.aiSidebarVisible.value = true
    select('c2', 's3')
    expect(panels.aiSidebarVisible.value).toBe(false)
    select('c1', 's2')
    expect(panels.aiSidebarVisible.value).toBe(true)
    select(null, null)
    mode.pruneConnections(['c2'])
    select('c1', 's4')
    expect(panels.aiSidebarVisible.value).toBe(false)
  })

  it('defaults to terminal and disables docker without session', () => {
    const { mode } = makeMode({ sessionId: null, connectionId: null })
    expect(mode.workspaceMode.value).toBe('terminal')
    expect(mode.dockerButtonEnabled.value).toBe(false)
    expect(mode.isDockerMode.value).toBe(false)
    expect(mode.dockerTabOpen.value).toBe(false)
  })

  it('enables docker only for connected active session', () => {
    const { mode } = makeMode()
    mode.ensureSessionTracked('s1')
    expect(mode.dockerButtonEnabled.value).toBe(true)
    mode.markSessionConnected('s1', false)
    expect(mode.dockerButtonEnabled.value).toBe(false)
    mode.markSessionConnected('s1', true)
    expect(mode.dockerButtonEnabled.value).toBe(true)
  })

  it('tracks pending sessions as disconnected until marked live', () => {
    const { mode } = makeMode()
    mode.ensureSessionTracked('s1', { connected: false })
    expect(mode.disconnectedSessionIds.value.has('s1')).toBe(true)
    expect(mode.isActiveSessionConnected.value).toBe(false)
    mode.markSessionConnected('s1', true)
    expect(mode.disconnectedSessionIds.value.has('s1')).toBe(false)
  })

  it('opens a per-connection Docker sub-tab, hides sidebars, restores on exit', () => {
    const panels = makePanels({
      aiSidebarVisible: true,
      monitorVisible: true,
      snippetsPanelVisible: true,
    })
    const { mode } = makeMode({ panels })
    mode.ensureSessionTracked('s1')
    mode.enterDocker()
    expect(mode.isDockerMode.value).toBe(true)
    expect(mode.dockerTabOpen.value).toBe(true)
    expect(panels.aiSidebarVisible.value).toBe(false)
    expect(panels.monitorVisible.value).toBe(false)
    expect(panels.snippetsPanelVisible.value).toBe(false)

    mode.enterTerminal()
    expect(mode.isDockerMode.value).toBe(false)
    expect(mode.dockerTabOpen.value).toBe(true)
    expect(panels.aiSidebarVisible.value).toBe(true)
    expect(panels.monitorVisible.value).toBe(true)
    expect(panels.snippetsPanelVisible.value).toBe(true)
  })

  it('re-entering Docker does not overwrite the saved panel snapshot', () => {
    const panels = makePanels({ sidebarVisible: true })
    const { mode } = makeMode({ panels })
    mode.ensureSessionTracked('s1')
    mode.enterDocker()
    mode.enterDocker()
    expect(panels.sidebarVisible.value).toBe(false)
    mode.enterTerminal()
    expect(panels.sidebarVisible.value).toBe(true)
  })

  it('closeDockerTab restores sidebars when the tab was selected', () => {
    const panels = makePanels({ sidebarVisible: true })
    const { mode } = makeMode({ panels })
    mode.ensureSessionTracked('s1')
    mode.enterDocker()
    expect(panels.sidebarVisible.value).toBe(false)
    mode.closeDockerTab()
    expect(panels.sidebarVisible.value).toBe(true)
  })

  it('closeDockerTab removes the sub-tab', () => {
    const { mode } = makeMode()
    mode.ensureSessionTracked('s1')
    mode.enterDocker()
    mode.closeDockerTab()
    expect(mode.isDockerMode.value).toBe(false)
    expect(mode.dockerTabOpen.value).toBe(false)
  })

  it('keeps docker tab state per connection, not per PTY', () => {
    const { mode, activeSessionId, activeConnectionId } = makeMode()
    mode.ensureSessionTracked('s1')
    mode.ensureSessionTracked('s2')
    mode.enterDocker()
    expect(mode.isDockerMode.value).toBe(true)

    activeSessionId.value = 's2'
    mode.applyModeForActiveSession('s1', 's2')
    expect(mode.isDockerMode.value).toBe(true)
    expect(mode.dockerTabOpen.value).toBe(true)

    activeConnectionId.value = 'c2'
    activeSessionId.value = 's3'
    mode.ensureSessionTracked('s3')
    expect(mode.isDockerMode.value).toBe(false)
    expect(mode.dockerTabOpen.value).toBe(false)

    activeConnectionId.value = 'c1'
    activeSessionId.value = 's2'
    expect(mode.isDockerMode.value).toBe(true)
  })

  it('toggleDockerWorkspace selects and deselects without closing the tab', () => {
    const { mode } = makeMode()
    mode.ensureSessionTracked('s1')
    mode.toggleDockerWorkspace()
    expect(mode.isDockerMode.value).toBe(true)
    expect(mode.dockerTabOpen.value).toBe(true)
    mode.toggleDockerWorkspace()
    expect(mode.isDockerMode.value).toBe(false)
    expect(mode.dockerTabOpen.value).toBe(true)
  })

  it('forgetSession drops connection flags; pruneConnections drops tabs', () => {
    const { mode } = makeMode()
    mode.ensureSessionTracked('s1')
    mode.enterDocker()
    mode.forgetSession('s1')
    expect(mode.disconnectedSessionIds.value.has('s1')).toBe(false)
    expect(mode.dockerTabOpen.value).toBe(true)
    mode.pruneConnections([])
    expect(mode.dockerTabOpen.value).toBe(false)
  })

  it('restores PTY sidebar snapshots when leaving docker for another session', () => {
    const panels = makePanels({ sidebarVisible: true })
    const { mode, activeSessionId, activeConnectionId } = makeMode({ panels })
    mode.ensureSessionTracked('s1')
    mode.ensureSessionTracked('s2')
    mode.enterDocker()
    mode.enterTerminal()

    activeConnectionId.value = 'c2'
    activeSessionId.value = 's2'
    mode.applyModeForActiveSession('s1', 's2')
    expect(panels.sidebarVisible.value).toBe(false)

    panels.batchPanelVisible.value = true
    activeConnectionId.value = 'c1'
    activeSessionId.value = 's1'
    mode.applyModeForActiveSession('s2', 's1')
    expect(panels.sidebarVisible.value).toBe(true)
    expect(panels.batchPanelVisible.value).toBe(false)
  })

  it('keeps SFTP hidden on B and C after A returns from Docker to its terminal', () => {
    const { mode, activeSessionId, activeConnectionId, panels } = makeMode()
    function select(connection: string) {
      const previous = activeSessionId.value
      activeConnectionId.value = connection
      activeSessionId.value = `session-${connection}`
      mode.applyModeForActiveSession(previous, activeSessionId.value)
    }
    for (const connection of ['A', 'B', 'C']) {
      select(connection)
      panels.sidebarVisible.value = true // SFTP opened when this SSH connected.
      mode.enterDocker()
    }

    select('A')
    mode.enterTerminal()
    expect(panels.sidebarVisible.value).toBe(true)

    for (const connection of ['B', 'C']) {
      select(connection)
      expect(mode.isDockerMode.value).toBe(true)
      expect(panels.sidebarVisible.value).toBe(false)
      expect(mode._getTab(connection).savedPanels?.sidebarVisible).toBe(true)
    }
    select('A')
    expect(mode.isDockerMode.value).toBe(false)
    expect(panels.sidebarVisible.value).toBe(true)
    select('B')
    mode.enterTerminal()
    expect(panels.sidebarVisible.value).toBe(true)
    select('C')
    mode.closeDockerTab()
    expect(panels.sidebarVisible.value).toBe(true)
  })

  it('hides every inherited terminal panel when returning to Docker without replacing its saved layout', () => {
    const { mode, activeSessionId, activeConnectionId, panels } = makeMode({ panels: makePanels({ sidebarVisible: true, monitorVisible: true }) })
    mode.enterDocker()
    activeConnectionId.value = 'c2'
    activeSessionId.value = 's2'
    mode.applyModeForActiveSession('s1', 's2')
    for (const panel of Object.values(panels)) panel.value = true

    activeConnectionId.value = 'c1'
    activeSessionId.value = 's1'
    mode.applyModeForActiveSession('s2', 's1')
    expect(Object.values(panels).every(panel => !panel.value)).toBe(true)
    mode.enterTerminal()
    expect(panels.sidebarVisible.value).toBe(true)
    expect(panels.monitorVisible.value).toBe(true)
    expect(panels.aiSidebarVisible.value).toBe(false)
    expect(panels.batchPanelVisible.value).toBe(false)
    expect(panels.snippetsPanelVisible.value).toBe(false)
    expect(panels.snippetPaletteVisible.value).toBe(false)
  })
})
