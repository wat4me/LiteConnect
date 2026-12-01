import type { MonitorData } from '../../../shared/types/monitor'
import type { MonitorAlertRule } from '../../../shared/monitorAlerts'
import { MONITOR_ALERT_CONSECUTIVE_SAMPLES, MONITOR_ALERT_COOLDOWN_MS } from '../../../shared/monitorAlerts'

type Metric = 'cpu' | 'memory' | 'disk' | 'inode'
type ActiveAlert = { metric: Metric; percent: number; mountPoint?: string }
type MetricState = { streak: number; active: boolean }

export class MonitorAlertEvaluator {
  private readonly state = new Map<string, Map<string, MetricState>>()

  reset(connectionId: string): void {
    this.state.delete(connectionId)
  }

  evaluate(
    connectionId: string,
    data: MonitorData,
    updated: readonly (keyof MonitorData)[],
    rule: MonitorAlertRule,
    now: number,
    sentTimes: number[],
  ): ActiveAlert[] {
    if (!rule.enabled) return []
    const state = this.state.get(connectionId) ?? new Map<string, MetricState>()
    this.state.set(connectionId, state)
    const active: ActiveAlert[] = []
    const check = (metric: Metric, key: string, percent: number, threshold: number, fresh: boolean, mountPoint?: string) => {
      if (!Number.isFinite(percent) || percent < 0) return
      const current = state.get(key) ?? { streak: 0, active: false }
      state.set(key, current)
      if (fresh) {
        if (percent >= threshold) {
          if (current.streak < MONITOR_ALERT_CONSECUTIVE_SAMPLES) current.streak += 1
          if (current.streak === MONITOR_ALERT_CONSECUTIVE_SAMPLES) current.active = true
        } else {
          current.streak = 0
          if (percent <= threshold - 5) current.active = false
        }
      }
      if (current.active) active.push(mountPoint === undefined ? { metric, percent } : { metric, percent, mountPoint })
    }
    check('cpu', 'cpu', data.cpu.usage, rule.cpuThreshold, updated.includes('cpu'))
    if (data.memory.total > 0) {
      check('memory', 'memory', data.memory.used / data.memory.total * 100, rule.memoryThreshold, updated.includes('memory'))
    }
    const diskUpdated = updated.includes('disk')
    const mountKeys = new Set<string>()
    if (!data.diskSampleFailed && (rule.diskEnabled || rule.inodeEnabled)) {
      for (const disk of data.disk) {
        const mountKey = JSON.stringify([disk.mountPoint, disk.filesystem])
        if (rule.diskEnabled) {
          const key = 'disk:' + mountKey
          if (!mountKeys.has(key)) check('disk', key, disk.usagePercent, rule.diskThreshold, diskUpdated, disk.mountPoint)
          mountKeys.add(key)
        }
        if (rule.inodeEnabled && disk.inodeUsagePercent !== undefined) {
          const key = 'inode:' + mountKey
          if (!mountKeys.has(key)) check('inode', key, disk.inodeUsagePercent, rule.inodeThreshold, diskUpdated, disk.mountPoint)
          mountKeys.add(key)
        }
      }
    }
    if (diskUpdated || data.diskSampleFailed) {
      for (const key of state.keys()) {
        if (key !== 'cpu' && key !== 'memory' && !mountKeys.has(key)) state.delete(key)
      }
    }
    if (!active.length || sentTimes.length >= rule.maxNotificationsPer24h) return []
    const last = sentTimes.at(-1)
    if (last !== undefined && now - last < MONITOR_ALERT_COOLDOWN_MS) return []
    return active
  }
}
