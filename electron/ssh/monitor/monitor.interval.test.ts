import { afterEach, expect, it, vi } from 'vitest'
vi.mock('../manager', () => ({ SSHManager: class {} }))
import { MonitorCollector } from './monitor'

afterEach(() => vi.useRealTimers())

it.each([false, true])('retimes live collection without losing cache or CPU samples (alerts only: %s)', async alertsOnly => {
  vi.useFakeTimers()
  let cpuSample = 0
  const exec = vi.fn(async (_session: string, command: string) => {
    if (command.includes('cat /proc/stat')) { cpuSample++; return `cpu ${cpuSample * 60} 0 0 ${cpuSample * 40}\ncpu0 ${cpuSample * 60} 0 0 ${cpuSample * 40}\n` }
    if (command === 'uname -a') return 'Linux test-server 6.8.0 x86_64'
    return ''
  })
  const collector = new MonitorCollector({ hasSession: () => true, sftpExec: exec } as never, vi.fn())
  collector.start('server', 'terminal', 5000, alertsOnly)
  await vi.advanceTimersByTimeAsync(0)
  expect(cpuSample).toBe(1)
  const cached = collector.getCached('server')!
  collector.updateInterval(2000)
  expect(collector.getCached('terminal')).toEqual(cached)
  expect(vi.getTimerCount()).toBe(alertsOnly ? 2 : 3)
  await vi.advanceTimersByTimeAsync(1999)
  expect(cpuSample).toBe(1)
  await vi.advanceTimersByTimeAsync(1)
  expect(cpuSample).toBe(2)
  expect(collector.getCached('server')!.cpu.usage).toBe(60)
  collector.start('server', 'terminal', 3000, alertsOnly)
  await vi.advanceTimersByTimeAsync(2999)
  expect(cpuSample).toBe(2)
  await vi.advanceTimersByTimeAsync(1)
  expect(cpuSample).toBe(3)
  collector.stopAll()
  expect(vi.getTimerCount()).toBe(0)
  await vi.advanceTimersByTimeAsync(30_000)
  expect(cpuSample).toBe(3)
})

it('collects filesystem usage in the background without re-emitting cached data after a failed sample', async () => {
  vi.useFakeTimers()
  let fail = false
  const exec = vi.fn(async (_session: string, command: string) => {
    if (command.includes('df -Pk')) {
      if (fail) throw new Error('timeout')
      return [
        'Filesystem 1024-blocks Used Available Capacity Mounted on',
        'overlay 1000 800 80 91% /',
        '/dev/mapper/long volume name 2000 1900 -5 101% /data/team assets',
        '/dev/sdb 3000 50 2950 2% /runtime-data',
        'tmpfs 1000 950 50 95% /scratch',
        'overlay 1000 800 80 91% /var/lib/docker/overlay2/merged',
        '/dev/loop0 100 100 0 100% /snap/test/1',
      ].join('\n')
    }
    if (command.includes('df -Pi')) {
      return [
        'Filesystem Inodes IUsed IFree IUse% Mounted on',
        '/dev/mapper/long volume name 1000 980 20 98% /data/team assets',
        '/dev/sdb 0 0 0 - /runtime-data',
      ].join('\n')
    }
    return ''
  })
  const onData = vi.fn()
  const collector = new MonitorCollector({ hasSession: () => true, sftpExec: exec } as never, onData)
  collector.start('server', 'background', 1000, true, 'space-and-inodes')
  await vi.advanceTimersByTimeAsync(0)
  expect(collector.getCached('server')!.disk).toEqual([
    { filesystem: 'overlay', mountPoint: '/', total: 1_024_000, used: 819_200, available: 81_920, usagePercent: 91 },
    { filesystem: '/dev/mapper/long volume name', mountPoint: '/data/team assets', total: 2_048_000, used: 1_945_600, available: 0, usagePercent: 101, inodeUsagePercent: 98 },
    { filesystem: '/dev/sdb', mountPoint: '/runtime-data', total: 3_072_000, used: 51_200, available: 3_020_800, usagePercent: 2 },
  ])
  expect(onData.mock.calls.filter(([, , updated]) => updated.includes('disk'))).toHaveLength(1)
  fail = true
  await vi.advanceTimersByTimeAsync(6000)
  expect(onData.mock.calls.filter(([, , updated]) => updated.includes('disk'))).toHaveLength(1)
  expect(collector.getCached('server')!.disk).toHaveLength(3)
  expect(collector.getCached('server')!.diskSampleFailed).toBe(true)
  fail = false
  await vi.advanceTimersByTimeAsync(6000)
  expect(onData.mock.calls.filter(([, , updated]) => updated.includes('disk'))).toHaveLength(2)
  expect(collector.getCached('server')!.diskSampleFailed).toBe(false)
  collector.stopAll()
})
