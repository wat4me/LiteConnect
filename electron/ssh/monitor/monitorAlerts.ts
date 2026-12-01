import { t } from '../../i18n'
import { Notification, type BrowserWindow } from 'electron'
import type { MonitorData } from '../../../shared/types/monitor'
import type { MonitorAlertRule } from '../../../shared/monitorAlerts'
import { MONITOR_ALERT_WINDOW_MS } from '../../../shared/monitorAlerts'
import { MonitorAlertEvaluator } from './monitorAlertEvaluator'
import { MonitorAlertStore } from './monitorAlertStore'
import type { MonitorCollector } from './monitor'

export class MonitorAlerts {
  private readonly store = new MonitorAlertStore()
  private readonly evaluator = new MonitorAlertEvaluator()
  private readonly sessions = new Map<string, string[]>()
  private readonly backgroundSessions = new Set<string>()
  private readonly panels = new Set<string>()
  private readonly recentSends = new Map<string, number[]>()

  constructor(
    private readonly collector: MonitorCollector,
    private readonly getIntervalMs: () => number,
    private readonly getConnectionName: (connectionId: string) => string,
    private readonly getWindow: () => BrowserWindow | null,
  ) {}

  getRule(connectionId: string): MonitorAlertRule {
    return this.store.getRule(connectionId)
  }

  getBackgroundConnectionIds(): string[] {
    return this.store.getBackgroundConnectionIds()
  }

  isPanelOpen(connectionId: string): boolean {
    return this.panels.has(connectionId)
  }

  hasSession(connectionId: string, exceptSessionId?: string): boolean {
    return (this.sessions.get(connectionId) || []).some(id => id !== exceptSessionId)
  }

  setRule(connectionId: string, value: unknown): MonitorAlertRule {
    const rule = this.store.setRule(connectionId, value)
    this.evaluator.reset(connectionId)
    const sessionId = this.sessions.get(connectionId)?.at(-1)
    if (rule.enabled && sessionId) {
      this.startCollection(connectionId, sessionId, rule)
    }
    else if (!rule.enabled && !this.panels.has(connectionId)) this.collector.stop(connectionId)
    return rule
  }

  attach(connectionId: string, sessionId: string, background = false): void {
    if (background) this.backgroundSessions.add(sessionId)
    else this.backgroundSessions.delete(sessionId)
    const previous = this.sessions.get(connectionId) || []
    this.sessions.set(connectionId, [...previous.filter(id => id !== sessionId), sessionId])
    const rule = this.getRule(connectionId)
    if (rule.enabled || this.panels.has(connectionId)) this.startCollection(connectionId, sessionId, rule)
  }

  private startCollection(connectionId: string, sessionId: string, rule: MonitorAlertRule): void {
    const interval = this.getIntervalMs()
    if (!this.panels.has(connectionId) && this.backgroundSessions.has(sessionId)) {
      const diskCollection = rule.inodeEnabled ? 'space-and-inodes' : rule.diskEnabled ? 'space' : undefined
      this.collector.start(connectionId, sessionId, interval, true, diskCollection)
    } else {
      this.collector.start(connectionId, sessionId, interval)
    }
  }

  detach(sessionId: string): void {
    for (const [connectionId, ids] of this.sessions) {
      if (!ids.includes(sessionId)) continue
      this.backgroundSessions.delete(sessionId)
      const remaining = ids.filter(id => id !== sessionId)
      if (remaining.length) this.sessions.set(connectionId, remaining)
      else this.sessions.delete(connectionId)
      if (ids.at(-1) !== sessionId) continue
      this.collector.stop(connectionId)
      this.evaluator.reset(connectionId)
      const fallback = remaining.at(-1)
      const rule = this.getRule(connectionId)
      if (fallback && (rule.enabled || this.panels.has(connectionId))) {
        this.startCollection(connectionId, fallback, rule)
      }
    }
  }

  startPanel(connectionId: string, sessionId: string): void {
    this.panels.add(connectionId)
    this.attach(connectionId, sessionId)
  }

  stopPanel(connectionId: string): void {
    this.panels.delete(connectionId)
    const rule = this.getRule(connectionId)
    const sessionId = this.sessions.get(connectionId)?.at(-1)
    if (sessionId && this.backgroundSessions.has(sessionId) && rule.enabled) {
      this.startCollection(connectionId, sessionId, rule)
    }
    if (!rule.enabled) this.collector.stop(connectionId)
  }

  deleteConnection(connectionId: string): void {
    for (const sessionId of this.sessions.get(connectionId) || []) this.backgroundSessions.delete(sessionId)
    this.store.delete(connectionId)
    this.evaluator.reset(connectionId)
    this.sessions.delete(connectionId)
    this.panels.delete(connectionId)
    this.recentSends.delete(connectionId)
    this.collector.stop(connectionId)
  }

  onData(connectionId: string, data: MonitorData, updated: readonly (keyof MonitorData)[]): void {
    const systemUpdated = updated.includes('cpu') || updated.includes('memory')
    if (!systemUpdated && !updated.includes('disk') && !updated.includes('diskSampleFailed')) return
    if (!this.sessions.has(connectionId)) return
    const rule = this.getRule(connectionId)
    if (!rule.enabled) return
    if (!systemUpdated && !rule.diskEnabled && !rule.inodeEnabled) return
    const now = Date.now()
    const local = (this.recentSends.get(connectionId) || []).filter(time => time > now - MONITOR_ALERT_WINDOW_MS)
    const sentTimes = [...new Set([...this.store.getSentTimes(connectionId, now), ...local])].sort((a, b) => a - b)
    const active = this.evaluator.evaluate(connectionId, data, updated, rule, now, sentTimes)
    if (!active.length || !Notification.isSupported()) return

    const details = active.map(({ metric, percent, mountPoint }) => {
      if (metric === 'cpu') return `CPU ${percent.toFixed(1)}%`
      if (metric === 'memory') return t('notice.monitorAlertMemory', { percent: percent.toFixed(1) })
      return t(metric === 'disk' ? 'notice.monitorAlertDisk' : 'notice.monitorAlertInode', {
        mountPoint: mountPoint || '',
        percent: percent.toFixed(0),
      })
    }).join(t('notice.monitorAlertJoin'))
    const name = this.getConnectionName(connectionId)
    const notification = new Notification({
      title: t('notice.monitorAlertTitle', { name }),
      body: t('notice.monitorAlertBody', { details }),
    })
    notification.on('click', () => {
      const win = this.getWindow()
      if (!win || win.isDestroyed()) return
      if (win.isMinimized()) win.restore()
      win.show()
      win.focus()
      win.webContents.send('monitor:alertClick', connectionId)
    })
    let failed = false
    notification.on('failed', (_event, error) => {
      failed = true
      this.recentSends.set(connectionId, (this.recentSends.get(connectionId) || []).filter(time => time !== now))
      try {
        this.store.removeSent(connectionId, now)
      } catch (err) {
        console.warn('[Monitor Alert] failed to roll back notification count:', err)
      }
      console.warn('[Monitor Alert] native notification failed:', error)
    })
    try {
      notification.show()
      if (failed) return
      this.recentSends.set(connectionId, [...local, now])
    } catch (err) {
      console.warn('[Monitor Alert] notification failed:', err)
      return
    }
    try {
      this.store.recordSent(connectionId, now)
    } catch (err) {
      console.warn('[Monitor Alert] failed to persist notification count:', err)
    }
  }
}
