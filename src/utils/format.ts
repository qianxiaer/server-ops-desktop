export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let val = bytes
  let idx = 0
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024
    idx++
  }
  return `${val.toFixed(idx === 0 ? 0 : 1)} ${units[idx]}`
}

export function formatSpeed(bps: number): string {
  return `${formatBytes(bps)}/s`
}

export function formatUptime(sec: number): string {
  if (!sec || sec <= 0) return '-'
  const d = Math.floor(sec / 86400)
  const h = Math.floor((sec % 86400) / 3600)
  const m = Math.floor((sec % 3600) / 60)
  if (d > 0) return `${d}天 ${h}时`
  if (h > 0) return `${h}时 ${m}分`
  return `${m}分`
}

export function formatTime(ts: number): string {
  if (!ts) return '-'
  const d = new Date(ts * 1000)
  const hh = String(d.getHours()).padStart(2, '0')
  const mm = String(d.getMinutes()).padStart(2, '0')
  const ss = String(d.getSeconds()).padStart(2, '0')
  return `${hh}:${mm}:${ss}`
}

export function formatDateTime(ts: number): string {
  if (!ts) return '-'
  const d = new Date(ts * 1000)
  const m = String(d.getMonth() + 1).padStart(2, '0')
  const day = String(d.getDate()).padStart(2, '0')
  return `${m}-${day} ${formatTime(ts)}`
}

export function statusLabel(status: string): { text: string; cls: string } {
  switch (status) {
    case 'online':
      return { text: '在线', cls: 'badge-ok' }
    case 'retrying':
      return { text: '重连退避中', cls: 'badge-warn' }
    case 'auth_failed':
      return { text: '认证失败已暂停', cls: 'badge-danger' }
    case 'fingerprint_mismatch':
      return { text: '指纹变更拦截', cls: 'badge-danger' }
    case 'disabled':
      return { text: '已停用', cls: 'badge-muted' }
    default:
      return { text: '等待连接', cls: 'badge-muted' }
  }
}
