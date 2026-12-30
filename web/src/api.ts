import axios from 'axios'

const http = axios.create({ baseURL: '/api', timeout: 30000 })

http.interceptors.request.use(cfg => {
  const t = localStorage.getItem('kf_token')
  if (t) cfg.headers.Authorization = `Bearer ${t}`
  return cfg
})

http.interceptors.response.use(r => r, err => {
  if (err.response?.status === 401) {
    localStorage.removeItem('kf_token')
    if (!location.hash.includes('/login')) location.hash = '#/login'
  }
  return Promise.reject(err)
})

export const api = {
  get: (url: string, params?: Record<string, any>) => http.get(url, { params }).then(r => r.data),
  post: (url: string, body?: any) => http.post(url, body || {}).then(r => r.data),
  put: (url: string, body?: any) => http.put(url, body).then(r => r.data),
  del: (url: string) => http.delete(url).then(r => r.data)
}

export function errMsg(e: any): string {
  return e?.response?.data?.error || e?.message || String(e)
}

export function tokenQuery(): string {
  return encodeURIComponent(localStorage.getItem('kf_token') || '')
}

/** 申请 60s 短时票据用于 EventSource / 浏览器下载，避免长效 Session Token 暴露在 URL 与反代日志中 */
export async function issueTicketUrl(path: string): Promise<string> {
  const sep = path.includes('?') ? '&' : '?'
  try {
    const r = await api.post('/auth/ticket')
    if (r?.ticket) return `${path}${sep}ticket=${encodeURIComponent(r.ticket)}`
  } catch { /* fallback below */ }
  return `${path}${sep}token=${tokenQuery()}`
}

export async function downloadWithTicket(path: string): Promise<void> {
  const url = await issueTicketUrl(path)
  const a = document.createElement('a')
  a.href = url
  a.rel = 'noopener'
  document.body.appendChild(a)
  a.click()
  a.remove()
}
