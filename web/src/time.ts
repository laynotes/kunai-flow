// 后端所有时间戳均为 UTC 字符串（YYYY-MM-DD HH:MM:SS(.fff)），前端展示统一转本地时区
function parseUtc(ts?: string | null): Date | null {
  if (!ts) return null
  const s = ts.trim()
  if (!s) return null
  const iso = s.includes('T') ? s : s.replace(' ', 'T')
  const d = new Date(/Z|[+-]\d\d:?\d\d$/.test(iso) ? iso : iso + 'Z')
  return isNaN(d.getTime()) ? null : d
}

const pad = (n: number) => String(n).padStart(2, '0')

/** 本地时区完整时间：YYYY-MM-DD HH:mm:ss */
export function toLocal(ts?: string | null): string {
  const d = parseUtc(ts)
  if (!d) return ts || '—'
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

/** 本地时区时间部分：HH:mm:ss（用于日志行前缀） */
export function logLocalTime(ts?: string | null): string {
  const d = parseUtc(ts)
  if (!d) return (ts || '').slice(11, 19)
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

/** 相对时间：刚刚 / N 分钟前 / N 小时前 / N 天前，超过 7 天显示 MM-DD HH:mm */
export function timeAgo(ts?: string | null): string {
  const d = parseUtc(ts)
  if (!d) return ts || '—'
  const sec = Math.floor((Date.now() - d.getTime()) / 1000)
  if (sec < 60) return '刚刚'
  if (sec < 3600) return `${Math.floor(sec / 60)} 分钟前`
  if (sec < 86400) return `${Math.floor(sec / 3600)} 小时前`
  if (sec < 86400 * 7) return `${Math.floor(sec / 86400)} 天前`
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
}
