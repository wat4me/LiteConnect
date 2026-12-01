import type { MonitorData } from '../../../shared/types/monitor'

type Disk = MonitorData['disk'][number]
const runtimeFilesystems = new Set(['tmpfs', 'devtmpfs', 'ramfs', 'udev', 'shm'])

function parseDf(output: string): Disk[] {
  const disks: Disk[] = []
  for (const line of output.split('\n')) {
    const row = /^\s*(\S.*?)\s+(\d+)\s+(\d+)\s+(-?\d+)\s+(\d+)%\s+(\/.*?)\s*$/.exec(line)
    if (!row) continue
    const [, filesystem, total, used, available, usagePercent, mountPoint] = row
    if (Number(total) === 0 || runtimeFilesystems.has(filesystem)) continue
    if (/^\/(dev|proc|sys|run)(\/|$)/.test(mountPoint)) continue
    if (filesystem === 'overlay' && mountPoint !== '/') continue
    if (/^\/dev\/loop\d+$/.test(filesystem) && /^\/(var\/lib\/snapd\/)?snap\//.test(mountPoint)) continue
    disks.push({
      filesystem,
      mountPoint,
      total: Number(total),
      used: Number(used),
      available: Number(available),
      usagePercent: Number(usagePercent),
    })
  }
  return disks
}

export function parseDiskUsage(blocks: string, inodes: string): Disk[] | undefined {
  if (!/^Filesystem\s/m.test(blocks)) return undefined
  const inodeByMount = new Map(parseDf(inodes).map(row => [row.mountPoint, row]))
  return parseDf(blocks).map(row => {
    const inode = inodeByMount.get(row.mountPoint)
    return {
      ...row,
      total: row.total * 1024,
      used: row.used * 1024,
      available: Math.max(0, row.available) * 1024,
      inodeUsagePercent: inode?.filesystem === row.filesystem ? inode.usagePercent : undefined,
    }
  })
}
